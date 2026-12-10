use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::{AgentConfig, AgentConfigError, SourcesConfig};
use crate::credentials::{Credentials, CredentialsError, load_credentials, save_credentials};
use crate::policy::{
    CollectionPolicy, PolicyStateError, extract_policy_from_response, load_agent_state,
    save_agent_state,
};
use crate::service::{ServiceError, ServiceInstaller, ServicePlatform, ServiceSpec};
use crate::syncer::{LocalQueueStats, SyncError, query_local_queue_stats, reset_local_sync_state};
use crate::transport::{ENROLL_PATH, HubTransport, TransportError, validate_hub_url};
use crate::watcher::plan_watch_directories;

#[derive(Clone, Debug)]
pub struct JoinOptions<'a> {
    pub hub_url: &'a str,
    pub join_token: &'a str,
    pub hostname: &'a str,
    pub credentials_path: &'a Path,
    pub state_path: &'a Path,
    pub allow_insecure_http: bool,
    pub force: bool,
    pub install_service: bool,
    pub service_platform: Option<ServicePlatform>,
    pub service_spec: Option<&'a ServiceSpec>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JoinOutcome {
    pub hub_url: String,
    pub machine_id: String,
    pub credentials_path: PathBuf,
    pub service_path: Option<PathBuf>,
    pub policy: Option<CollectionPolicy>,
}

#[derive(Debug, Error)]
pub enum JoinError {
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error(transparent)]
    Credentials(#[from] CredentialsError),
    #[error(transparent)]
    PolicyState(#[from] PolicyStateError),
    #[error(transparent)]
    Service(#[from] ServiceError),
    #[error("invalid join token `{0}` (expected `tkj_...`)")]
    InvalidJoinToken(String),
    #[error("credentials already exist at {0}; pass --force to overwrite")]
    CredentialsAlreadyExist(PathBuf),
    #[error("hub rejected enrollment with HTTP {status}: {body}")]
    Rejected { status: u16, body: String },
    #[error("invalid enrollment response from hub: {0}")]
    InvalidResponse(String),
}

#[derive(Deserialize)]
struct EnrollResponseBody {
    machine_id: String,
    machine_secret: String,
}

pub fn join_hub(
    opts: &JoinOptions<'_>,
    transport: &dyn HubTransport,
    installer: &dyn ServiceInstaller,
) -> Result<JoinOutcome, JoinError> {
    let hub_url = validate_hub_url(opts.hub_url, opts.allow_insecure_http)?;

    if !opts.join_token.starts_with("tkj_") || opts.join_token.len() <= 4 {
        return Err(JoinError::InvalidJoinToken(opts.join_token.to_owned()));
    }

    if opts.credentials_path.exists() && !opts.force {
        return Err(JoinError::CredentialsAlreadyExist(
            opts.credentials_path.to_path_buf(),
        ));
    }

    let endpoint = format!("{hub_url}{ENROLL_PATH}");
    let body = serde_json::to_vec(&serde_json::json!({
        "join_token": opts.join_token,
        "hostname": opts.hostname,
    }))
    .map_err(|err| JoinError::InvalidResponse(err.to_string()))?;

    let resp = transport.post_json(&endpoint, None, &body)?;
    if resp.status != 200 && resp.status != 201 {
        return Err(JoinError::Rejected {
            status: resp.status,
            body: resp.body_text(),
        });
    }

    let parsed: EnrollResponseBody = serde_json::from_slice(&resp.body)
        .map_err(|err| JoinError::InvalidResponse(err.to_string()))?;
    if parsed.machine_id.trim().is_empty() || !parsed.machine_secret.starts_with("tks_") {
        return Err(JoinError::InvalidResponse(
            "missing machine_id or tks_ machine_secret".to_owned(),
        ));
    }

    let creds = Credentials {
        hub_url: hub_url.clone(),
        machine_id: parsed.machine_id.clone(),
        machine_secret: parsed.machine_secret,
    };
    save_credentials(opts.credentials_path, &creds)?;

    let policy = extract_policy_from_response(&resp.body);
    if let Some(ref new_policy) = policy {
        let mut state = load_agent_state(opts.state_path).unwrap_or_default();
        state.collection_policy = new_policy.clone();
        state.revoked = false;
        save_agent_state(opts.state_path, &state)?;
    }

    let service_path = if opts.install_service {
        match (opts.service_platform, opts.service_spec) {
            (Some(platform), Some(spec)) => Some(installer.install(platform, spec)?),
            _ => None,
        }
    } else {
        None
    };

    Ok(JoinOutcome {
        hub_url,
        machine_id: parsed.machine_id,
        credentials_path: opts.credentials_path.to_path_buf(),
        service_path,
        policy,
    })
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentStatusReport {
    pub enrolled: bool,
    pub hub_url: Option<String>,
    pub machine_id: Option<String>,
    pub credentials_error: Option<String>,
    pub revoked: bool,
    pub queue: LocalQueueStats,
    pub collection_policy: CollectionPolicy,
    pub watched_directories: Vec<PathBuf>,
    pub missing_directories: Vec<PathBuf>,
}

#[derive(Debug, Error)]
pub enum StatusError {
    #[error(transparent)]
    Config(#[from] AgentConfigError),
    #[error(transparent)]
    Sync(#[from] SyncError),
    #[error(transparent)]
    PolicyState(#[from] PolicyStateError),
}

pub fn collect_agent_status(
    _config: &AgentConfig,
    effective_sources: &SourcesConfig,
    db_path: &Path,
    credentials_path: &Path,
    state_path: &Path,
) -> Result<AgentStatusReport, StatusError> {
    let (enrolled, hub_url, machine_id, credentials_error) =
        match load_credentials(credentials_path) {
            Ok(creds) => (true, Some(creds.hub_url), Some(creds.machine_id), None),
            Err(CredentialsError::NotFound(_)) => (false, None, None, None),
            Err(err) => (false, None, None, Some(err.to_string())),
        };

    let state = load_agent_state(state_path)?;
    let queue = query_local_queue_stats(db_path)?;
    let plan = plan_watch_directories(effective_sources);

    Ok(AgentStatusReport {
        enrolled,
        hub_url,
        machine_id,
        credentials_error,
        revoked: state.revoked,
        queue,
        collection_policy: state.collection_policy,
        watched_directories: plan.watched,
        missing_directories: plan.missing,
    })
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResyncReport {
    pub events_reset: u64,
}

pub fn resync_local_store(db_path: &Path) -> Result<ResyncReport, SyncError> {
    let events_reset = reset_local_sync_state(db_path)?;
    Ok(ResyncReport { events_reset })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::HubResponse;
    use tempfile::TempDir;

    struct StaticTransport(Result<HubResponse, TransportError>);

    impl HubTransport for StaticTransport {
        fn post_json(
            &self,
            _url: &str,
            _bearer: Option<&str>,
            _json_body: &[u8],
        ) -> Result<HubResponse, TransportError> {
            self.0.clone()
        }

        fn post_binary(
            &self,
            _url: &str,
            _bearer: Option<&str>,
            _content_type: &str,
            _headers: &[(&str, &str)],
            _body: &[u8],
        ) -> Result<HubResponse, TransportError> {
            self.0.clone()
        }
    }

    struct DummyInstaller;

    impl ServiceInstaller for DummyInstaller {
        fn install(
            &self,
            _platform: ServicePlatform,
            _spec: &ServiceSpec,
        ) -> Result<PathBuf, ServiceError> {
            Ok(PathBuf::from("/tmp/service"))
        }
    }

    #[test]
    fn join_hub_validates_token_response_and_persists_policy()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let creds = dir.path().join("credentials.json");
        let state = dir.path().join("state.json");

        let ok_200 = StaticTransport(Ok(HubResponse {
            status: 200,
            body: br#"{"machine_id":"m_1","machine_secret":"tks_abc","collection_policy":{"traces_enabled":false}}"#
                .to_vec(),
        }));
        let base_opts = JoinOptions {
            hub_url: "https://hub.example.com",
            join_token: "tkj_",
            hostname: "box",
            credentials_path: &creds,
            state_path: &state,
            allow_insecure_http: false,
            force: false,
            install_service: false,
            service_platform: None,
            service_spec: None,
        };
        assert!(matches!(
            join_hub(&base_opts, &ok_200, &DummyInstaller),
            Err(JoinError::InvalidJoinToken(_))
        ));

        let bad_prefix = JoinOptions {
            join_token: "bad_12345",
            ..base_opts.clone()
        };
        assert!(matches!(
            join_hub(&bad_prefix, &ok_200, &DummyInstaller),
            Err(JoinError::InvalidJoinToken(_))
        ));

        let bad_resp_id = StaticTransport(Ok(HubResponse {
            status: 201,
            body: br#"{"machine_id":"","machine_secret":"tks_abc"}"#.to_vec(),
        }));
        let valid_opts = JoinOptions {
            join_token: "tkj_valid123",
            ..base_opts.clone()
        };
        assert!(matches!(
            join_hub(&valid_opts, &bad_resp_id, &DummyInstaller),
            Err(JoinError::InvalidResponse(_))
        ));

        let bad_resp_sec = StaticTransport(Ok(HubResponse {
            status: 201,
            body: br#"{"machine_id":"m_1","machine_secret":"wrong"}"#.to_vec(),
        }));
        assert!(matches!(
            join_hub(&valid_opts, &bad_resp_sec, &DummyInstaller),
            Err(JoinError::InvalidResponse(_))
        ));

        let outcome = join_hub(&valid_opts, &ok_200, &DummyInstaller)?;
        assert_eq!(outcome.machine_id, "m_1");
        assert!(outcome.policy.as_ref().is_some_and(|p| !p.traces_enabled));
        let loaded_state = load_agent_state(&state)?;
        assert!(!loaded_state.collection_policy.traces_enabled);

        assert!(matches!(
            join_hub(&valid_opts, &ok_200, &DummyInstaller),
            Err(JoinError::CredentialsAlreadyExist(_))
        ));
        let spec = ServiceSpec {
            binary_path: PathBuf::from("/bin/tokonomi"),
            config_path: None,
            credentials_path: None,
            log_dir: dir.path().to_path_buf(),
        };
        let forced = JoinOptions {
            force: true,
            install_service: true,
            service_platform: Some(ServicePlatform::LinuxSystemdUser),
            service_spec: Some(&spec),
            ..valid_opts.clone()
        };
        let outcome = join_hub(&forced, &ok_200, &DummyInstaller)?;
        assert_eq!(outcome.machine_id, "m_1");
        assert_eq!(outcome.service_path, Some(PathBuf::from("/tmp/service")));
        Ok(())
    }

    #[test]
    fn collect_agent_status_handles_missing_and_insecure_credentials()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let db = dir.path().join("missing.sqlite");
        let creds = dir.path().join("credentials.json");
        let state = dir.path().join("state.json");
        let cfg = AgentConfig::default();
        let sources = SourcesConfig::default();

        let status = collect_agent_status(&cfg, &sources, &db, &creds, &state)?;
        assert!(!status.enrolled);
        assert_eq!(status.credentials_error, None);
        assert_eq!(status.queue.total_events, 0);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            save_credentials(
                &creds,
                &Credentials {
                    hub_url: "https://hub".to_owned(),
                    machine_id: "m_1".to_owned(),
                    machine_secret: "tks_1".to_owned(),
                },
            )?;
            std::fs::set_permissions(&creds, std::fs::Permissions::from_mode(0o644))?;
            let bad_status = collect_agent_status(&cfg, &sources, &db, &creds, &state)?;
            assert!(!bad_status.enrolled);
            assert!(bad_status.credentials_error.is_some());
        }
        Ok(())
    }
}

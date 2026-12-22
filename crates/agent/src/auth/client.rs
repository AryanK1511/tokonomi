use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;
use tokonomi_core::config::{
    CapturePolicy, CollectionPolicy, EffectiveSyncFilter, SyncPolicy, resolve_effective_sync_filter,
};

use crate::config::home_dir;

const ENROLL_PATH: &str = "/api/v1/agent/enroll";
const LOOPBACK_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubResponse {
    pub status: u16,
    pub body: String,
}

pub trait HubTransport: Send {
    fn post(&self, url: &str, bearer: Option<&str>, json_body: &str)
    -> Result<HubResponse, String>;

    fn post_bytes(
        &self,
        _url: &str,
        _bearer: Option<&str>,
        _headers: &[(&str, String)],
        _body: &[u8],
    ) -> Result<HubResponse, String> {
        Err("this transport cannot upload binary bodies".to_owned())
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credentials {
    pub hub_url: String,
    pub machine_id: String,
    pub machine_secret: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("hub_url", &self.hub_url)
            .field("machine_id", &self.machine_id)
            .field("machine_secret", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, Debug)]
pub struct EnrollOptions<'a> {
    pub hub_url: &'a str,
    pub join_token: &'a str,
    pub hostname: &'a str,
    pub credentials_path: &'a Path,
    pub allow_insecure_http: bool,
    pub force: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AgentEndpoint {
    Ingest,
    TraceChunks,
    TraceTitles,
    Heartbeat,
}

impl AgentEndpoint {
    fn path(self) -> &'static str {
        match self {
            Self::Ingest => "/api/v1/agent/ingest",
            Self::TraceTitles => "/api/v1/agent/traces/titles",
            Self::TraceChunks => "/api/v1/agent/traces/chunks",
            Self::Heartbeat => "/api/v1/agent/heartbeat",
        }
    }
}

#[derive(Debug, Error)]
pub enum AgentAuthError {
    #[error(
        "refusing to send credentials over insecure transport to {0}; use https:// or pass --allow-insecure-http"
    )]
    InsecureTransport(String),
    #[error("credentials already exist at {0}; pass --force to overwrite")]
    CredentialsExist(PathBuf),
    #[error("credentials file {0} is readable by other users; run `chmod 600 {0}`")]
    InsecurePermissions(PathBuf),
    #[error("hub rejected enrollment with HTTP {0}")]
    EnrollRejected(u16),
    #[error("hub transport failed: {0}")]
    Transport(String),
    #[error("hub rejected this machine's credentials; re-run `tokonomi agent enroll`")]
    ReEnrollRequired,
    #[error("no collection policy received from the hub yet; send a heartbeat first")]
    PolicyMissing,
    #[error("traces are disabled by this machine's collection policy")]
    TracesDisabled,
    #[error("credentials I/O error: {0}")]
    Io(String),
    #[error("invalid credentials or hub response: {0}")]
    Parse(String),
}

pub fn default_credentials_path() -> PathBuf {
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("tokonomi")
        .join("credentials.json")
}

fn is_loopback_http(rest: &str) -> bool {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return false;
    }
    let (host, port) = if authority.starts_with('[') {
        match authority.find(']') {
            Some(end) => authority.split_at(end + 1),
            None => return false,
        }
    } else {
        authority.split_at(authority.find(':').unwrap_or(authority.len()))
    };
    let port_ok = port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    port_ok && LOOPBACK_HOSTS.iter().any(|h| h.eq_ignore_ascii_case(host))
}

pub fn check_transport(hub_url: &str, allow_insecure_http: bool) -> Result<(), AgentAuthError> {
    let allowed = if let Some(rest) = hub_url.strip_prefix("https://") {
        !rest.is_empty()
    } else if let Some(rest) = hub_url.strip_prefix("http://") {
        !rest.is_empty() && (allow_insecure_http || is_loopback_http(rest))
    } else {
        false
    };
    if allowed {
        Ok(())
    } else {
        Err(AgentAuthError::InsecureTransport(hub_url.to_owned()))
    }
}

fn endpoint_url(hub_url: &str, path: &str) -> String {
    format!("{}{path}", hub_url.trim_end_matches('/'))
}

#[derive(Deserialize)]
struct EnrollResponse {
    machine_id: String,
    machine_secret: String,
}

fn write_credentials(path: &Path, credentials: &Credentials) -> Result<(), AgentAuthError> {
    let io = |e: std::io::Error| AgentAuthError::Io(format!("{}: {e}", path.display()));
    let parent = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(io)?;
    let contents =
        serde_json::to_vec_pretty(credentials).map_err(|e| AgentAuthError::Parse(e.to_string()))?;
    let tmp = parent.join(format!(".credentials.json.tmp-{}", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = options
        .open(&tmp)
        .and_then(|mut file| {
            file.write_all(&contents)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(io)
}

pub fn heartbeat_payload() -> String {
    json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "agent_version": env!("CARGO_PKG_VERSION"),
    })
    .to_string()
}

pub fn enroll(
    transport: &dyn HubTransport,
    opts: &EnrollOptions<'_>,
) -> Result<Credentials, AgentAuthError> {
    enroll_with_local_machine_id(transport, opts, None)
}

/// Enrolls like [`enroll`], also sending this machine's persistent Local Machine ID so a Hub
/// sharing the same Tokonomi Store can refuse to enroll itself.
pub fn enroll_with_local_machine_id(
    transport: &dyn HubTransport,
    opts: &EnrollOptions<'_>,
    local_machine_id: Option<&str>,
) -> Result<Credentials, AgentAuthError> {
    check_transport(opts.hub_url, opts.allow_insecure_http)?;
    if !opts.force && opts.credentials_path.exists() {
        return Err(AgentAuthError::CredentialsExist(
            opts.credentials_path.to_path_buf(),
        ));
    }
    let mut body = json!({
        "join_token": opts.join_token,
        "hostname": opts.hostname,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "agent_version": env!("CARGO_PKG_VERSION"),
    });
    if let Some(id) = local_machine_id {
        body["local_machine_id"] = json!(id);
    }
    let body = body.to_string();
    let response = transport
        .post(&endpoint_url(opts.hub_url, ENROLL_PATH), None, &body)
        .map_err(AgentAuthError::Transport)?;
    if response.status != 201 {
        return Err(AgentAuthError::EnrollRejected(response.status));
    }
    let parsed: EnrollResponse =
        serde_json::from_str(&response.body).map_err(|e| AgentAuthError::Parse(e.to_string()))?;
    let credentials = Credentials {
        hub_url: opts.hub_url.to_owned(),
        machine_id: parsed.machine_id,
        machine_secret: parsed.machine_secret,
    };
    write_credentials(opts.credentials_path, &credentials)?;
    Ok(credentials)
}

pub fn load_credentials(path: &Path) -> Result<Credentials, AgentAuthError> {
    let io = |e: std::io::Error| AgentAuthError::Io(format!("{}: {e}", path.display()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(path).map_err(io)?.permissions().mode() & 0o077 != 0 {
            return Err(AgentAuthError::InsecurePermissions(path.to_path_buf()));
        }
    }
    let contents = fs::read_to_string(path).map_err(io)?;
    serde_json::from_str(&contents).map_err(|e| AgentAuthError::Parse(e.to_string()))
}

type LiveFilter = Arc<dyn Fn(&CollectionPolicy) -> EffectiveSyncFilter + Send + Sync>;

pub struct HubClient {
    live_filter: Option<LiveFilter>,
    credentials: Credentials,
    transport: Box<dyn HubTransport>,
    stopped: Arc<AtomicBool>,
    title_support: Arc<AtomicBool>,
    plan_support: Arc<AtomicBool>,
    policy: Arc<Mutex<Option<CollectionPolicy>>>,
}

impl fmt::Debug for HubClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HubClient")
            .field("credentials", &self.credentials)
            .field("stopped", &self.stopped)
            .finish_non_exhaustive()
    }
}

impl HubClient {
    pub fn new(
        credentials: Credentials,
        transport: Box<dyn HubTransport>,
        allow_insecure_http: bool,
    ) -> Result<Self, AgentAuthError> {
        check_transport(&credentials.hub_url, allow_insecure_http)?;
        Ok(Self {
            credentials,
            transport,
            live_filter: None,
            stopped: Default::default(),
            title_support: Default::default(),
            plan_support: Default::default(),
            policy: Default::default(),
        })
    }

    /// Separate transports share enrollment revocation and the most recent Hub policy.
    pub fn fork(&self, transport: Box<dyn HubTransport>) -> Self {
        Self {
            credentials: self.credentials.clone(),
            transport,
            live_filter: self.live_filter.clone(),
            stopped: self.stopped.clone(),
            title_support: self.title_support.clone(),
            plan_support: self.plan_support.clone(),
            policy: self.policy.clone(),
        }
    }
    pub fn follow_settings(
        &mut self,
        filter: impl Fn(&CollectionPolicy) -> EffectiveSyncFilter + Send + Sync + 'static,
    ) {
        self.live_filter = Some(Arc::new(filter));
    }

    pub(crate) fn filter(
        &self,
        capture: &CapturePolicy,
        sync: &SyncPolicy,
        remote: &CollectionPolicy,
    ) -> EffectiveSyncFilter {
        self.live_filter.as_ref().map_or_else(
            || resolve_effective_sync_filter(capture, sync, remote),
            |live| live(remote),
        )
    }

    pub fn policy(&self) -> Option<CollectionPolicy> {
        self.policy.lock().ok()?.clone()
    }

    pub(crate) fn expire_policy(&mut self) {
        if let Ok(mut current) = self.policy.lock() {
            *current = None;
        }
    }

    pub fn supports_plans(&self) -> bool {
        self.plan_support.load(Ordering::Acquire)
    }

    pub fn supports_titles(&self) -> bool {
        self.title_support.load(Ordering::Acquire)
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    fn check_allowed(&self, endpoint: AgentEndpoint) -> Result<(), AgentAuthError> {
        if self.is_stopped() {
            return Err(AgentAuthError::ReEnrollRequired);
        }
        match (endpoint, self.policy()) {
            (AgentEndpoint::Heartbeat, _) => Ok(()),
            (_, None) => Err(AgentAuthError::PolicyMissing),
            (AgentEndpoint::TraceTitles, _) if !self.supports_titles() => {
                Err(AgentAuthError::TracesDisabled)
            }
            (AgentEndpoint::TraceChunks | AgentEndpoint::TraceTitles, Some(p)) if !p.traces => {
                Err(AgentAuthError::TracesDisabled)
            }
            _ => Ok(()),
        }
    }

    pub fn post(
        &mut self,
        endpoint: AgentEndpoint,
        json_body: &str,
    ) -> Result<HubResponse, AgentAuthError> {
        self.check_allowed(endpoint)?;
        let response = self
            .transport
            .post(
                &endpoint_url(&self.credentials.hub_url, endpoint.path()),
                Some(&self.credentials.machine_secret),
                json_body,
            )
            .map_err(AgentAuthError::Transport)?;
        self.observe(endpoint, response)
    }

    pub fn post_trace_chunk(
        &mut self,
        headers: &[(&str, String)],
        compressed: &[u8],
    ) -> Result<HubResponse, AgentAuthError> {
        self.check_allowed(AgentEndpoint::TraceChunks)?;
        let response = self
            .transport
            .post_bytes(
                &endpoint_url(&self.credentials.hub_url, AgentEndpoint::TraceChunks.path()),
                Some(&self.credentials.machine_secret),
                headers,
                compressed,
            )
            .map_err(AgentAuthError::Transport)?;
        self.observe(AgentEndpoint::TraceChunks, response)
    }

    fn observe(
        &mut self,
        endpoint: AgentEndpoint,
        response: HubResponse,
    ) -> Result<HubResponse, AgentAuthError> {
        if response.status == 401 {
            self.stopped.store(true, Ordering::Release);
            return Err(AgentAuthError::ReEnrollRequired);
        }
        if let Ok(PolicyEnvelope {
            collection_policy: Some(policy),
            capabilities,
        }) = serde_json::from_str(&response.body)
            && let Ok(mut current) = self.policy.lock()
        {
            let Ok(mut decoded) = serde_json::from_value::<CollectionPolicy>(policy.clone()) else {
                *current = None;
                return Ok(response);
            };
            if policy.get("tools").is_none() {
                decoded.tools = tokonomi_integrations::registry::Registry::builtin().tools();
            }
            if endpoint == AgentEndpoint::Heartbeat {
                self.plan_support.store(
                    response.status == 200 && capabilities["plan_usage"] == true,
                    Ordering::Release,
                );
                self.title_support.store(
                    response.status == 200 && capabilities["session_titles"] == true,
                    Ordering::Release,
                );
            }
            // An in-flight upload must not restore a policy invalidated by a failed heartbeat.
            if endpoint == AgentEndpoint::Heartbeat || current.is_some() {
                *current = Some(decoded);
            }
        } else if endpoint == AgentEndpoint::Heartbeat {
            self.expire_policy();
        }
        Ok(response)
    }
}

#[derive(Deserialize)]
struct PolicyEnvelope {
    #[serde(default)]
    capabilities: serde_json::Value,
    collection_policy: Option<serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use super::super::transport::{CurlHubTransport, curl_config_quote};
    use super::*;
    use std::io::{BufRead, BufReader, Read};
    use std::net::TcpListener;

    fn creds() -> Credentials {
        Credentials {
            hub_url: "https://hub.example.com".to_owned(),
            machine_id: "m_test".to_owned(),
            machine_secret: "tks_supersecret".to_owned(),
        }
    }

    #[test]
    fn debug_output_hides_machine_secret() {
        let debug = format!("{:?}", creds());
        assert!(
            debug.contains("https://hub.example.com") && debug.contains("m_test"),
            "{debug}"
        );
        assert!(
            debug.contains("[REDACTED]") && !debug.contains("supersecret"),
            "{debug}"
        );

        let client = HubClient::new(creds(), Box::new(CurlHubTransport), false).unwrap();
        let debug = format!("{client:?}");
        assert!(
            debug.starts_with("HubClient") && debug.contains("stopped: false"),
            "{debug}"
        );
        assert!(!debug.contains("supersecret"), "{debug}");
    }

    #[test]
    fn loopback_http_requires_a_numeric_port_when_one_is_given() {
        assert!(check_transport("http://localhost:8080", false).is_ok());
        assert!(check_transport("http://localhost:", false).is_err());
        assert!(check_transport("http://localhost:abc", false).is_err());
    }

    #[test]
    fn credentials_can_be_written_to_a_bare_relative_file_name() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("credentials.json");
        write_credentials(&path, &creds()).unwrap();
        assert_eq!(load_credentials(&path).unwrap(), creds());
    }

    #[test]
    fn curl_config_values_escape_quotes_backslashes_and_control_characters() {
        assert_eq!(
            curl_config_quote("a\"b\\c\nd\re\tf"),
            "\"a\\\"b\\\\c\\nd\\re\\tf\""
        );
    }

    fn serve_once(listener: TcpListener) -> std::thread::JoinHandle<(String, String)> {
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut headers = String::new();
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
                headers.push_str(&line);
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let reply = "{\"ok\":true}";
            let mut stream = stream;
            write!(
                stream,
                "HTTP/1.1 201 Created\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
            (headers, String::from_utf8(body).unwrap())
        })
    }

    #[test]
    fn curl_transport_posts_body_and_bearer_and_returns_status_and_body() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://{}/api/v1/agent/heartbeat",
            listener.local_addr().unwrap()
        );
        let server = serve_once(listener);
        let body = "{\"note\":\"quote \\\" and\\nnewline\"}";
        let response = CurlHubTransport.post(&url, Some("tks_abc"), body).unwrap();
        let (headers, received) = server.join().unwrap();
        assert_eq!(
            response,
            HubResponse {
                status: 201,
                body: "{\"ok\":true}".to_owned()
            }
        );
        assert_eq!(received, body);
        assert!(
            headers.contains("Authorization: Bearer tks_abc"),
            "{headers}"
        );
    }

    #[test]
    fn curl_transport_reports_connection_failures() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let err = CurlHubTransport
            .post(&format!("http://127.0.0.1:{port}/x"), None, "{}")
            .unwrap_err();
        assert!(err.starts_with("curl failed"), "{err}");
    }

    #[derive(Default)]
    struct Counting {
        calls: std::sync::Mutex<Vec<String>>,
        status: u16,
        body: String,
    }

    impl HubTransport for std::sync::Arc<Counting> {
        fn post(&self, url: &str, _b: Option<&str>, _j: &str) -> Result<HubResponse, String> {
            self.calls
                .lock()
                .map_err(|e| e.to_string())?
                .push(url.to_owned());
            Ok(HubResponse {
                status: self.status,
                body: self.body.clone(),
            })
        }

        fn post_bytes(
            &self,
            url: &str,
            bearer: Option<&str>,
            _h: &[(&str, String)],
            _b: &[u8],
        ) -> Result<HubResponse, String> {
            self.post(url, bearer, "")
        }
    }

    fn policy_json(traces: bool) -> String {
        format!(
            r#"{{"collection_policy":{{"traces":{traces},"tools":["claude_code"],"exclude_projects":[],"exclude_trace_projects":[]}}}}"#
        )
    }

    fn hub(status: u16, body: String) -> (HubClient, std::sync::Arc<Counting>) {
        let transport = std::sync::Arc::new(Counting {
            calls: std::sync::Mutex::default(),
            status,
            body,
        });
        let client = HubClient::new(creds(), Box::new(transport.clone()), false).unwrap();
        (client, transport)
    }

    // Covers: R-AGNT-14, R-PASS-6
    #[test]
    fn late_upload_cannot_restore_policy_after_a_policyless_heartbeat() {
        let (mut client, _) = hub(200, policy_json(true));
        client.post(AgentEndpoint::Heartbeat, "{}").unwrap();
        let mut upload = client.fork(Box::new(CurlHubTransport));
        client
            .observe(
                AgentEndpoint::Heartbeat,
                HubResponse {
                    status: 200,
                    body: "{}".into(),
                },
            )
            .unwrap();
        upload
            .observe(
                AgentEndpoint::TraceChunks,
                HubResponse {
                    status: 200,
                    body: policy_json(true),
                },
            )
            .unwrap();
        assert!(upload.policy().is_none());
    }

    #[test]
    fn client_gates_requests_on_policy_traces_and_revocation() {
        let (mut client, transport) = hub(200, policy_json(false));
        assert!(matches!(
            client.post(AgentEndpoint::Ingest, "{}"),
            Err(AgentAuthError::PolicyMissing)
        ));
        assert!(matches!(
            client.post_trace_chunk(&[], b"x"),
            Err(AgentAuthError::PolicyMissing)
        ));
        assert!(transport.calls.lock().unwrap().is_empty());

        client.post(AgentEndpoint::Heartbeat, "{}").unwrap();
        assert!(client.policy().is_some_and(|p| !p.traces));
        assert!(matches!(
            client.post_trace_chunk(&[], b"x"),
            Err(AgentAuthError::TracesDisabled)
        ));
        client.post(AgentEndpoint::Ingest, "{}").unwrap();
        assert_eq!(transport.calls.lock().unwrap().len(), 2);

        let (mut traced, transport) = hub(200, policy_json(true));
        traced.post(AgentEndpoint::Heartbeat, "{}").unwrap();
        traced.post_trace_chunk(&[], b"x").unwrap();
        assert!(transport.calls.lock().unwrap()[1].ends_with("/api/v1/agent/traces/chunks"));

        let (mut revoked, transport) = hub(401, String::new());
        assert!(!revoked.is_stopped());
        assert!(matches!(
            revoked.post(AgentEndpoint::Heartbeat, "{}"),
            Err(AgentAuthError::ReEnrollRequired)
        ));
        assert!(revoked.is_stopped());
        assert!(matches!(
            revoked.post(AgentEndpoint::Heartbeat, "{}"),
            Err(AgentAuthError::ReEnrollRequired)
        ));
        assert_eq!(transport.calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn curl_transport_uploads_binary_bodies_with_headers() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://{}/api/v1/agent/traces/chunks",
            listener.local_addr().unwrap()
        );
        let server = serve_once(listener);
        let response = CurlHubTransport
            .post_bytes(
                &url,
                Some("tks_abc"),
                &[("X-Tokonomi-Seq", "3".to_owned())],
                b"chunk-bytes",
            )
            .unwrap();
        let (headers, received) = server.join().unwrap();
        assert_eq!(response.status, 201);
        assert_eq!(received, "chunk-bytes");
        for needle in [
            "Authorization: Bearer tks_abc",
            "X-Tokonomi-Seq: 3",
            "Content-Type: application/zstd",
        ] {
            assert!(headers.contains(needle), "{needle} missing from {headers}");
        }
    }
}

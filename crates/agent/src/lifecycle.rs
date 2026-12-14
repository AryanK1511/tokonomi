use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::auth::load_credentials;
use crate::config::SourcesConfig;
use crate::syncer::{LocalQueueStats, SyncError, query_local_queue_stats};
use crate::watcher::plan_watch_directories;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentStatusReport {
    pub enrolled: bool,
    pub hub_url: Option<String>,
    pub machine_id: Option<String>,
    pub credentials_error: Option<String>,
    pub queue: LocalQueueStats,
    pub watched_directories: Vec<PathBuf>,
    pub missing_directories: Vec<PathBuf>,
}

pub fn collect_agent_status(
    sources: &SourcesConfig,
    db_path: &Path,
    credentials_path: &Path,
) -> Result<AgentStatusReport, SyncError> {
    let (enrolled, hub_url, machine_id, credentials_error) = if credentials_path.exists() {
        match load_credentials(credentials_path) {
            Ok(creds) => (true, Some(creds.hub_url), Some(creds.machine_id), None),
            Err(err) => (false, None, None, Some(err.to_string())),
        }
    } else {
        (false, None, None, None)
    };
    let plan = plan_watch_directories(sources);
    Ok(AgentStatusReport {
        enrolled,
        hub_url,
        machine_id,
        credentials_error,
        queue: query_local_queue_stats(db_path)?,
        watched_directories: plan.watched,
        missing_directories: plan.missing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::Credentials;
    use tempfile::TempDir;

    #[test]
    fn status_reports_enrollment_and_credential_errors() -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let watched = dir.path().join("claude");
        std::fs::create_dir_all(&watched)?;
        let sources = SourcesConfig::from([
            (
                tokonomi_core::model::Tool::ClaudeCode,
                vec![watched.clone()],
            ),
            (
                tokonomi_core::model::Tool::Codex,
                vec![dir.path().join("missing")],
            ),
            (tokonomi_core::model::Tool::Antigravity, Vec::new()),
        ]);
        let db = dir.path().join("missing.sqlite");
        let creds = dir.path().join("credentials.json");

        let status = collect_agent_status(&sources, &db, &creds)?;
        assert!(!status.enrolled);
        assert_eq!(status.credentials_error, None);
        assert_eq!(status.watched_directories, vec![watched]);
        assert_eq!(status.missing_directories, vec![dir.path().join("missing")]);

        std::fs::write(
            &creds,
            serde_json::to_string(&Credentials {
                hub_url: "https://hub".to_owned(),
                machine_id: "m_1".to_owned(),
                machine_secret: "tks_1".to_owned(),
            })?,
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&creds, std::fs::Permissions::from_mode(0o644))?;
            let insecure = collect_agent_status(&sources, &db, &creds)?;
            assert!(!insecure.enrolled);
            assert!(insecure.credentials_error.is_some());
            std::fs::set_permissions(&creds, std::fs::Permissions::from_mode(0o600))?;
        }
        let enrolled = collect_agent_status(&sources, &db, &creds)?;
        assert!(enrolled.enrolled);
        assert_eq!(enrolled.machine_id.as_deref(), Some("m_1"));
        assert_eq!(enrolled.hub_url.as_deref(), Some("https://hub"));
        Ok(())
    }
}

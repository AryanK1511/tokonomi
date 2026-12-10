use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use thiserror::Error;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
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

#[derive(Debug, Error)]
pub enum CredentialsError {
    #[error("credentials file not found: {0}")]
    NotFound(PathBuf),
    #[error("credentials file {0} has overly permissive permissions; run `chmod 600 {0}`")]
    InsecurePermissions(PathBuf),
    #[error("credentials I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid credentials JSON: {0}")]
    Parse(String),
}

pub fn save_credentials(path: &Path, creds: &Credentials) -> Result<(), CredentialsError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let payload =
        serde_json::to_vec_pretty(creds).map_err(|err| CredentialsError::Parse(err.to_string()))?;

    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("credentials.json");
    let tmp_path = path.with_file_name(format!(".{name}.{pid}.{seq}.tmp"));

    let write_res: Result<(), std::io::Error> = (|| {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp_path)?;
        file.write_all(&payload)?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(CredentialsError::Io(err));
    }

    Ok(())
}

pub fn load_credentials(path: &Path) -> Result<Credentials, CredentialsError> {
    if !path.exists() {
        return Err(CredentialsError::NotFound(path.to_path_buf()));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(path)?.permissions().mode();
        if (mode & 0o077) != 0 {
            return Err(CredentialsError::InsecurePermissions(path.to_path_buf()));
        }
    }

    let raw = fs::read_to_string(path)?;
    let creds: Credentials =
        serde_json::from_str(&raw).map_err(|err| CredentialsError::Parse(err.to_string()))?;
    if creds.hub_url.trim().is_empty()
        || creds.machine_id.trim().is_empty()
        || creds.machine_secret.trim().is_empty()
    {
        return Err(CredentialsError::Parse(
            "credentials fields must be non-empty".to_owned(),
        ));
    }
    Ok(creds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn load_credentials_rejects_empty_fields_invalid_json_and_group_other_bits()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let path = dir.path().join("creds.json");

        for bad in [
            r#"{"hub_url":"","machine_id":"m","machine_secret":"tks_1"}"#,
            r#"{"hub_url":"https://h","machine_id":"","machine_secret":"tks_1"}"#,
            r#"{"hub_url":"https://h","machine_id":"m","machine_secret":""}"#,
            "not json",
        ] {
            save_credentials(
                &path,
                &Credentials {
                    hub_url: "https://h".to_owned(),
                    machine_id: "m".to_owned(),
                    machine_secret: "tks_1".to_owned(),
                },
            )?;
            fs::write(&path, bad)?;
            assert!(matches!(
                load_credentials(&path),
                Err(CredentialsError::Parse(_))
            ));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            save_credentials(
                &path,
                &Credentials {
                    hub_url: "https://h".to_owned(),
                    machine_id: "m".to_owned(),
                    machine_secret: "tks_1".to_owned(),
                },
            )?;
            for mode in [0o640u32, 0o604, 0o620, 0o601] {
                fs::set_permissions(&path, fs::Permissions::from_mode(mode))?;
                assert!(matches!(
                    load_credentials(&path),
                    Err(CredentialsError::InsecurePermissions(_))
                ));
            }
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
            assert!(load_credentials(&path).is_ok());
        }
        Ok(())
    }
}

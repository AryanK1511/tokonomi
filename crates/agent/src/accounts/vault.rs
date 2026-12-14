use super::CredentialStore;

#[derive(Debug, Clone, Copy)]
pub struct SystemVault;

const SERVICE: &str = "sh.tokonomi.accounts";

fn check_key(key: &str) -> Result<(), String> {
    if key.len() == 32
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        Ok(())
    } else {
        Err("invalid credential reference".into())
    }
}

#[cfg(target_os = "macos")]
impl CredentialStore for SystemVault {
    fn store(&self, key: &str, secret: &str) -> Result<(), String> {
        check_key(key)?;
        security_framework::passwords::set_generic_password(SERVICE, key, secret.as_bytes())
            .map_err(|_| "keychain unavailable".into())
    }

    fn load(&self, key: &str) -> Result<String, String> {
        check_key(key)?;
        let bytes = security_framework::passwords::get_generic_password(SERVICE, key)
            .map_err(|_| "keychain unavailable")?;
        String::from_utf8(bytes).map_err(|_| "invalid credential".into())
    }

    fn remove(&self, key: &str) -> Result<(), String> {
        check_key(key)?;
        security_framework::passwords::delete_generic_password(SERVICE, key)
            .map_err(|_| "keychain unavailable".into())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod unix {
    use std::fs::{self, DirBuilder, OpenOptions};
    use std::io::{Read, Write};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use super::{CredentialStore, SERVICE, SystemVault, check_key};

    const SECRET_TOOL: &str = "/usr/bin/secret-tool";
    const MISSING: &str = "credential storage unavailable";

    fn secret_service(action: &str, key: &str, token: Option<&str>) -> Result<String, String> {
        let mut cmd = Command::new(SECRET_TOOL);
        cmd.arg(action);
        if token.is_some() {
            cmd.arg("--label=Tokonomi account");
        }
        let mut child = cmd
            .args(["service", SERVICE, "account", key])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| MISSING)?;
        if let Some(secret) = token {
            child
                .stdin
                .take()
                .ok_or(MISSING)?
                .write_all(secret.as_bytes())
                .map_err(|_| MISSING)?;
        }
        let output = child.wait_with_output().map_err(|_| MISSING)?;
        if !output.status.success() {
            return Err(MISSING.into());
        }
        let data = String::from_utf8(output.stdout).map_err(|_| MISSING)?;
        Ok(data.trim_end_matches('\n').into())
    }

    fn private(meta: &fs::Metadata) -> bool {
        meta.uid() == rustix::process::geteuid().as_raw() && meta.mode() & 0o077 == 0
    }

    fn file(key: &str, create: bool) -> Result<Option<PathBuf>, String> {
        check_key(key)?;
        let dir = crate::config::home_dir()
            .filter(|p| p.is_absolute())
            .ok_or(MISSING)?
            .join(".config/tokonomi/provider-credentials");
        if create
            && Path::new(SECRET_TOOL).is_file()
            && std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
        {
            return Ok(None);
        }
        if create {
            DirBuilder::new()
                .mode(0o700)
                .recursive(true)
                .create(&dir)
                .map_err(|_| MISSING)?;
        }
        match dir.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Ok(meta) if meta.is_dir() && private(&meta) => {}
            _ => return Err(MISSING.into()),
        }
        let path = dir.join(key);
        if create || path.try_exists().map_err(|_| MISSING)? {
            Ok(Some(path))
        } else {
            Ok(None)
        }
    }

    impl CredentialStore for SystemVault {
        fn store(&self, key: &str, secret: &str) -> Result<(), String> {
            let Some(path) = file(key, true)? else {
                return secret_service("store", key, Some(secret)).map(drop);
            };
            let mut writer = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|_| MISSING)?;
            if writer
                .write_all(secret.as_bytes())
                .and_then(|()| writer.sync_all())
                .is_err()
            {
                let _ = fs::remove_file(path);
                return Err(MISSING.into());
            }
            Ok(())
        }
        fn load(&self, key: &str) -> Result<String, String> {
            let Some(path) = file(key, false)? else {
                return secret_service("lookup", key, None);
            };
            let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
            let reader = OpenOptions::new()
                .read(true)
                .custom_flags(i32::try_from(flags.bits()).map_err(|_| MISSING)?)
                .open(path)
                .map_err(|_| MISSING)?;
            let meta = reader.metadata().map_err(|_| MISSING)?;
            if !meta.is_file() || !private(&meta) || meta.nlink() != 1 {
                return Err(MISSING.into());
            }
            let mut value = String::new();
            reader
                .take(8193)
                .read_to_string(&mut value)
                .map_err(|_| MISSING)?;
            Ok(value)
        }
        fn remove(&self, key: &str) -> Result<(), String> {
            let Some(path) = file(key, false)? else {
                return secret_service("clear", key, None).map(drop);
            };
            fs::remove_file(path).map_err(|_| MISSING.into())
        }
    }
}

#[cfg(not(unix))]
impl CredentialStore for SystemVault {
    fn store(&self, _: &str, _: &str) -> Result<(), String> {
        Err("no supported credential store".into())
    }
    fn load(&self, _: &str) -> Result<String, String> {
        Err("no supported credential store".into())
    }
    fn remove(&self, _: &str) -> Result<(), String> {
        Err("no supported credential store".into())
    }
}

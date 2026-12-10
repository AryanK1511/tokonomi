use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use thiserror::Error;

pub const LAUNCHD_LABEL: &str = "sh.tokonomi.agent";
pub const SYSTEMD_UNIT_NAME: &str = "tokonomi-agent.service";

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ServicePlatform {
    MacOsLaunchd,
    LinuxSystemdUser,
}

impl ServicePlatform {
    pub fn current() -> Option<Self> {
        if cfg!(target_os = "macos") {
            Some(Self::MacOsLaunchd)
        } else if cfg!(target_os = "linux") {
            Some(Self::LinuxSystemdUser)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServiceSpec {
    pub binary_path: PathBuf,
    pub config_path: Option<PathBuf>,
    pub credentials_path: Option<PathBuf>,
    pub log_dir: PathBuf,
}

#[derive(Debug, Error)]
pub enum ServiceError {
    #[error("background service installation is unsupported on this platform")]
    UnsupportedPlatform,
    #[error("service I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("service activation command failed: {0}")]
    CommandFailed(String),
}

pub fn default_service_path(platform: ServicePlatform, home_dir: &Path) -> PathBuf {
    match platform {
        ServicePlatform::MacOsLaunchd => home_dir
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{LAUNCHD_LABEL}.plist")),
        ServicePlatform::LinuxSystemdUser => home_dir
            .join(".config")
            .join("systemd")
            .join("user")
            .join(SYSTEMD_UNIT_NAME),
    }
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn systemd_escape_arg(raw: &str) -> String {
    if raw
        .chars()
        .any(|c| c.is_whitespace() || c == '"' || c == '\\')
    {
        let escaped = raw.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        raw.to_owned()
    }
}

fn build_program_args(spec: &ServiceSpec) -> Vec<String> {
    let mut args = vec![
        spec.binary_path.to_string_lossy().into_owned(),
        "agent".to_owned(),
        "run".to_owned(),
    ];
    if let Some(ref cfg) = spec.config_path {
        args.push("--config".to_owned());
        args.push(cfg.to_string_lossy().into_owned());
    }
    if let Some(ref creds) = spec.credentials_path {
        args.push("--credentials".to_owned());
        args.push(creds.to_string_lossy().into_owned());
    }
    args
}

pub fn render_launchd_plist(spec: &ServiceSpec) -> String {
    let args = build_program_args(spec);
    let stdout_log = spec.log_dir.join("agent.stdout.log");
    let stderr_log = spec.log_dir.join("agent.stderr.log");

    let mut out = String::new();
    let _ = writeln!(out, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let _ = writeln!(
        out,
        "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">"
    );
    let _ = writeln!(out, "<plist version=\"1.0\">");
    let _ = writeln!(out, "<dict>");
    let _ = writeln!(out, "  <key>Label</key>");
    let _ = writeln!(out, "  <string>{LAUNCHD_LABEL}</string>");
    let _ = writeln!(out, "  <key>ProgramArguments</key>");
    let _ = writeln!(out, "  <array>");
    for arg in &args {
        let _ = writeln!(out, "    <string>{}</string>", xml_escape(arg));
    }
    let _ = writeln!(out, "  </array>");
    let _ = writeln!(out, "  <key>RunAtLoad</key>");
    let _ = writeln!(out, "  <true/>");
    let _ = writeln!(out, "  <key>KeepAlive</key>");
    let _ = writeln!(out, "  <true/>");
    let _ = writeln!(out, "  <key>StandardOutPath</key>");
    let _ = writeln!(
        out,
        "  <string>{}</string>",
        xml_escape(&stdout_log.to_string_lossy())
    );
    let _ = writeln!(out, "  <key>StandardErrorPath</key>");
    let _ = writeln!(
        out,
        "  <string>{}</string>",
        xml_escape(&stderr_log.to_string_lossy())
    );
    let _ = writeln!(out, "</dict>");
    let _ = writeln!(out, "</plist>");
    out
}

pub fn render_systemd_unit(spec: &ServiceSpec) -> String {
    let args: Vec<String> = build_program_args(spec)
        .into_iter()
        .map(|a| systemd_escape_arg(&a))
        .collect();
    let exec_start = args.join(" ");

    let mut out = String::new();
    let _ = writeln!(out, "[Unit]");
    let _ = writeln!(out, "Description=Tokonomi Usage Agent");
    let _ = writeln!(out, "After=network-online.target");
    let _ = writeln!(out);
    let _ = writeln!(out, "[Service]");
    let _ = writeln!(out, "Type=simple");
    let _ = writeln!(out, "ExecStart={exec_start}");
    let _ = writeln!(out, "Restart=on-failure");
    let _ = writeln!(out, "RestartSec=5");
    let _ = writeln!(out);
    let _ = writeln!(out, "[Install]");
    let _ = writeln!(out, "WantedBy=default.target");
    out
}

pub trait ServiceInstaller: Send + Sync {
    fn install(
        &self,
        platform: ServicePlatform,
        spec: &ServiceSpec,
    ) -> Result<PathBuf, ServiceError>;
}

#[derive(Clone, Debug)]
pub struct OsServiceInstaller {
    pub home_dir: PathBuf,
    pub launchctl_bin: String,
    pub systemctl_bin: String,
    pub id_bin: String,
}

impl OsServiceInstaller {
    pub fn new(home_dir: PathBuf) -> Self {
        Self {
            home_dir,
            launchctl_bin: "launchctl".to_owned(),
            systemctl_bin: "systemctl".to_owned(),
            id_bin: "id".to_owned(),
        }
    }
}

impl ServiceInstaller for OsServiceInstaller {
    fn install(
        &self,
        platform: ServicePlatform,
        spec: &ServiceSpec,
    ) -> Result<PathBuf, ServiceError> {
        fs::create_dir_all(&spec.log_dir)?;
        let service_path = default_service_path(platform, &self.home_dir);
        if let Some(parent) = service_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let content = match platform {
            ServicePlatform::MacOsLaunchd => render_launchd_plist(spec),
            ServicePlatform::LinuxSystemdUser => render_systemd_unit(spec),
        };
        fs::write(&service_path, content)?;

        match platform {
            ServicePlatform::MacOsLaunchd => {
                let uid_out = Command::new(&self.id_bin).arg("-u").output()?;
                let uid = String::from_utf8_lossy(&uid_out.stdout).trim().to_owned();
                let domain = format!("gui/{uid}");
                let _ = Command::new(&self.launchctl_bin)
                    .args(["bootout", &domain])
                    .arg(&service_path)
                    .output();
                let status = Command::new(&self.launchctl_bin)
                    .args(["bootstrap", &domain])
                    .arg(&service_path)
                    .output()?;
                if !status.status.success() {
                    let stderr = String::from_utf8_lossy(&status.stderr);
                    return Err(ServiceError::CommandFailed(format!(
                        "launchctl bootstrap failed: {}",
                        stderr.trim()
                    )));
                }
            }
            ServicePlatform::LinuxSystemdUser => {
                let reload = Command::new(&self.systemctl_bin)
                    .args(["--user", "daemon-reload"])
                    .output()?;
                if !reload.status.success() {
                    let stderr = String::from_utf8_lossy(&reload.stderr);
                    return Err(ServiceError::CommandFailed(format!(
                        "systemctl daemon-reload failed: {}",
                        stderr.trim()
                    )));
                }
                let enable = Command::new(&self.systemctl_bin)
                    .args(["--user", "enable", "--now", SYSTEMD_UNIT_NAME])
                    .output()?;
                if !enable.status.success() {
                    let stderr = String::from_utf8_lossy(&enable.stderr);
                    return Err(ServiceError::CommandFailed(format!(
                        "systemctl enable failed: {}",
                        stderr.trim()
                    )));
                }
            }
        }

        Ok(service_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_and_systemd_escaping_handle_special_chars() {
        assert_eq!(xml_escape("a&b<c>\"d'"), "a&amp;b&lt;c&gt;&quot;d&apos;");
        assert_eq!(systemd_escape_arg("/bin/tokonomi"), "/bin/tokonomi");
        assert_eq!(
            systemd_escape_arg("/path with spaces/tokonomi"),
            "\"/path with spaces/tokonomi\""
        );
        assert_eq!(systemd_escape_arg("a\"b\\c"), "\"a\\\"b\\\\c\"");
        let minimal = ServiceSpec {
            binary_path: PathBuf::from("/usr/bin/tokonomi"),
            config_path: None,
            credentials_path: None,
            log_dir: PathBuf::from("/tmp/logs"),
        };
        let plist = render_launchd_plist(&minimal);
        assert!(!plist.contains("--config"));
        assert!(!plist.contains("--credentials"));
        let unit = render_systemd_unit(&minimal);
        assert!(unit.contains("ExecStart=/usr/bin/tokonomi agent run\n"));
        assert!(ServicePlatform::current().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn os_service_installer_writes_files_and_checks_command_exit_codes()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::TempDir::new()?;
        let ok_bin = dir.path().join("ok.sh");
        let fail_bin = dir.path().join("fail.sh");
        let fail_enable = dir.path().join("fail_enable.sh");
        std::fs::write(&ok_bin, "#!/bin/sh\necho 501\nexit 0\n")?;
        std::fs::write(&fail_bin, "#!/bin/sh\necho failed >&2\nexit 1\n")?;
        std::fs::write(
            &fail_enable,
            "#!/bin/sh\nif [ \"$2\" = \"enable\" ]; then exit 1; fi\nexit 0\n",
        )?;
        for p in [&ok_bin, &fail_bin, &fail_enable] {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755))?;
        }

        let home = dir.path().join("home");
        let spec = ServiceSpec {
            binary_path: PathBuf::from("/usr/local/bin/tokonomi"),
            config_path: None,
            credentials_path: None,
            log_dir: home.join("logs"),
        };

        let ok_installer = OsServiceInstaller {
            home_dir: home.clone(),
            launchctl_bin: ok_bin.to_string_lossy().into_owned(),
            systemctl_bin: ok_bin.to_string_lossy().into_owned(),
            id_bin: ok_bin.to_string_lossy().into_owned(),
        };
        let mac_path = ok_installer.install(ServicePlatform::MacOsLaunchd, &spec)?;
        assert!(mac_path.is_file());
        assert!(std::fs::read_to_string(&mac_path)?.contains(LAUNCHD_LABEL));

        let linux_path = ok_installer.install(ServicePlatform::LinuxSystemdUser, &spec)?;
        assert!(linux_path.is_file());
        assert!(std::fs::read_to_string(&linux_path)?.contains("Restart=on-failure"));

        let fail_installer = OsServiceInstaller {
            home_dir: home.clone(),
            launchctl_bin: fail_bin.to_string_lossy().into_owned(),
            systemctl_bin: fail_bin.to_string_lossy().into_owned(),
            id_bin: ok_bin.to_string_lossy().into_owned(),
        };
        assert!(matches!(
            fail_installer.install(ServicePlatform::MacOsLaunchd, &spec),
            Err(ServiceError::CommandFailed(_))
        ));
        assert!(matches!(
            fail_installer.install(ServicePlatform::LinuxSystemdUser, &spec),
            Err(ServiceError::CommandFailed(_))
        ));

        let fail_enable_installer = OsServiceInstaller {
            home_dir: home,
            launchctl_bin: ok_bin.to_string_lossy().into_owned(),
            systemctl_bin: fail_enable.to_string_lossy().into_owned(),
            id_bin: ok_bin.to_string_lossy().into_owned(),
        };
        assert!(matches!(
            fail_enable_installer.install(ServicePlatform::LinuxSystemdUser, &spec),
            Err(ServiceError::CommandFailed(_))
        ));
        Ok(())
    }
}

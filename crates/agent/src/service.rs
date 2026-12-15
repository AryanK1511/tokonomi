use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use thiserror::Error;

pub const LAUNCHD_LABEL: &str = "sh.tokonomi.agent";
pub const SYSTEMD_UNIT_NAME: &str = "tokonomi-agent.service";
pub const HUB_LAUNCHD_LABEL: &str = "sh.tokonomi.hub";
pub const HUB_SYSTEMD_UNIT_NAME: &str = "tokonomi-hub.service";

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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HubServiceSpec {
    pub binary_path: PathBuf,
    pub config_path: Option<PathBuf>,
    pub db_path: Option<PathBuf>,
    pub log_dir: PathBuf,
    pub no_scan: bool,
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

pub fn default_hub_service_path(platform: ServicePlatform, home_dir: &Path) -> PathBuf {
    match platform {
        ServicePlatform::MacOsLaunchd => home_dir
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{HUB_LAUNCHD_LABEL}.plist")),
        ServicePlatform::LinuxSystemdUser => home_dir
            .join(".config")
            .join("systemd")
            .join("user")
            .join(HUB_SYSTEMD_UNIT_NAME),
    }
}

fn build_hub_program_args(spec: &HubServiceSpec) -> Vec<String> {
    let mut args = vec![
        spec.binary_path.to_string_lossy().into_owned(),
        "hub".to_owned(),
        "serve".to_owned(),
    ];
    if let Some(ref cfg) = spec.config_path {
        args.push("--config".to_owned());
        args.push(cfg.to_string_lossy().into_owned());
    }
    if let Some(ref db) = spec.db_path {
        args.push("--db".to_owned());
        args.push(db.to_string_lossy().into_owned());
    }
    if spec.no_scan {
        args.push("--no-scan".to_owned());
    }
    args
}

fn render_plist(label: &str, args: &[String], log_dir: &Path, log_prefix: &str) -> String {
    let stdout_log = log_dir.join(format!("{log_prefix}.stdout.log"));
    let stderr_log = log_dir.join(format!("{log_prefix}.stderr.log"));

    let mut out = String::new();
    let _ = writeln!(out, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let _ = writeln!(
        out,
        "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">"
    );
    let _ = writeln!(out, "<plist version=\"1.0\">");
    let _ = writeln!(out, "<dict>");
    let _ = writeln!(out, "  <key>Label</key>");
    let _ = writeln!(out, "  <string>{label}</string>");
    let _ = writeln!(out, "  <key>ProgramArguments</key>");
    let _ = writeln!(out, "  <array>");
    for arg in args {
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

fn render_unit(description: &str, args: Vec<String>) -> String {
    let escaped: Vec<String> = args.into_iter().map(|a| systemd_escape_arg(&a)).collect();
    let exec_start = escaped.join(" ");

    let mut out = String::new();
    let _ = writeln!(out, "[Unit]");
    let _ = writeln!(out, "Description={description}");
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

pub fn render_launchd_plist(spec: &ServiceSpec) -> String {
    render_plist(
        LAUNCHD_LABEL,
        &build_program_args(spec),
        &spec.log_dir,
        "agent",
    )
}

pub fn render_systemd_unit(spec: &ServiceSpec) -> String {
    render_unit("Tokonomi Usage Agent", build_program_args(spec))
}

pub fn render_hub_launchd_plist(spec: &HubServiceSpec) -> String {
    render_plist(
        HUB_LAUNCHD_LABEL,
        &build_hub_program_args(spec),
        &spec.log_dir,
        "hub",
    )
}

pub fn render_hub_systemd_unit(spec: &HubServiceSpec) -> String {
    render_unit("Tokonomi Hub Server", build_hub_program_args(spec))
}

pub trait ServiceInstaller: Send + Sync {
    fn user_without_linger(&self) -> Option<String> {
        None
    }

    fn install(
        &self,
        platform: ServicePlatform,
        spec: &ServiceSpec,
    ) -> Result<PathBuf, ServiceError>;

    fn install_hub(
        &self,
        _platform: ServicePlatform,
        _spec: &HubServiceSpec,
    ) -> Result<PathBuf, ServiceError> {
        Err(ServiceError::UnsupportedPlatform)
    }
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

    fn install_unit(
        &self,
        platform: ServicePlatform,
        service_path: PathBuf,
        systemd_unit_name: &str,
        log_dir: &Path,
        content: String,
    ) -> Result<PathBuf, ServiceError> {
        fs::create_dir_all(log_dir)?;
        if let Some(parent) = service_path.parent() {
            fs::create_dir_all(parent)?;
        }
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
                    .args(["--user", "enable", "--now", systemd_unit_name])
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

fn user_without_linger(id: &str, loginctl: &str) -> Option<String> {
    let identity = Command::new(id).arg("-un").output().ok()?;
    let user = std::str::from_utf8(&identity.stdout).ok()?.trim();
    if !identity.status.success() || user.is_empty() {
        return None;
    }
    let result = Command::new(loginctl)
        .args(["show-user", user, "-p", "Linger"])
        .output()
        .ok()?;
    (result.status.success() && result.stdout.trim_ascii() == b"Linger=no").then(|| user.to_owned())
}

impl ServiceInstaller for OsServiceInstaller {
    fn user_without_linger(&self) -> Option<String> {
        user_without_linger(&self.id_bin, "loginctl")
    }

    fn install(
        &self,
        platform: ServicePlatform,
        spec: &ServiceSpec,
    ) -> Result<PathBuf, ServiceError> {
        let service_path = default_service_path(platform, &self.home_dir);
        let content = match platform {
            ServicePlatform::MacOsLaunchd => render_launchd_plist(spec),
            ServicePlatform::LinuxSystemdUser => render_systemd_unit(spec),
        };
        self.install_unit(
            platform,
            service_path,
            SYSTEMD_UNIT_NAME,
            &spec.log_dir,
            content,
        )
    }

    fn install_hub(
        &self,
        platform: ServicePlatform,
        spec: &HubServiceSpec,
    ) -> Result<PathBuf, ServiceError> {
        let service_path = default_hub_service_path(platform, &self.home_dir);
        let content = match platform {
            ServicePlatform::MacOsLaunchd => render_hub_launchd_plist(spec),
            ServicePlatform::LinuxSystemdUser => render_hub_systemd_unit(spec),
        };
        self.install_unit(
            platform,
            service_path,
            HUB_SYSTEMD_UNIT_NAME,
            &spec.log_dir,
            content,
        )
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

        let minimal_hub = HubServiceSpec {
            binary_path: PathBuf::from("/usr/bin/tokonomi"),
            config_path: None,
            db_path: None,
            log_dir: PathBuf::from("/tmp/logs"),
            no_scan: false,
        };
        let hub_plist = render_hub_launchd_plist(&minimal_hub);
        assert!(hub_plist.contains(HUB_LAUNCHD_LABEL));
        assert!(!hub_plist.contains("--config"));
        assert!(!hub_plist.contains("--db"));
        let hub_unit = render_hub_systemd_unit(&minimal_hub);
        assert!(hub_unit.contains("ExecStart=/usr/bin/tokonomi hub serve\n"));
        assert!(hub_unit.contains("Description=Tokonomi Hub Server\n"));

        struct AgentOnlyInstaller;
        impl ServiceInstaller for AgentOnlyInstaller {
            fn install(
                &self,
                _platform: ServicePlatform,
                _spec: &ServiceSpec,
            ) -> Result<PathBuf, ServiceError> {
                Ok(PathBuf::from("/tmp/agent"))
            }
        }
        assert!(matches!(
            AgentOnlyInstaller.install_hub(ServicePlatform::MacOsLaunchd, &minimal_hub),
            Err(ServiceError::UnsupportedPlatform)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn linger_check_only_reports_a_confirmed_no() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir()?;
        let id = dir.path().join("id");
        let loginctl = dir.path().join("loginctl");
        fs::write(&id, "#!/bin/sh\n[ \"$1\" = -un ] && echo alice\n")?;
        fs::set_permissions(&id, fs::Permissions::from_mode(0o755))?;
        let check = || user_without_linger(&id.to_string_lossy(), &loginctl.to_string_lossy());
        assert_eq!(check(), None);
        for (output, expected) in [
            ("echo Linger=no", Some("alice")),
            ("echo Linger=yes", None),
            ("echo Linger=no; exit 1", None),
        ] {
            fs::write(
                &loginctl,
                format!(
                    "#!/bin/sh\n[ \"$*\" = 'show-user alice -p Linger' ] || exit 1\n{output}\n"
                ),
            )?;
            fs::set_permissions(&loginctl, fs::Permissions::from_mode(0o755))?;
            assert_eq!(check().as_deref(), expected);
        }
        Ok(())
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

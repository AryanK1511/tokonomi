//! Observe only services registered for the executable being maintained.
use super::{
    err,
    installation::{Operation, Service},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use tokonomi_agent::service::{self, ServicePlatform};

fn command(name: &str, args: &[&str]) -> Result<(bool, String), String> {
    let output = Command::new(name).args(args).output().map_err(err)?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    ))
}

#[derive(Clone)]
pub(super) struct Managed {
    name: &'static str,
    path: PathBuf,
    id: String,
    args: Vec<String>,
    launch: bool,
    deadline: Option<Instant>,
}

impl Managed {
    fn status(&self) -> Result<Option<String>, String> {
        let (ok, text) = if self.launch {
            command("launchctl", &["print", &self.id])?
        } else {
            command(
                "systemctl",
                &["--user", "show", "--property=MainPID", "--value", &self.id],
            )?
        };
        if !ok {
            return if self.launch {
                Ok(None)
            } else {
                Err(format!("could not determine state of {}", self.id))
            };
        }
        let pid = if self.launch {
            text.lines()
                .find_map(|s| s.trim().strip_prefix("pid = "))
                .unwrap_or("0")
        } else {
            text.trim()
        };
        Ok(pid
            .parse::<u32>()
            .ok()
            .filter(|p| *p > 0)
            .map(|p| p.to_string()))
    }

    fn control(&self, verb: &str) -> Result<(), String> {
        let ok = if self.launch {
            match verb {
                "start" => {
                    command(
                        "launchctl",
                        &[
                            "bootstrap",
                            self.id.split_once("/sh.").ok_or("invalid launch domain")?.0,
                            self.path.to_str().ok_or("invalid plist path")?,
                        ],
                    )?
                    .0
                }
                _ => command("launchctl", &["bootout", &self.id])?.0,
            }
        } else {
            command("systemctl", &["--user", verb, &self.id])?.0
        };
        if !ok {
            return Err(format!("{verb} {} failed", self.id));
        }
        // bootout can return while launchd still owns the job and its process.
        if self.launch && verb == "stop" {
            let deadline = Instant::now() + Duration::from_secs(30);
            while command("launchctl", &["print", &self.id])?.0 {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "timed out waiting for launchd to remove {}",
                        self.id
                    ));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        Ok(())
    }

    fn check(&mut self, http: bool, seconds: u32) -> Result<(), String> {
        let deadline = *self
            .deadline
            .get_or_insert_with(|| Instant::now() + Duration::from_secs(seconds.into()));
        let mut port = 7742;
        if http {
            let config = self
                .args
                .windows(2)
                .find(|w| w[0] == "--config")
                .map(|w| PathBuf::from(&w[1]))
                .unwrap_or_else(crate::config::default_config_path);
            if let Ok(raw) = fs::read(&config) {
                let json: serde_json::Value = serde_json::from_slice(&raw).map_err(err)?;
                if let Some(host) = json["hub"]["server"]["url"]
                    .as_str()
                    .and_then(|s| s.strip_prefix("http://"))
                {
                    port = host
                        .trim_end_matches('/')
                        .rsplit_once(':')
                        .and_then(|(_, p)| p.parse::<u16>().ok())
                        .unwrap_or(80);
                }
            }
        }
        while Instant::now() < deadline {
            if self.status()?.is_some()
                && (!http
                    || command(
                        "curl",
                        &[
                            "-q",
                            "--noproxy",
                            "*",
                            "-fs",
                            "--max-time",
                            "1",
                            &format!("http://127.0.0.1:{port}/"),
                        ],
                    )?
                    .0)
            {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Err(format!("{} failed its health check", self.id))
    }
}

pub(super) fn discover(home: &Path, exe: &Path) -> Result<Vec<Managed>, String> {
    let Some(platform) = ServicePlatform::current() else {
        return Ok(Vec::new());
    };
    let launch = platform == ServicePlatform::MacOsLaunchd;
    let mut found = vec![];
    for (name, path) in [
        ("agent", service::default_service_path(platform, home)),
        ("hub", service::default_hub_service_path(platform, home)),
    ] {
        if !path.try_exists().map_err(err)? {
            continue;
        }
        if path.is_symlink() {
            return Err(format!("Ambiguous service: {}", path.display()));
        }
        let (args, id) = if launch {
            let (ok, json) = command(
                "plutil",
                &[
                    "-extract",
                    "ProgramArguments",
                    "json",
                    "-o",
                    "-",
                    path.to_str().ok_or("invalid path")?,
                ],
            )?;
            if !ok {
                return Err("cannot read service registration".into());
            }
            let uid = command("id", &["-u"])?.1;
            (
                serde_json::from_str::<Vec<String>>(&json).map_err(err)?,
                format!("gui/{}/sh.tokonomi.{name}", uid.trim()),
            )
        } else {
            let unit = fs::read_to_string(&path).map_err(err)?;
            let command = unit
                .lines()
                .find_map(|l| l.strip_prefix("ExecStart="))
                .ok_or("invalid service registration")?;
            (
                shlex::split(command).ok_or("invalid ExecStart")?,
                format!("tokonomi-{name}.service"),
            )
        };
        if args.first().is_some_and(|p| {
            let path = Path::new(p);
            path == exe || (path.is_absolute() && path.canonicalize().is_ok_and(|p| p == exe))
        }) && args.get(1).is_some_and(|s| s == name)
        {
            found.push(Managed {
                name,
                path,
                id,
                args: args[1..].to_vec(),
                launch,
                deadline: None,
            });
        }
    }
    Ok(found)
}

pub(super) fn snapshot<'a>(
    services: &'a [Managed],
    args: &'a [Vec<&'a str>],
    exe: &'a Path,
    purge: bool,
) -> Result<(Vec<Service<'a>>, bool), String> {
    let mut running = vec![];
    let mut owned = vec![];
    for (manager, argv) in services.iter().zip(args) {
        let pid = manager.status()?;
        owned.push(Service {
            name: manager.name,
            executable: exe,
            args: argv,
            running: pid.is_some(),
        });
        running.extend(pid);
    }
    #[cfg(unix)]
    let active = {
        let (ok, ps) = command("ps", &["-x", "-o", "pid=,comm="])?;
        if !ok {
            return Err("Unable to check foreground processes".into());
        }
        ps.lines().any(|line| {
            line.trim().split_once(' ').is_some_and(|(pid, cmd)| {
                let binary = Path::new(cmd.trim());
                binary.file_name() == Some(std::ffi::OsStr::new("tokonomi"))
                    && pid != std::process::id().to_string()
                    && !running.iter().any(|p| p == pid)
                    && (purge
                        || binary == exe
                        || fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|p| p == exe)
                        || binary.canonicalize().is_ok_and(|p| p == exe))
            })
        })
    };
    #[cfg(not(unix))]
    let active = {
        let (ok, tasks) = command(
            "tasklist",
            &["/FI", "IMAGENAME eq tokonomi.exe", "/FO", "CSV", "/NH"],
        )?;
        let count = tasks
            .lines()
            .filter(|s| s.to_lowercase().contains("tokonomi.exe"))
            .count();
        if !ok || (purge && count == 0) {
            return Err("Unable to check foreground processes".into());
        }
        count > 1
    };
    Ok((owned, active))
}

impl Managed {
    pub(super) fn args(&self) -> Vec<&str> {
        self.args.iter().map(String::as_str).collect()
    }
}

pub(super) fn apply(managers: &mut [Managed], op: Operation) -> Result<(), String> {
    use Operation::*;
    let name = match &op {
        Start(n, _) | Stop(n) | Unregister(n) | CheckProcess(n, _) => n.as_str(),
        CheckHub(_) => "hub",
        _ => return Err("invalid service action".into()),
    };
    let m = managers
        .iter_mut()
        .find(|s| s.name == name)
        .ok_or("unknown service")?;
    match op {
        Stop(_) => {
            if m.status()?.is_some() {
                m.control("stop")?;
            }
            Ok(())
        }
        Start(_, _) => {
            m.deadline = None;
            m.control("start")
        }
        CheckProcess(_, secs) => m.check(false, secs),
        CheckHub(secs) => m.check(true, secs),
        Unregister(_) => {
            if m.launch {
                if command("launchctl", &["print", &m.id])?.0 {
                    m.control("stop")?;
                }
            } else {
                m.control("disable")?;
            }
            if m.status()?.is_some() {
                return Err(format!("{name} still running. Stop it and retry"));
            }
            fs::remove_file(&m.path).map_err(err)
        }
        _ => Err("invalid action".into()),
    }
}

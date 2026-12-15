//! Installation lifecycle with an injected service manager and user environment.

use std::path::Path;

#[derive(Debug, Clone, Copy)]
pub enum Owner {
    Installer,
    Homebrew,
    Manual,
}

#[derive(Debug)]
pub struct Service<'a> {
    pub name: &'a str,
    pub executable: &'a Path,
    pub args: &'a [&'a str],
    pub running: bool,
}

#[derive(Debug)]
pub struct Installation<'a> {
    pub executable: &'a Path,
    pub owner: Owner,
    pub label: Option<&'a str>,
    pub services: &'a [Service<'a>],
    pub foreground: bool,
}

#[derive(Debug, PartialEq)]
pub enum Operation {
    Stage,
    Stop(String),
    Replace,
    ReplaceMetadata,
    Start(String, Vec<String>),
    CheckProcess(String, u32),
    CheckHub(u32),
    Restore,
    Commit,
    Unregister(String),
    RemovePackage,
    RemovePathEntry,
}

use super::{catalog::Version, err};
use std::fs;
use tokonomi_core::{fs::write_atomic, model::sha256_hex};
type Run<'a> = dyn FnMut(Operation) -> Result<(), String> + 'a;

fn start(service: &Service<'_>, run: &mut Run<'_>) -> Result<(), String> {
    run(Operation::Start(
        service.name.into(),
        service.args.iter().map(|s| s.to_string()).collect(),
    ))?;
    run(Operation::CheckProcess(service.name.into(), 30))?;
    if service.name == "hub" {
        run(Operation::CheckHub(30))?
    }
    Ok(())
}

pub fn upgrade(
    current: &Installation<'_>,
    target: &str,
    exact: bool,
    stable_digest: &str,
    run: &mut Run<'_>,
) -> Result<String, String> {
    use Operation::*;
    if matches!(current.owner, Owner::Homebrew) {
        return Err("Use brew upgrade tokonomi".into());
    }
    let old = current
        .label
        .ok_or("Reinstall a complete release archive including release.json")?;
    let downgrade = Version::parse(target)? < Version::parse(old)?;
    let mut message = format!("tokonomi {old} -> {target} ");
    if downgrade && !exact {
        return Err(format!(
            "{message}would downgrade. Specify an exact version to proceed."
        ));
    }
    if downgrade {
        message.push_str("Warning: the database may be incompatible with the older executable. ")
    }
    if old == target {
        return Ok(format!("{message}(already installed)"));
    }
    if old.split_once("-rc.").is_some_and(|(v, _)| v == target)
        && sha256_hex(&fs::read(current.executable).map_err(err)?) == stable_digest
    {
        run(ReplaceMetadata)?;
        return Ok(format!("{message}(same build)"));
    }
    if current.foreground {
        message.push_str("Manually restart foreground processes. ")
    }
    run(Stage)?;
    let mut stopped = Vec::new();
    for service in current
        .services
        .iter()
        .filter(|s| s.running && s.executable == current.executable)
    {
        if let Err(e) = run(Stop(service.name.into())) {
            let failures: Vec<_> = stopped
                .into_iter()
                .filter_map(|s| start(s, run).err())
                .collect();
            return Err(format!(
                "stop {} failed: {e}. Restart failures: {failures:?}",
                service.name
            ));
        }
        stopped.push(service);
    }
    let mut started = Vec::new();
    let result = (|| {
        run(Replace)?;
        for s in &stopped {
            started.push(s.name);
            start(s, run)?;
        }
        run(Commit)
    })();
    if let Err(error) = result {
        let mut failed = Vec::new();
        for name in started {
            if let Err(e) = run(Stop(name.into())) {
                failed.push(e)
            }
        }
        match run(Restore) {
            Ok(()) => failed.extend(stopped.into_iter().filter_map(|s| start(s, run).err())),
            Err(e) => failed.push(e),
        }
        if failed.is_empty() {
            return Err(format!(
                "{error}. Restored previous installation. Stop foreground processes before retrying."
            ));
        }
        return Err(format!(
            "{error}. Recovery incomplete: {}. Restore the previous executable and release.json together or install a database-compatible build and restart services.",
            failed.join(", ")
        ));
    }
    Ok(message.trim().into())
}

pub fn uninstall(
    current: &Installation<'_>,
    home: &Path,
    cache_home: Option<&Path>,
    purge: bool,
    confirm: &mut dyn FnMut(&str) -> Option<bool>,
    run: &mut Run<'_>,
) -> Result<String, String> {
    use Operation::*;
    let cleanup = if purge {
        let plan = super::purge::Plan::inspect(home, cache_home)?;
        if confirm(&plan.prompt()) != Some(true) {
            return Ok("Uninstall cancelled".into());
        }
        Some(plan)
    } else {
        None
    };
    if current.foreground {
        return Err("Stop active Tokonomi processes and retry uninstall".into());
    }
    let owned = || {
        current
            .services
            .iter()
            .filter(|s| s.executable == current.executable)
    };
    for s in owned().filter(|s| s.running) {
        run(Stop(s.name.into())).map_err(|e| format!("{e}. Stop {} and retry", s.name))?;
    }
    for s in owned() {
        run(Unregister(s.name.into()))?;
    }
    let mut message = String::new();
    if let Some(plan) = cleanup {
        message = plan.remove()?;
    }
    match current.owner {
        Owner::Installer => {
            run(RemovePathEntry)?;
            run(RemovePackage)?;
            message.push_str("Uninstalled Tokonomi.")
        }
        Owner::Homebrew => message.push_str("Run brew uninstall tokonomi to remove the package."),
        Owner::Manual => message.push_str(&format!(
            "Remove {} and {} manually.",
            current.executable.display(),
            current.executable.with_file_name("release.json").display()
        )),
    }
    Ok(message)
}

pub(super) fn path_edit(dir: &Path) -> String {
    format!(
        "\n# Added by Tokonomi\nexport PATH=\"{}:$PATH\"\n",
        dir.display()
            .to_string()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$")
            .replace('`', "\\`")
    )
}

pub fn install(
    destination: &Path,
    existing_on_path: Option<&Path>,
    profile: &Path,
    stage: &mut dyn FnMut(&Path) -> Result<(), String>,
) -> Result<String, String> {
    let dir = destination.parent().ok_or("invalid destination")?;
    if let Some(other) = existing_on_path.or_else(|| {
        destination
            .try_exists()
            .unwrap_or(true)
            .then_some(destination)
    }) {
        return Err(format!(
            "{} already exists. Upgrade it or uninstall before switching.",
            other.display()
        ));
    }
    let metadata = dir.join("release.json");
    if metadata.symlink_metadata().is_ok() {
        return Err(format!("{} is occupied", metadata.display()));
    }
    fs::create_dir_all(dir).map_err(err)?;
    let tmp = tempfile::tempdir_in(dir).map_err(err)?;
    let exe = tmp
        .path()
        .join(destination.file_name().ok_or("invalid executable")?);
    stage(&exe)?;
    let original = match fs::read_to_string(profile) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(err(e)),
    };
    let patch = !std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .any(|p| p == dir)
        && !original
            .lines()
            .any(|s| s.contains("PATH=") && s.contains(dir.to_string_lossy().as_ref()));
    let staged = tmp.path().join("release.json");
    fs::hard_link(&exe, destination).map_err(err)?;
    let mut linked = false;
    let result = (|| {
        if staged.is_file() {
            fs::hard_link(&staged, &metadata).map_err(err)?;
            linked = true;
        }
        if patch {
            if profile.is_symlink() {
                return Err("refusing to overwrite a linked profile".into());
            }
            write_atomic(profile, format!("{original}{}", path_edit(dir)).as_bytes())
                .map_err(err)?;
        }
        Ok(format!(
            "Installed {}. Open a new terminal or add {} to PATH.",
            destination.display(),
            dir.display()
        ))
    })();
    if let Err(mut failure) = result {
        for p in [Some(destination), linked.then_some(metadata.as_path())]
            .into_iter()
            .flatten()
        {
            if let Err(e) = fs::remove_file(p) {
                failure = format!("{failure}. Cleanup failed for {}: {e}", p.display());
            }
        }
        return Err(failure);
    }
    result
}

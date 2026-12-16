//! Installation lifecycle with an injected service manager and user environment.

use std::path::Path;

#[derive(Debug, Clone, Copy)]
pub enum Owner {
    Installer,
    Homebrew,
    HomebrewRc,
    Manual,
}

impl Owner {
    pub(super) fn check_self_upgrade(self) -> Result<(), String> {
        match self {
            Self::Homebrew => Err("Use brew upgrade tokonomi".into()),
            Self::HomebrewRc => Err("Use brew upgrade tokonomi-rc".into()),
            Self::Installer | Self::Manual => Ok(()),
        }
    }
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
use tokonomi_core::model::sha256_hex;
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
    current.owner.check_self_upgrade()?;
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
        Owner::HomebrewRc => {
            message.push_str("Run brew uninstall tokonomi-rc to remove the package.")
        }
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

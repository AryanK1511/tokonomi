//! Installed CLI, release downloads and local replacement transactions.
use super::{
    archive,
    catalog::{Release, Version},
    err,
    installation::{self, Installation, Operation, Owner},
    manifest::{self, Metadata},
    platform, select, services,
    trust::Trusted,
};
use std::{
    env, fs,
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
    process::Command,
};
use tokonomi_core::{fs::write_atomic, model::sha256_hex};

const COMMIT: &str = env!("TOKONOMI_COMMIT");
const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPO: &str = "AryanK1511/tokonomi";

fn homebrew_keg(exe: &Path) -> Option<(&Path, Owner)> {
    let bin = exe.parent()?;
    let prefix = bin.parent()?;
    let formula = prefix.parent()?;
    if !bin.ends_with("bin") || !formula.parent()?.ends_with("Cellar") {
        return None;
    }
    let owner = match formula.file_name()?.to_str()? {
        "tokonomi" => Owner::Homebrew,
        "tokonomi-rc" => Owner::HomebrewRc,
        _ => return None,
    };
    Some((prefix, owner))
}

fn metadata_path(exe: &Path) -> PathBuf {
    if let Some((prefix, _)) = homebrew_keg(exe) {
        return prefix.join("libexec/release.json");
    }
    exe.with_file_name("release.json")
}

fn current_meta(exe: &Path) -> Result<(Metadata, Vec<u8>), String> {
    let json = fs::read(metadata_path(exe)).map_err(err)?;
    let meta = Metadata::parse(&json, platform()?)?;
    if meta.commit != COMMIT
        || meta.label.split('-').next() != Some(VERSION)
        || meta.sha256 != sha256_hex(&fs::read(exe).map_err(err)?)
    {
        return Err("release.json does not match this executable".into());
    }
    Ok((meta, json))
}

fn download(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let out = Command::new("curl")
        .args([
            "-q",
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-time",
            "120",
            "--max-filesize",
            &limit.to_string(),
            url,
        ])
        .output()
        .map_err(err)?;
    if !out.status.success() || out.stdout.len() as u64 > limit {
        return Err(format!(
            "Download failed: {url} {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(out.stdout)
}

fn resolve(request: Option<&str>) -> Result<String, String> {
    if let Some(label) = request
        && !matches!(label, "rc" | "stable")
    {
        Version::parse(label)?;
        return Ok(label.into());
    }
    let mut releases = Vec::new();
    for page in 1.. {
        let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=100&page={page}");
        let rows: Vec<serde_json::Value> =
            serde_json::from_slice(&download(&url, 16 * 1024 * 1024)?).map_err(err)?;
        for row in &rows {
            if let Some(label) = row["tag_name"].as_str().and_then(|t| t.strip_prefix('v'))
                && let Ok(v) = Version::parse(label)
                && row["draft"] == false
                && row["prerelease"] == !v.stable()
            {
                releases.push(Release {
                    label: label.into(),
                    commit: String::new(),
                    url: String::new(),
                    published: true,
                });
            }
        }
        if rows.len() < 100 {
            break;
        }
    }
    select(&releases, request)
}

fn asset(label: &str, name: &str) -> Result<Vec<u8>, String> {
    download(
        &format!("https://github.com/{REPO}/releases/download/v{label}/{name}"),
        if name.ends_with(".gz") || name.ends_with(".zip") {
            268435456
        } else {
            65536
        },
    )
}

fn authenticate(label: &str, json: &[u8]) -> Result<(Metadata, String), String> {
    let os = platform()?;
    let sums = asset(label, "SHA256SUMS")?;
    let sig = asset(label, "SHA256SUMS.sig")?;
    let verified = manifest::check_sums(&sums, &sig, label, &Trusted)?;
    manifest::matches_digest(&verified, &manifest::metadata_name(os), json)?;
    let meta = Metadata::parse(json, os)?;
    if meta.label != label
        || verified.get(manifest::binary_name(os).as_str()).copied() != Some(&meta.sha256)
    {
        return Err("inconsistent release metadata".into());
    }
    Ok((meta, verified[archive::filename(os).as_str()].to_string()))
}

fn executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(err)?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn update(
    app: &Installation<'_>,
    request: Option<&str>,
    managers: &mut [services::Managed],
) -> Result<String, String> {
    let exe = app.executable;
    let (installed, old_json) =
        current_meta(exe).map_err(|e| format!("{e}. Reinstall a complete archive."))?;
    authenticate(&installed.label, &old_json)?;
    let label = resolve(request)?;
    let exact = request.is_some_and(|s| !matches!(s, "stable" | "rc"));
    let json = asset(&label, &manifest::metadata_name(platform()?))?;
    let (meta, digest) = authenticate(&label, &json)?;
    eprintln!("tokonomi {} -> {label}", installed.label);
    if exact && Version::parse(&label)? < Version::parse(&installed.label)? {
        eprintln!("Warning: an older build may be incompatible with this database.")
    }
    let dir =
        tempfile::tempdir_in(exe.parent().ok_or("invalid installation path")?).map_err(err)?;
    let staged = dir.path().join("new");
    let backup = dir.path().join("previous");
    let metadata = metadata_path(exe);
    let mut preserve = false;
    let outcome = installation::upgrade(
        app,
        &label,
        exact,
        &meta.sha256,
        &mut |action| match action {
            Operation::Stage => {
                let archive = asset(&label, &archive::filename(&meta.platform))?;
                if sha256_hex(&archive) != digest {
                    return Err("archive checksum mismatch".into());
                }
                let (bytes, embedded) = archive::unpack(&meta.platform, &archive)?;
                if embedded != json || sha256_hex(&bytes) != meta.sha256 {
                    return Err("invalid archive payload".into());
                }
                fs::write(&staged, bytes).map_err(err)?;
                executable(&staged)?;
                fs::write(dir.path().join("release.json"), &old_json).map_err(err)
            }
            Operation::Replace => {
                fs::rename(exe, &backup)
                    .map_err(|e| format!("Stop foreground processes and retry: {e}"))?;
                fs::rename(&staged, exe).map_err(err)?;
                write_atomic(&metadata, &json).map_err(err)
            }
            Operation::ReplaceMetadata => write_atomic(&metadata, &json).map_err(err),
            Operation::Restore => {
                if backup.exists() {
                    preserve = true;
                    fs::rename(&backup, exe).map_err(err)?;
                    write_atomic(&metadata, &old_json).map_err(err)?;
                    preserve = false;
                }
                Ok(())
            }
            Operation::Commit => Ok(()),
            service => services::apply(managers, service),
        },
    );
    if preserve {
        return Err(format!(
            "{} Backup saved at {}",
            outcome.err().unwrap_or_default(),
            dir.keep().display()
        ));
    }
    outcome
}

fn owner(exe: &Path, home: &Path) -> Owner {
    if let Some((_, owner)) = homebrew_keg(exe) {
        return owner;
    }
    let local = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_default();
    if platform()
        .and_then(|p| super::installer_bin(p, home, &local))
        .is_ok_and(|dest| {
            dest == exe || (!dest.is_symlink() && dest.canonicalize().is_ok_and(|p| p == exe))
        })
        && exe.with_file_name(".tokonomi-installed").is_file()
    {
        return Owner::Installer;
    }
    Owner::Manual
}

fn remove_path(exe: &Path, home: &Path) -> Result<(), String> {
    let dir = exe.parent().ok_or("missing install directory")?;
    let marker = fs::read_to_string(dir.join(".tokonomi-installed")).map_err(err)?;
    #[cfg(windows)]
    if marker.trim() == "windows-path" {
        let status=Command::new("powershell.exe").args(["-NoProfile","-Command",r#"$p=[Environment]::GetEnvironmentVariable('Path','User');[Environment]::SetEnvironmentVariable('Path', (($p.Split(';') | Where-Object { $_ -ne $env:TOKONOMI_DIR }) -join ';'),'User')"#]).env("TOKONOMI_DIR",dir).status().map_err(err)?;
        if !status.success() {
            return Err("Failed to remove PATH entry".into());
        }
    }
    for profile in [".zshrc", ".bashrc", ".profile", ".bash_profile"] {
        let path = home.join(profile);
        if marker.trim() == profile && path.is_file() && !path.is_symlink() {
            let text = fs::read_to_string(&path).map_err(err)?;
            let edit = installation::path_edit(dir);
            if text.contains(&edit) {
                let mut tmp = tempfile::NamedTempFile::new_in(home).map_err(err)?;
                tmp.write_all(text.replacen(&edit, "", 1).as_bytes())
                    .map_err(err)?;
                tmp.as_file()
                    .set_permissions(path.metadata().map_err(err)?.permissions())
                    .map_err(err)?;
                tmp.persist(&path).map_err(err)?;
            }
        }
    }
    Ok(())
}

fn remove_package(exe: &Path) -> Result<(), String> {
    fs::remove_file(metadata_path(exe)).map_err(err)?;
    fs::remove_file(exe.with_file_name(".tokonomi-installed")).map_err(err)?;
    #[cfg(windows)]
    {
        let script = "Wait-Process -Id $env:TOKONOMI_PID -ErrorAction SilentlyContinue; Remove-Item -LiteralPath $env:TOKONOMI_EXE";
        Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", script])
            .env("TOKONOMI_EXE", exe)
            .env("TOKONOMI_PID", std::process::id().to_string())
            .spawn()
            .map_err(err)?;
        Ok(())
    }
    #[cfg(not(windows))]
    fs::remove_file(exe).map_err(err)
}

pub(crate) fn maintenance(command: &str, args: &[String]) -> Result<String, String> {
    let exe = env::current_exe().map_err(err)?;
    // macOS can return Homebrew's PATH symlink instead of the executable in the Cellar.
    #[cfg(target_os = "macos")]
    let exe = exe.canonicalize().unwrap_or(exe);
    if command == "--version" && args.is_empty() {
        let label = current_meta(&exe)
            .map(|(m, _)| m.label)
            .unwrap_or_else(|_| VERSION.into());
        return Ok(format!("tokonomi {label} ({COMMIT:.12})"));
    }
    let home = crate::config::home_dir().ok_or("missing home directory")?;
    let owner = owner(&exe, &home);
    let purge = args.len() == 1 && args[0] == "--purge";
    let upgrade = command == "upgrade";
    if !(upgrade && args.len() <= 1 || command == "uninstall" && (purge || args.is_empty())) {
        return Err(
            "expected --version, upgrade [stable|rc|<label>] or uninstall [--purge]".into(),
        );
    }
    if upgrade {
        owner.check_self_upgrade()?;
    }
    if upgrade
        && let Some(label) = args.first()
        && !matches!(label.as_str(), "stable" | "rc")
    {
        Version::parse(label)?;
    }
    let meta = current_meta(&exe).ok();
    if upgrade && meta.is_none() {
        return Err("Reinstall the complete archive with release.json before upgrading".into());
    }
    if purge && !std::io::stdin().is_terminal() {
        return Err("Purge requires interactive confirmation".into());
    }
    let lock_path = home.join(".tokonomi-maintenance.lock");
    let lock = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(err)?;
    lock.try_lock()
        .map_err(|_| "Another installation operation is in progress")?;
    let mut managers = services::discover(&home, &exe)?;
    let view = managers.clone();
    let args_view: Vec<_> = view.iter().map(|m| m.args()).collect();
    let (list, foreground) = services::snapshot(&view, &args_view, &exe, purge)?;
    let app = Installation {
        executable: &exe,
        owner,
        label: meta.as_ref().map(|(m, _)| m.label.as_str()),
        services: &list,
        foreground,
    };
    if upgrade {
        return update(&app, args.first().map(String::as_str), &mut managers);
    }
    let cache = env::var_os("XDG_CACHE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    installation::uninstall(
        &app,
        &home,
        cache.as_deref(),
        purge,
        &mut |prompt| {
            eprint!("{prompt}");
            std::io::stderr().flush().ok()?;
            let mut answer = String::new();
            std::io::stdin().read_line(&mut answer).ok()?;
            Some(matches!(answer.trim(), "y" | "yes" | "Y" | "YES"))
        },
        &mut |action| match action {
            Operation::RemovePathEntry => remove_path(&exe, &home),
            Operation::RemovePackage => remove_package(&exe),
            service => services::apply(&mut managers, service),
        },
    )
}

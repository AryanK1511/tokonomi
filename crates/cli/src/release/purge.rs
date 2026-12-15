//! Preview and remove only known local data paths, without traversing redirects.
use super::err;
use crate::pricing_cache::{LITELLM_CACHE_FILE, MODELS_DEV_CACHE_FILE};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

pub(super) struct Plan {
    files: Vec<PathBuf>,
    kept: Vec<PathBuf>,
}

fn redirected(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn safe(path: &Path) -> Result<bool, String> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Ok(false);
    }
    for parent in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        #[cfg(target_os = "macos")]
        if matches!(parent.to_str(), Some("/var" | "/tmp")) {
            continue;
        }
        match parent.symlink_metadata() {
            Ok(meta) if redirected(&meta) => return Ok(false),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(e) => return Err(format!("{}: {e}", parent.display())),
        }
    }
    Ok(true)
}

impl Plan {
    pub(super) fn inspect(home: &Path, cache: Option<&Path>) -> Result<Self, String> {
        let mut plan = Self {
            files: vec![],
            kept: vec![],
        };
        let config = home.join(".config/tokonomi/config.json");
        let data = home.join(".local/share/tokonomi");
        let db = data.join("tokonomi.sqlite");
        if safe(&config)? && config.try_exists().map_err(err)? {
            let value: serde_json::Value = serde_json::from_slice(&fs::read(&config).map_err(err)?)
                .map_err(|e| format!("Cannot check custom paths in {}: {e}", config.display()))?;
            if let Some(custom) = value["db_path"]
                .as_str()
                .map(PathBuf::from)
                .filter(|p| p != &db)
            {
                plan.kept.push(custom.with_file_name("traces"));
                plan.kept.push(custom);
            }
            if let Some(sources) = value["sources"].as_object() {
                for dirs in sources
                    .values()
                    .filter_map(|s| s.get("dirs").and_then(|v| v.as_array()))
                {
                    plan.kept
                        .extend(dirs.iter().filter_map(|d| d.as_str().map(PathBuf::from)));
                }
            }
        }
        for p in [
            config,
            home.join(".config/tokonomi/credentials.json"),
            db,
            data.join("tokonomi.sqlite-wal"),
            data.join("tokonomi.sqlite-shm"),
            data.join("tokonomi.sqlite-journal"),
        ] {
            plan.add(p)?;
        }
        plan.traces(&data, data.join("traces"), 0)?;
        let default_cache = home.join(".cache");
        for dir in
            std::iter::once(default_cache.as_path()).chain(cache.filter(|p| *p != default_cache))
        {
            let pricing = dir.join("tokonomi/pricing");
            for name in [LITELLM_CACHE_FILE, MODELS_DEV_CACHE_FILE, "rates"] {
                plan.add(pricing.join(name))?;
            }
        }
        Ok(plan)
    }

    fn protected(&self, path: &Path) -> Result<bool, String> {
        Ok(!safe(path)?
            || self
                .kept
                .iter()
                .any(|p| path.starts_with(p) || p.starts_with(path)))
    }

    // Preview individual chunks so files added after confirmation are never removed.
    fn traces(&mut self, root: &Path, dir: PathBuf, depth: usize) -> Result<(), String> {
        if self.protected(&dir)? {
            self.kept.push(dir);
        } else if dir.try_exists().map_err(err)? {
            for entry in fs::read_dir(&dir).map_err(err)? {
                let entry = entry.map_err(err)?;
                let path = entry.path();
                let key = path
                    .strip_prefix(root)
                    .map_err(err)?
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/");
                if depth < 3 && entry.file_type().map_err(err)?.is_dir() {
                    self.traces(root, path, depth + 1)?;
                } else if (depth == 0 && key.ends_with(".zst"))
                    || tokonomi_core::blob::is_valid_key(&key)
                {
                    self.add(path)?;
                } else {
                    self.kept.push(path);
                }
            }
        }
        Ok(())
    }

    fn add(&mut self, path: PathBuf) -> Result<(), String> {
        if self.protected(&path)? {
            self.kept.push(path);
        } else if path.try_exists().map_err(err)? {
            if path.is_file() {
                self.files.push(path)
            } else {
                self.kept.push(path)
            }
        }
        Ok(())
    }
    fn retained(&self) -> String {
        self.kept
            .iter()
            .map(|p| format!("Keeping {}\n", p.display()))
            .collect()
    }
    pub(super) fn prompt(&self) -> String {
        let paths: String = self
            .files
            .iter()
            .map(|p| format!("Delete {}\n", p.display()))
            .collect();
        format!(
            "{}{}Uninstall and permanently delete the listed data? [y/N] ",
            self.retained(),
            paths
        )
    }
    pub(super) fn remove(self) -> Result<String, String> {
        let retained = self.retained();
        for p in self.files {
            if !safe(&p)? {
                return Err(format!("Refusing redirected path: {}", p.display()));
            }
            fs::remove_file(&p).map_err(|e| format!("Could not remove {}: {e}", p.display()))?;
        }
        Ok(retained)
    }
}

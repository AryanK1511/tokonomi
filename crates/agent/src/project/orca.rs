use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Deserialize)]
struct History {
    #[serde(rename = "schemaVersion")]
    version: u32,
    worktrees: Vec<(String, String)>,
}

fn unique<T>(values: &HashSet<T>) -> Option<&T> {
    if values.len() == 1 {
        values.iter().next()
    } else {
        None
    }
}

pub(super) fn worktree_roots(home: &Path) -> HashMap<PathBuf, PathBuf> {
    let path = home.join("Library/Application Support/orca/orca-usage-worktree-history.json");
    let Some(history) = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<History>(&bytes).ok())
        .filter(|history| history.version == 1)
    else {
        return HashMap::new();
    };

    let mut checkouts = HashMap::<_, HashSet<_>>::new();
    let mut owners = HashMap::<_, HashSet<_>>::new();
    for (key, _) in &history.worktrees {
        let Some((id, raw)) = key.split_once("::") else {
            continue;
        };
        let path = Path::new(raw);
        if id.is_empty() || !path.is_absolute() || path == home || path.parent().is_none() {
            continue;
        }
        if path.join(".git").is_dir() {
            checkouts.entry(id).or_default().insert(path);
        }
        owners.entry(path).or_default().insert(id);
    }

    let mut roots = HashMap::new();
    for (path, ids) in &owners {
        if let Some(id) = unique(ids)
            && let Some(repo) = checkouts.get(id).and_then(unique)
            && path != repo
            && owners.get(repo) == Some(ids)
        {
            roots.insert(path.to_path_buf(), repo.to_path_buf());
        }
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::super::ProjectResolver;
    use std::fs;

    #[test]
    fn deleted_worktrees_use_repository_ids_and_respect_live_roots()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let history = home.join("Library/Application Support/orca");
        fs::create_dir_all(&history)?;
        for owner in ["a", "b"] {
            let git = home.join(owner).join("app/.git");
            fs::create_dir_all(&git)?;
            fs::write(
                git.join("config"),
                format!("[remote \"origin\"]\nurl = git@GitHub.com:{owner}/app.git\n"),
            )?;
        }
        let entries = [
            ("a", "a/app"),
            ("b", "b/app"),
            ("a", "removed"),
            ("a", "reused"),
            ("b", "reused"),
            ("a", "live"),
        ]
        .map(|(id, path)| (format!("{id}::{}", home.join(path).display()), "label"));
        fs::write(
            history.join("orca-usage-worktree-history.json"),
            serde_json::to_vec(&serde_json::json!({"schemaVersion": 1, "worktrees": entries}))?,
        )?;
        let live = home.join("live");
        fs::create_dir(&live)?;
        fs::write(
            live.join(".git"),
            "gitdir: ../a/app/.git/worktrees/pruned\n",
        )?;
        let mut resolver = ProjectResolver::new(Some(home.to_owned()));
        let origin = Some("github.com/a/app");
        assert_eq!(
            resolver.resolve(Some(&home.join("removed/web"))).as_deref(),
            origin
        );
        assert_eq!(
            resolver.stored_worktree_origin("~/removed/web").as_deref(),
            origin
        );
        assert_eq!(
            resolver.stored_worktree_origin("~/live/src").as_deref(),
            origin
        );
        assert_eq!(resolver.stored_worktree_origin("~/reused"), None);
        assert_eq!(resolver.stored_worktree_origin("~/removed-other"), None);
        assert_eq!(resolver.stored_worktree_origin("~/removed/../a/app"), None);
        fs::create_dir_all(live.join("nested/.git"))?;
        assert_eq!(resolver.stored_worktree_origin("~/live/nested"), None);
        fs::write(live.join(".git"), "gitdir: ../b/app/.git/worktrees/new\n")?;
        assert_eq!(resolver.stored_worktree_origin("~/live"), None);
        assert_eq!(
            resolver.resolve(Some(&live)).as_deref(),
            Some("github.com/b/app")
        );
        Ok(())
    }
}

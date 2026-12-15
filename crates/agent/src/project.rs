mod orca;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

fn clean_repo_path(raw_path: &str) -> Option<&str> {
    let trimmed = raw_path
        .trim()
        .trim_start_matches('/')
        .trim_end_matches('/');
    let without_git = trimmed
        .strip_suffix(".git")
        .unwrap_or(trimmed)
        .trim_end_matches('/');
    if without_git.is_empty() {
        None
    } else {
        Some(without_git)
    }
}

fn strip_host_credentials_and_port(authority: &str) -> Option<String> {
    let without_creds = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host_part)| host_part);
    let host = if without_creds.starts_with('[') {
        let end = without_creds.find(']')?;
        &without_creds[..=end]
    } else {
        without_creds
            .split_once(':')
            .map_or(without_creds, |(h, _)| h)
    };
    let host = host.trim();
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

pub fn normalize_remote_url(raw_url: &str) -> Option<String> {
    let url = raw_url.trim();
    if url.is_empty() || url.starts_with('/') || url.starts_with('.') {
        return None;
    }

    if let Some((scheme, rest)) = url.split_once("://") {
        if scheme.eq_ignore_ascii_case("file") {
            return None;
        }
        let (authority, path_part) = rest.split_once('/')?;
        let host = strip_host_credentials_and_port(authority)?;
        let path = clean_repo_path(path_part)?;
        return Some(format!("{host}/{path}"));
    }

    if let Some((left, right)) = url.split_once(':') {
        if left.contains('/') {
            return None;
        }
        let host_raw = left.rsplit_once('@').map_or(left, |(_, h)| h).trim();
        if host_raw.is_empty() {
            return None;
        }
        let host = host_raw.to_ascii_lowercase();
        let path = clean_repo_path(right)?;
        return Some(format!("{host}/{path}"));
    }

    None
}

fn strip_ini_inline_comment(val: &str) -> &str {
    let mut in_quotes = false;
    for (idx, ch) in val.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '#' | ';' if !in_quotes => return val[..idx].trim(),
            _ => {}
        }
    }
    val.trim()
}

pub fn parse_git_origin_url(config_text: &str) -> Option<String> {
    let mut in_origin_section = false;

    for raw_line in config_text.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            let inner = line[1..line.len() - 1].trim();
            in_origin_section = if let Some((section, sub)) = inner.split_once(char::is_whitespace)
            {
                let sub_trimmed = sub.trim();
                section.eq_ignore_ascii_case("remote")
                    && sub_trimmed
                        .strip_prefix('"')
                        .and_then(|s| s.strip_suffix('"'))
                        == Some("origin")
            } else {
                false
            };
            continue;
        }
        if in_origin_section
            && let Some((key, val)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
        {
            let cleaned = strip_ini_inline_comment(val);
            let unquoted = cleaned
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(cleaned)
                .trim();
            if !unquoted.is_empty() {
                return Some(unquoted.to_owned());
            }
        }
    }

    None
}

pub fn normalize_tilde_path(path: &Path, home_dir: Option<&Path>) -> String {
    let cleaned = trim_trailing_separator(path);
    if let Some(home) = home_dir {
        let clean_home = trim_trailing_separator(home);
        if cleaned == clean_home {
            return "~".to_owned();
        }
        if let Ok(rel) = cleaned.strip_prefix(&clean_home) {
            let rel_str = rel.to_string_lossy();
            if rel_str.is_empty() {
                return "~".to_owned();
            }
            return format!("~/{rel_str}");
        }
    }
    cleaned.to_string_lossy().into_owned()
}

fn trim_trailing_separator(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() && raw.starts_with('/') {
        PathBuf::from("/")
    } else {
        PathBuf::from(trimmed)
    }
}

fn config_origin(git_dir: &Path) -> Option<String> {
    let config = fs::read_to_string(git_dir.join("config")).ok()?;
    normalize_remote_url(&parse_git_origin_url(&config)?)
}

fn git_config_dir(repo_dir: &Path, dot_git: &Path) -> Option<PathBuf> {
    if dot_git.is_dir() {
        return Some(dot_git.to_owned());
    }
    if !dot_git.is_file() {
        return None;
    }
    let content = fs::read_to_string(dot_git).ok()?;
    let raw = content
        .lines()
        .find_map(|line| line.trim().strip_prefix("gitdir:"))?
        .trim();
    if raw.is_empty() {
        return None;
    }
    let gitdir = repo_dir.join(raw);
    if !gitdir.exists() {
        let worktrees = gitdir.parent()?;
        let common = worktrees.parent()?;
        if worktrees.ends_with("worktrees") && common.ends_with(".git") {
            return Some(common.to_owned());
        }
        return None;
    }
    if let Ok(common) = fs::read_to_string(gitdir.join("commondir"))
        && !common.trim().is_empty()
        && config_origin(&gitdir).is_none()
    {
        return Some(gitdir.join(common.trim()));
    }
    Some(gitdir)
}

#[derive(Clone, Debug, Default)]
pub struct ProjectResolver {
    home_dir: Option<PathBuf>,
    cache: HashMap<PathBuf, Option<String>>,
    worktrees: HashMap<PathBuf, Option<String>>,
    indexed: HashSet<PathBuf>,
}

impl ProjectResolver {
    pub fn new(home_dir: Option<PathBuf>) -> Self {
        let mut resolver = Self {
            home_dir,
            ..Self::default()
        };
        if let Some(home) = &resolver.home_dir {
            let t3 = std::env::var_os("T3CODE_HOME")
                .map(PathBuf::from)
                .filter(|dir| dir.is_absolute())
                .unwrap_or_else(|| home.join(".t3"));
            let roots = orca::worktree_roots(home)
                .into_iter()
                .chain(tokonomi_integrations::t3::worktree_roots(&t3));
            let mut origins = HashMap::new();
            for (path, repo) in roots {
                let origin = origins.entry(repo).or_insert_with_key(|root| {
                    config_origin(&git_config_dir(root, &root.join(".git"))?)
                });
                if let Some(origin) = origin {
                    resolver.record_origin(&path, origin);
                }
            }
        }
        resolver
    }

    fn record_origin(&mut self, path: &Path, origin: &str) {
        if !path.is_absolute()
            || path.parent().is_none()
            || Some(path) == self.home_dir.as_deref()
            || path
                .components()
                .any(|c| c == std::path::Component::ParentDir)
        {
            return;
        }
        let next = match self.worktrees.get(path) {
            Some(None) => return,
            Some(Some(prior)) if prior == origin => return,
            Some(_) => None,
            None => Some(origin.to_owned()),
        };
        self.worktrees.insert(path.to_owned(), next);
        self.cache.retain(|cwd, _| !cwd.starts_with(path));
    }

    pub(crate) fn observe_checkout(&mut self, cwd: &Path, recorded_origin: Option<&str>) {
        if !cwd.is_absolute() {
            return;
        }
        if let Some(origin) = recorded_origin
            && matches!(cwd.try_exists(), Ok(false))
        {
            self.record_origin(cwd, origin);
        }
        let Some(root) = cwd.ancestors().find(|dir| dir.join(".git").exists()) else {
            return;
        };
        let Some(git) = git_config_dir(root, &root.join(".git")) else {
            return;
        };
        self.index_worktrees(git);
    }

    fn index_worktrees(&mut self, git: PathBuf) {
        let git = git.canonicalize().unwrap_or(git);
        if !self.indexed.insert(git.clone()) {
            return;
        }
        let Ok(entries) = fs::read_dir(git.join("worktrees")) else {
            return;
        };
        let Some(origin) = config_origin(&git) else {
            return;
        };
        for entry in entries.flatten() {
            if let Ok(raw) = fs::read_to_string(entry.path().join("gitdir")) {
                let link = entry.path().join(raw.trim());
                if link.ends_with(".git")
                    && let Some(path) = link.parent()
                {
                    self.record_origin(path, &origin);
                }
            }
        }
    }

    pub fn resolve(&mut self, cwd: Option<&Path>) -> Option<String> {
        let cwd = cwd?;
        if cwd.as_os_str().is_empty() {
            return None;
        }
        let key = trim_trailing_separator(cwd);
        if let Some(cached) = self.cache.get(&key) {
            return cached.clone();
        }
        let resolved = self
            .find_nearest_git_origin(&key)
            .or_else(|| Some(normalize_tilde_path(&key, self.home_dir.as_deref())));
        self.cache.insert(key, resolved.clone());
        resolved
    }

    fn find_nearest_git_origin(&mut self, start: &Path) -> Option<String> {
        for dir in start.ancestors() {
            let dot_git = dir.join(".git");
            if dot_git.exists() {
                let git = git_config_dir(dir, &dot_git)?;
                let origin = config_origin(&git);
                self.index_worktrees(git);
                return origin;
            }
            if let Some(origin) = self.worktrees.get(dir) {
                if dir.try_exists().ok()? {
                    return None;
                }
                return origin.clone();
            }
        }
        None
    }

    pub(crate) fn stored_worktree_origin(&mut self, project: &str) -> Option<String> {
        let path = Path::new(project);
        let path = match path.strip_prefix("~") {
            Ok(relative) => self.home_dir.as_ref()?.join(relative),
            Err(_) => path.to_owned(),
        };
        if path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        {
            return None;
        }
        if !path.is_absolute() {
            return None;
        }
        if let Some(expected) = path.ancestors().find_map(|dir| self.worktrees.get(dir)) {
            let expected = expected.clone()?;
            return self
                .find_nearest_git_origin(&path)
                .filter(|actual| actual == &expected);
        }
        let root = path.ancestors().find(|dir| dir.join(".git").exists())?;
        let dot_git = root.join(".git");
        if !dot_git.is_file() {
            return None;
        }
        config_origin(&git_config_dir(root, &dot_git)?)
    }

    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }

    pub fn clear_cache(&mut self) {
        self.cache.clear();
    }
}

#[derive(Clone, Debug, Default)]
pub struct SessionProjectTracker {
    session_projects: HashMap<String, String>,
    parents: HashMap<String, String>,
}

impl SessionProjectTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_session_project(&mut self, session_id: &str, project: String) {
        if !session_id.is_empty() && !project.is_empty() {
            self.session_projects.insert(session_id.to_owned(), project);
        }
    }

    pub(crate) fn record_parent(&mut self, session_id: &str, parent: Option<&str>) {
        if let Some(id) = parent.filter(|id| !id.is_empty() && *id != session_id) {
            self.parents.insert(session_id.to_owned(), id.to_owned());
        }
    }

    pub fn resolve_for_session(
        &mut self,
        session_id: &str,
        parent_session_id: Option<&str>,
        cwd: Option<&Path>,
        resolver: &mut ProjectResolver,
    ) -> Option<String> {
        self.record_parent(session_id, parent_session_id);
        if let Some(project) = resolver.resolve(cwd) {
            self.record_session_project(session_id, project.clone());
            return Some(project);
        }

        // Walk known parents even when their files have not been committed yet.
        let mut current = session_id;
        let mut seen = std::collections::HashSet::new();
        while let Some(parent) = self.parents.get(current) {
            if !seen.insert(parent) {
                break;
            }
            if let Some(project) = self.session_projects.get(parent).cloned() {
                self.record_session_project(session_id, project.clone());
                return Some(project);
            }
            current = parent;
        }
        self.session_projects.get(session_id).cloned()
    }

    pub fn get(&self, session_id: &str) -> Option<&str> {
        self.session_projects.get(session_id).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn url_ini_tilde_and_tracker_edge_cases() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            normalize_remote_url("https://[::1]:8443/org/repo.git"),
            Some("[::1]/org/repo".to_owned())
        );
        assert_eq!(normalize_remote_url("https:///org/repo.git"), None);
        assert_eq!(normalize_remote_url("https://github.com/"), None);
        assert_eq!(normalize_remote_url("https://github.com/.git"), None);
        assert_eq!(normalize_remote_url("./relative/repo.git"), None);
        assert_eq!(normalize_remote_url("foo/bar:baz"), None);
        assert_eq!(normalize_remote_url(":owner/repo.git"), None);
        assert_eq!(normalize_remote_url("no-scheme-no-colon"), None);

        let cfg = "; comment\n# comment\n[remote \"origin\"]\n  URL = \"https://GitHub.com/a/b.git\" # inline\n";
        assert_eq!(
            parse_git_origin_url(cfg),
            Some("https://GitHub.com/a/b.git".to_owned())
        );
        assert_eq!(parse_git_origin_url("[core]\n\tbare = false\n"), None);
        assert_eq!(
            parse_git_origin_url("[remote \"origin\"]\n[bogus\nurl = https://h.com/o/r\n"),
            Some("https://h.com/o/r".to_owned())
        );
        assert_eq!(strip_ini_inline_comment("\"a#b;c\" ; tail"), "\"a#b;c\"");
        assert_eq!(strip_ini_inline_comment("x # tail"), "x");
        assert_eq!(normalize_remote_url("/x://host/o/r"), None);
        assert_eq!(normalize_remote_url(".host:o/r"), None);

        assert_eq!(normalize_tilde_path(Path::new("/"), None), "/");
        assert_eq!(
            normalize_tilde_path(Path::new("/Users/alice/"), Some(Path::new("/Users/alice/"))),
            "~"
        );

        let dir = TempDir::new()?;
        let sub_repo = dir.path().join("submod");
        let mod_git = dir.path().join("modgit");
        std::fs::create_dir_all(&sub_repo)?;
        std::fs::create_dir_all(&mod_git)?;
        std::fs::write(sub_repo.join(".git"), "gitdir: ../modgit\n")?;
        std::fs::write(
            mod_git.join("config"),
            "[remote \"origin\"]\n\turl = git@Example.com:team/mod.git\n",
        )?;
        let mut resolver = ProjectResolver::new(None);
        assert_eq!(
            resolver.resolve(Some(&sub_repo)),
            Some("example.com/team/mod".to_owned())
        );

        let mut tracker = SessionProjectTracker::new();
        tracker.record_session_project("", "ignored".to_owned());
        tracker.record_session_project("s1", String::new());
        assert_eq!(tracker.get("s1"), None);
        tracker.record_session_project("s1", "github.com/a/b".to_owned());
        assert_eq!(tracker.get("s1"), Some("github.com/a/b"));
        assert_eq!(
            tracker.resolve_for_session("s1", None, None, &mut resolver),
            Some("github.com/a/b".to_owned())
        );
        Ok(())
    }
}

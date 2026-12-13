pub mod live;

use std::path::{Path, PathBuf};

use tokonomi_core::config::SourcesSection;

pub use tokonomi_core::config::WatcherSection as WatcherConfig;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SourcesConfig {
    pub claude_projects_dirs: Vec<PathBuf>,
    pub codex_sessions_dirs: Vec<PathBuf>,
    pub antigravity_dirs: Vec<PathBuf>,
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

pub fn default_source_dirs(home: &Path) -> SourcesConfig {
    SourcesConfig {
        claude_projects_dirs: vec![home.join(".claude").join("projects")],
        codex_sessions_dirs: vec![home.join(".codex").join("sessions")],
        antigravity_dirs: vec![
            home.join(".gemini")
                .join("antigravity-cli")
                .join("conversations"),
            home.join("Library")
                .join("Application Support")
                .join("orca")
                .join("agy-sessions")
                .join("*")
                .join("conversations"),
        ],
    }
}

pub fn resolve_sources(configured: &SourcesSection, home: &Path) -> SourcesConfig {
    let defaults = default_source_dirs(home);
    let pick = |enabled: bool, dirs: &Option<Vec<PathBuf>>, fallback: Vec<PathBuf>| {
        if !enabled {
            return Vec::new();
        }
        dirs.as_ref()
            .unwrap_or(&fallback)
            .iter()
            .flat_map(|d| expand_star(d))
            .collect()
    };
    SourcesConfig {
        claude_projects_dirs: pick(
            configured.claude_code.enabled,
            &configured.claude_code.projects_dirs,
            defaults.claude_projects_dirs,
        ),
        codex_sessions_dirs: pick(
            configured.codex.enabled,
            &configured.codex.sessions_dirs,
            defaults.codex_sessions_dirs,
        ),
        antigravity_dirs: pick(
            configured.antigravity.enabled,
            &configured.antigravity.conversations_dirs,
            defaults.antigravity_dirs,
        ),
    }
}

fn expand_star(path: &Path) -> Vec<PathBuf> {
    let mut prefix = PathBuf::new();
    let mut components = path.components();
    while let Some(component) = components.next() {
        if component.as_os_str() != "*" {
            prefix.push(component);
            continue;
        }
        let rest = components.as_path();
        let Ok(entries) = std::fs::read_dir(&prefix) else {
            return Vec::new();
        };
        let mut names: Vec<_> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.file_name())
            .collect();
        names.sort();
        return names
            .into_iter()
            .flat_map(|name| expand_star(&prefix.join(name).join(rest)))
            .collect();
    }
    vec![prefix]
}

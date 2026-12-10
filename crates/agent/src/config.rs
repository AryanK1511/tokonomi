use std::path::PathBuf;

use tokonomi_core::model::Tool;

pub use tokonomi_core::config::{SourcesSection as SourcesConfig, WatcherSection as WatcherConfig};

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

pub fn resolve_effective_sources(
    configured: &SourcesConfig,
    use_default_antigravity: bool,
) -> SourcesConfig {
    let home = home_dir();
    let claude_projects_dir = configured
        .claude_projects_dir
        .clone()
        .or_else(|| home.as_ref().map(|h| h.join(".claude").join("projects")));
    let codex_sessions_dir = configured
        .codex_sessions_dir
        .clone()
        .or_else(|| home.as_ref().map(|h| h.join(".codex").join("sessions")));

    let mut antigravity_dirs = configured.antigravity_dirs.clone();
    if use_default_antigravity && antigravity_dirs.is_empty() {
        if let Some(ref h) = home {
            antigravity_dirs.push(
                h.join(".gemini")
                    .join("antigravity-cli")
                    .join("conversations"),
            );
            let orca_sessions = h
                .join("Library")
                .join("Application Support")
                .join("orca")
                .join("agy-sessions");
            if let Ok(entries) = std::fs::read_dir(&orca_sessions) {
                let mut session_dirs: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path().join("conversations"))
                    .filter(|p| p.is_dir())
                    .collect();
                session_dirs.sort();
                antigravity_dirs.extend(session_dirs);
            }
        }
    }

    SourcesConfig {
        claude_projects_dir,
        codex_sessions_dir,
        antigravity_dirs,
    }
}

pub fn filter_sources_by_tools(sources: &SourcesConfig, tools: &[Tool]) -> SourcesConfig {
    SourcesConfig {
        claude_projects_dir: sources
            .claude_projects_dir
            .clone()
            .filter(|_| tools.contains(&Tool::ClaudeCode)),
        codex_sessions_dir: sources
            .codex_sessions_dir
            .clone()
            .filter(|_| tools.contains(&Tool::Codex)),
        antigravity_dirs: if tools.contains(&Tool::Antigravity) {
            sources.antigravity_dirs.clone()
        } else {
            Vec::new()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_sources_fill_home_defaults_and_antigravity_only_on_request() {
        let configured = SourcesConfig {
            claude_projects_dir: Some(PathBuf::from("/c")),
            codex_sessions_dir: None,
            antigravity_dirs: Vec::new(),
        };
        let home = home_dir();
        assert_eq!(
            home,
            std::env::var_os("HOME").map(PathBuf::from).or(home.clone())
        );
        let without = resolve_effective_sources(&configured, false);
        assert_eq!(without.claude_projects_dir, Some(PathBuf::from("/c")));
        assert!(without.antigravity_dirs.is_empty());
        if let Some(h) = home {
            assert!(!h.as_os_str().is_empty());
            assert_eq!(
                without.codex_sessions_dir,
                Some(h.join(".codex").join("sessions"))
            );
            let with = resolve_effective_sources(&configured, true);
            assert_eq!(
                with.antigravity_dirs.first(),
                Some(
                    &h.join(".gemini")
                        .join("antigravity-cli")
                        .join("conversations")
                )
            );
        }
        let explicit = SourcesConfig {
            antigravity_dirs: vec![PathBuf::from("/ag")],
            ..configured
        };
        assert_eq!(
            resolve_effective_sources(&explicit, true).antigravity_dirs,
            vec![PathBuf::from("/ag")]
        );
    }

    #[test]
    fn tool_filter_drops_sources_of_excluded_tools() {
        let sources = SourcesConfig {
            claude_projects_dir: Some(PathBuf::from("/c")),
            codex_sessions_dir: Some(PathBuf::from("/x")),
            antigravity_dirs: vec![PathBuf::from("/ag")],
        };
        let all = [Tool::ClaudeCode, Tool::Codex, Tool::Antigravity];
        assert_eq!(filter_sources_by_tools(&sources, &all), sources);
        let codex_only = filter_sources_by_tools(&sources, &[Tool::Codex]);
        assert_eq!(codex_only.claude_projects_dir, None);
        assert_eq!(codex_only.codex_sessions_dir, Some(PathBuf::from("/x")));
        assert!(codex_only.antigravity_dirs.is_empty());
    }
}

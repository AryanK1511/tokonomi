use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::model::Tool;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SourcesSection {
    pub claude_code: ClaudeCodeSource,
    pub codex: CodexSource,
    pub antigravity: AntigravitySource,
}

impl SourcesSection {
    pub fn enabled_tools(&self) -> Vec<Tool> {
        [
            (Tool::ClaudeCode, self.claude_code.enabled),
            (Tool::Codex, self.codex.enabled),
            (Tool::Antigravity, self.antigravity.enabled),
        ]
        .into_iter()
        .filter_map(|(tool, enabled)| enabled.then_some(tool))
        .collect()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ClaudeCodeSource {
    pub enabled: bool,
    pub projects_dirs: Option<Vec<PathBuf>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CodexSource {
    pub enabled: bool,
    pub sessions_dirs: Option<Vec<PathBuf>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AntigravitySource {
    pub enabled: bool,
    pub conversations_dirs: Option<Vec<PathBuf>>,
}

impl Default for ClaudeCodeSource {
    fn default() -> Self {
        Self {
            enabled: true,
            projects_dirs: None,
        }
    }
}

impl Default for CodexSource {
    fn default() -> Self {
        Self {
            enabled: true,
            sessions_dirs: None,
        }
    }
}

impl Default for AntigravitySource {
    fn default() -> Self {
        Self {
            enabled: true,
            conversations_dirs: None,
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WatcherSection {
    pub debounce_ms: u64,
    pub rescan_interval_secs: u64,
    pub wake_jump_threshold_secs: u64,
}

impl Default for WatcherSection {
    fn default() -> Self {
        Self {
            debounce_ms: 300,
            rescan_interval_secs: 300,
            wake_jump_threshold_secs: 30,
        }
    }
}

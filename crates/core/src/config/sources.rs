use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::model::Tool;

use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourcesSection {
    #[serde(flatten)]
    pub entries: BTreeMap<Tool, SourceSettings>,
    #[serde(skip)]
    pub config_dir: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourceSettings {
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    #[serde(flatten)]
    pub directories: BTreeMap<String, Option<Vec<PathBuf>>>,
}

fn enabled_by_default() -> bool {
    true
}

impl SourcesSection {
    pub fn enabled(&self, tool: Tool) -> bool {
        self.entries.get(&tool).is_none_or(|s| s.enabled)
    }

    pub fn folders(&self, tool: Tool) -> Option<&[PathBuf]> {
        self.entries
            .get(&tool)?
            .directories
            .values()
            .next()?
            .as_deref()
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

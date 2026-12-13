use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Deserialize;

use super::error::ConfigError;
use super::hub::{HubConfig, HubSection, RawServer};
use super::policy::{CollectionPolicy, MachineEntry};
use super::sources::{SourcesSection, WatcherSection};
use super::subscriptions::Subscription;
use super::sync::{CapturePolicy, SyncPolicy};
use super::validation::{check_patterns, parse_server_url};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TokonomiConfig {
    pub db_path: Option<PathBuf>,
    pub sources: SourcesSection,
    pub watcher: WatcherSection,
    pub subscriptions: Vec<Subscription>,
    pub capture: CapturePolicy,
    pub sync: SyncPolicy,
    pub hub: HubSection,
}

impl TokonomiConfig {
    pub fn hub_config(&self) -> HubConfig {
        HubConfig {
            server_url: self.hub.server_url.clone(),
            subscriptions: self.subscriptions.clone(),
            logging: self.hub.logging.clone(),
            machines: self.hub.machines.clone(),
        }
    }
}

const DEFAULT_TOKONOMI_CONFIG_JSON: &str = r#"{
  "db_path": null,
  "sources": {},
  "watcher": {
    "debounce_ms": 300,
    "rescan_interval_secs": 300,
    "wake_jump_threshold_secs": 30
  },
  "subscriptions": [],
  "capture": {
    "traces": true,
    "exclude_projects": [],
    "exclude_trace_projects": [],
    "redaction": { "enabled": true, "extra_patterns": [] },
    "trace_retention_days": null
  },
  "sync": {
    "usage": true,
    "traces": true
  },
  "hub": {
    "server": { "url": "http://127.0.0.1:7742" },
    "logging": {
      "traces": true,
      "tools": ["claude_code", "codex", "antigravity"],
      "exclude_projects": [],
      "exclude_trace_projects": [],
      "redaction": { "enabled": true, "extra_patterns": [] }
    },
    "machines": {}
  }
}
"#;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHubSection {
    #[serde(default)]
    server: RawServer,
    #[serde(default)]
    logging: CollectionPolicy,
    #[serde(default)]
    machines: BTreeMap<String, MachineEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTokonomiConfig {
    #[serde(default)]
    db_path: Option<PathBuf>,
    #[serde(default)]
    sources: SourcesSection,
    #[serde(default)]
    watcher: WatcherSection,
    #[serde(default)]
    subscriptions: Vec<Subscription>,
    #[serde(default)]
    capture: CapturePolicy,
    #[serde(default)]
    sync: SyncPolicy,
    #[serde(default)]
    hub: RawHubSection,
}

pub fn default_tokonomi_config_json() -> String {
    DEFAULT_TOKONOMI_CONFIG_JSON.to_owned()
}

pub fn parse_tokonomi_config(input: &str) -> Result<TokonomiConfig, ConfigError> {
    let mut raw: RawTokonomiConfig = serde_json::from_str(input)?;
    raw.capture.tools = raw.sources.enabled_tools();
    parse_server_url(&raw.hub.server.url)
        .map_err(|e| ConfigError::invalid(format!("hub.server.url: {e}")))?;
    if raw.capture.trace_retention_days == Some(0) {
        return Err(ConfigError::invalid(
            "capture.trace_retention_days must be a positive number of days or null",
        ));
    }
    check_patterns(&raw.capture.redaction.extra_patterns)?;
    check_patterns(&raw.hub.logging.redaction.extra_patterns)?;
    for entry in raw.hub.machines.values() {
        if let Some(patterns) = &entry.logging.redaction.extra_patterns {
            check_patterns(patterns)?;
        }
    }
    Ok(TokonomiConfig {
        db_path: raw.db_path,
        sources: raw.sources,
        watcher: raw.watcher,
        subscriptions: raw.subscriptions,
        capture: raw.capture,
        sync: raw.sync,
        hub: HubSection {
            server_url: raw.hub.server.url,
            logging: raw.hub.logging,
            machines: raw.hub.machines,
        },
    })
}

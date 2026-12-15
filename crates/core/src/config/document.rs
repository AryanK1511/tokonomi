use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::billing::Billing;
use crate::model::Tool;
use crate::pricing::{ConfiguredPrices, PriceCatalog, RateCard};
use serde::Deserialize;

use super::error::ConfigError;
use super::hub::{HubConfig, HubSection, RawServer};
use super::policy::{CollectionPolicy, MachineEntry};
use super::sources::{SourcesSection, WatcherSection};
use super::subscriptions::{Subscription, UsageMapping, validate_subscriptions};
use super::sync::{CapturePolicy, SyncPolicy};
use super::validation::{check_patterns, parse_server_url};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TokonomiConfig {
    pub db_path: Option<PathBuf>,
    pub sources: SourcesSection,
    pub watcher: WatcherSection,
    pub subscriptions: Vec<Subscription>,
    pub usage_mappings: Vec<UsageMapping>,
    pub reporting_time_zone: Option<String>,
    pub billing: Billing,
    pub model_aliases: BTreeMap<String, String>,
    pub pricing_overrides: BTreeMap<String, RateCard>,
    pub capture: CapturePolicy,
    pub sync: SyncPolicy,
    pub hub: HubSection,
}

impl TokonomiConfig {
    pub fn configured_prices(&self, mut catalog: PriceCatalog) -> ConfiguredPrices {
        catalog.models.extend(self.pricing_overrides.clone());
        ConfiguredPrices {
            catalog,
            aliases: self.model_aliases.clone(),
        }
    }

    pub fn hub_config(&self) -> HubConfig {
        HubConfig {
            server_url: self.hub.server_url.clone(),
            subscriptions: self.subscriptions.clone(),
            logging: self.hub.logging.clone(),
            machines: self.hub.machines.clone(),
        }
    }
}

pub fn default_config_document() -> serde_json::Value {
    serde_json::json!({
      "db_path": null,
      "sources": {},
      "watcher": {
        "debounce_ms": 300,
        "rescan_interval_secs": 300,
        "wake_jump_threshold_secs": 30
      },
      "subscriptions": [],
      "usage_mappings": [],
      "reporting_time_zone": null,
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
        "local_collection": true,
        "server": { "url": "http://127.0.0.1:7742" },
        "logging": {
          "traces": true,
          "exclude_projects": [],
          "exclude_trace_projects": [],
          "redaction": { "enabled": true, "extra_patterns": [] }
        },
        "machines": {}
      }
    })
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHubSection {
    #[serde(default)]
    server: RawServer,
    #[serde(default, deserialize_with = "parse_local_collection")]
    local_collection: Option<bool>,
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
    usage_mappings: Vec<UsageMapping>,
    #[serde(default)]
    reporting_time_zone: Option<String>,
    #[serde(default)]
    model_aliases: BTreeMap<String, String>,
    #[serde(default)]
    pricing_overrides: BTreeMap<String, RateCard>,
    #[serde(default)]
    capture: CapturePolicy,
    #[serde(default)]
    sync: SyncPolicy,
    #[serde(default)]
    hub: RawHubSection,
}

fn parse_local_collection<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<bool>, D::Error> {
    bool::deserialize(de)
        .map(Some)
        .map_err(|_| serde::de::Error::custom("hub.local_collection must be a boolean"))
}

pub fn default_tokonomi_config_json() -> String {
    format!("{:#}\n", default_config_document())
}

pub fn parse_document(input: &str, builtin: &[Tool]) -> Result<TokonomiConfig, ConfigError> {
    let mut raw: RawTokonomiConfig = serde_json::from_str(input)?;
    let document: serde_json::Value = serde_json::from_str(input)?;
    if document.pointer("/hub/logging/tools").is_none() {
        raw.hub.logging.tools = builtin.to_vec();
    }
    validate_subscriptions(&raw.subscriptions, &raw.usage_mappings)?;
    if let Some(zone) = &raw.reporting_time_zone {
        jiff::tz::TimeZone::get(zone)
            .map_err(|_| ConfigError::invalid(format!("invalid reporting_time_zone: {zone}")))?;
    }
    for (alias, model) in &raw.model_aliases {
        if alias.trim().is_empty()
            || model.trim().is_empty()
            || raw.model_aliases.contains_key(model)
        {
            return Err(ConfigError::invalid(format!(
                "invalid model_aliases entry {alias}"
            )));
        }
    }
    if raw.pricing_overrides.keys().any(|id| id.trim().is_empty()) {
        return Err(ConfigError::invalid("blank pricing_overrides model"));
    }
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
        usage_mappings: raw.usage_mappings,
        reporting_time_zone: raw.reporting_time_zone,
        billing: Billing::default(),
        model_aliases: raw.model_aliases,
        pricing_overrides: raw.pricing_overrides,
        capture: raw.capture,
        sync: raw.sync,
        hub: HubSection {
            server_url: raw.hub.server.url,
            local_collection: raw.hub.local_collection.unwrap_or(true),
            logging: raw.hub.logging,
            machines: raw.hub.machines,
        },
    })
}

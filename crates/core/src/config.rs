mod catalog;
mod document;
mod error;
mod hub;
mod policy;
mod sources;
mod subscriptions;
mod sync;
mod validation;

pub use catalog::{PlanEntry, bundled_plan_catalog};
pub use document::{TokonomiConfig, default_tokonomi_config_json, parse_tokonomi_config};
pub use error::ConfigError;
pub use hub::{HubConfig, HubSection};
pub use policy::{
    CollectionPolicy, LoggingOverride, MachineEntry, RedactionOverride, RedactionPolicy,
};
pub use sources::{
    AntigravitySource, ClaudeCodeSource, CodexSource, SourcesSection, WatcherSection,
};
pub use subscriptions::{
    PlanPrices, Subscription, parse_usd_nanodollars, provider_for_tool, resolve_plan_prices,
};
pub use sync::{CapturePolicy, EffectiveSyncFilter, SyncPolicy, resolve_effective_sync_filter};

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::config::validation::parse_server_url;

    #[test]
    fn bracketed_loopback_without_port_binds_port_80() {
        let config = HubConfig {
            server_url: "http://[::1]".to_owned(),
            subscriptions: vec![],
            logging: CollectionPolicy::default(),
            machines: BTreeMap::new(),
        };
        assert!(parse_server_url("http://[::1]").is_ok());
        assert!(parse_server_url("http://[::1]x").is_err());
        assert_eq!(config.bind_addr(), "[::1]:80");
    }

    #[test]
    fn bare_asterisk_without_slash_is_not_treated_as_wildcard() {
        let policy = CollectionPolicy {
            exclude_projects: vec!["github.com/org*".to_owned()],
            ..CollectionPolicy::default()
        };
        assert!(policy.allows_project(Some("github.com/org/repo")));
        assert!(policy.allows_project(Some("github.com/org2")));
        assert!(!policy.allows_project(Some("github.com/org*")));
    }
}

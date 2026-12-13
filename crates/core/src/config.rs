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
mod tests;

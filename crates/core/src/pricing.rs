mod catalog;
mod cost;
mod lookup;
mod parse;
mod rates;
mod report;
mod roi;

pub use catalog::{
    CatalogParseError, PriceCatalog, bundled_price_catalog, default_price_table,
    merge_source_catalogs, select_active_catalog,
};
pub use cost::{LONG_CONTEXT_THRESHOLD_TOKENS, format_usd_from_nanodollars, price_tokens};
pub use lookup::{lookup_rate_card, lookup_rates};
pub use parse::{parse_litellm_catalog, parse_models_dev_catalog};
pub use rates::{ModelRates, RateCard, TierMode};
pub use report::{ModelUsageSummary, PricingConfig, PricingReport, price_events, price_summaries};
pub use roi::compute_roi_bps;

use std::path::Path;

use jiff::Timestamp;
use tokonomi_core::pricing::bundled_price_catalog;

use crate::cli::CliError;
use crate::pricing_cache::{
    CatalogEndpoints, CatalogFetcher, PricingCacheError, load_active_catalog,
    refresh_cached_catalog,
};

pub(crate) fn run_pricing(
    args: &[String],
    cache_dir: &Path,
    fetcher: &dyn CatalogFetcher,
    now: Timestamp,
) -> Result<String, CliError> {
    match args.first().map(String::as_str) {
        Some("update") => {
            if args.len() > 1 {
                return Err(CliError::Args(format!(
                    "unknown argument for `tokonomi pricing update`: {}",
                    args[1]
                )));
            }
            let endpoints = CatalogEndpoints::default();
            let summary = refresh_cached_catalog(cache_dir, &endpoints, fetcher, now, true)?;
            if !summary.any_succeeded {
                return Err(CliError::PricingCache(PricingCacheError::UpdateFailed(
                    "failed to refresh pricing catalogs; connect to the internet and re-run `tokonomi pricing update`"
                        .to_owned(),
                )));
            }
            let bundled = bundled_price_catalog();
            let active = load_active_catalog(cache_dir, &bundled);
            Ok(format!(
                "Pricing catalog up to date ({} models; litellm_updated={}, models_dev_updated={})\n",
                active.models.len(),
                summary.litellm_updated,
                summary.models_dev_updated
            ))
        }
        Some(other) => Err(CliError::Args(format!(
            "unknown subcommand for `tokonomi pricing`: {other} (expected `update`)"
        ))),
        None => Err(CliError::Args(
            "missing subcommand for `tokonomi pricing` (expected `update`)".to_owned(),
        )),
    }
}

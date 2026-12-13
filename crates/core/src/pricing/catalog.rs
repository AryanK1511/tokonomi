use std::collections::BTreeMap;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::rates::{ModelRates, RateCard};

const BUNDLED_CATALOG_JSON: &str = include_str!("../bundled_pricing.json");

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PriceCatalog {
    pub generated_at: Timestamp,
    #[serde(default)]
    pub models: BTreeMap<String, RateCard>,
}

#[derive(Debug, Error)]
pub enum CatalogParseError {
    #[error("invalid catalog JSON: {0}")]
    InvalidJson(String),
    #[error("invalid catalog structure: {0}")]
    InvalidStructure(String),
    #[error("catalog yielded zero valid rate cards")]
    EmptyCatalog,
}

pub fn bundled_price_catalog() -> PriceCatalog {
    serde_json::from_str(BUNDLED_CATALOG_JSON).unwrap_or_default()
}

pub fn default_price_table() -> BTreeMap<String, ModelRates> {
    bundled_price_catalog()
        .models
        .into_iter()
        .map(|(k, v)| (k, v.base))
        .collect()
}

pub fn merge_source_catalogs(
    litellm: Option<&PriceCatalog>,
    models_dev: Option<&PriceCatalog>,
) -> PriceCatalog {
    let mut models = BTreeMap::new();
    let mut generated_at = Timestamp::UNIX_EPOCH;

    if let Some(mdev) = models_dev {
        generated_at = generated_at.max(mdev.generated_at);
        for (k, v) in &mdev.models {
            models.insert(k.clone(), *v);
        }
    }
    if let Some(l) = litellm {
        generated_at = generated_at.max(l.generated_at);
        for (k, v) in &l.models {
            models.insert(k.clone(), *v);
        }
    }

    PriceCatalog {
        generated_at,
        models,
    }
}

pub fn select_active_catalog(
    bundled: &PriceCatalog,
    cached: Option<&PriceCatalog>,
) -> PriceCatalog {
    let Some(cached) = cached else {
        return bundled.clone();
    };
    let (older, newer) = if cached.generated_at >= bundled.generated_at {
        (bundled, cached)
    } else {
        (cached, bundled)
    };
    let mut models = older.models.clone();
    for (k, v) in &newer.models {
        models.insert(k.clone(), *v);
    }
    PriceCatalog {
        generated_at: newer.generated_at,
        models,
    }
}

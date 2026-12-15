use std::collections::BTreeMap;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::rates::RateCard;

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
            let mut resolved = *v;
            // Bare names alone do not prove that two vendors are interchangeable.
            let key = if k.starts_with('@') {
                Some(k.clone())
            } else {
                super::lookup::publisher(k).map(|p| format!("@{p}/{k}"))
            };
            if let Some(other) = key.and_then(|key| models_dev?.models.get(&key)) {
                resolved.base.supplement(other.base);
                if let (Some(high), Some(extra)) = (&mut resolved.above_200k, other.above_200k) {
                    high.supplement(extra);
                }
            }
            if models.contains_key(&format!("models.dev:{k}")) {
                models.insert(format!("litellm:{k}"), *v);
            }
            models.insert(k.clone(), resolved);
        }
    }

    PriceCatalog {
        generated_at,
        models,
    }
}

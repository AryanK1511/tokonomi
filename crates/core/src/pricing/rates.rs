use serde::{Deserialize, Serialize};

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelRates {
    pub input_micro_per_mtok: u64,
    pub output_micro_per_mtok: u64,
    pub thinking_micro_per_mtok: u64,
    pub cache_read_micro_per_mtok: u64,
    pub cache_write_5m_micro_per_mtok: u64,
    pub cache_write_1h_micro_per_mtok: u64,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TierMode {
    #[default]
    WholeRequest,
    Marginal,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct RateCard {
    pub base: ModelRates,
    #[serde(default)]
    pub above_200k: Option<ModelRates>,
    #[serde(default)]
    pub tier_mode: TierMode,
}

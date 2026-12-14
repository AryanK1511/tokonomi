use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(deny_unknown_fields)]
pub struct ModelRates {
    #[ts(type = "number | bigint")]
    pub input_micro_per_mtok: u64,
    #[ts(type = "number | bigint")]
    pub output_micro_per_mtok: u64,
    #[ts(type = "number | bigint")]
    pub thinking_micro_per_mtok: u64,
    #[ts(type = "number | bigint")]
    pub cache_read_micro_per_mtok: u64,
    #[ts(type = "number | bigint")]
    pub cache_write_5m_micro_per_mtok: u64,
    #[ts(type = "number | bigint")]
    pub cache_write_1h_micro_per_mtok: u64,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum TierMode {
    #[default]
    WholeRequest,
    Marginal,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(deny_unknown_fields)]
pub struct RateCard {
    pub base: ModelRates,
    #[serde(default)]
    pub above_200k: Option<ModelRates>,
    #[serde(default)]
    pub tier_mode: TierMode,
}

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

// An absent component must survive serialization in the integer-only catalog.
pub const MISSING: u64 = u64::MAX;
impl ModelRates {
    pub(super) fn values(self) -> [u64; 6] {
        [
            self.input_micro_per_mtok,
            self.output_micro_per_mtok,
            self.thinking_micro_per_mtok,
            self.cache_read_micro_per_mtok,
            self.cache_write_5m_micro_per_mtok,
            self.cache_write_1h_micro_per_mtok,
        ]
    }
    pub(super) fn supplement(&mut self, other: Self) {
        if self.cache_read_micro_per_mtok == MISSING {
            self.cache_read_micro_per_mtok = other.cache_read_micro_per_mtok;
        }
        if self.cache_write_5m_micro_per_mtok == MISSING {
            self.cache_write_5m_micro_per_mtok = other.cache_write_5m_micro_per_mtok;
        }
        if self.cache_write_1h_micro_per_mtok == MISSING {
            self.cache_write_1h_micro_per_mtok = other.cache_write_1h_micro_per_mtok;
        }
    }
}

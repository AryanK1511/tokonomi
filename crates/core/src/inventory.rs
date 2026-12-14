//! Portable, data-only Machine inventory. Behavior in spec/agent.md and spec/hub.md.

use crate::model::Tool;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Capability {
    Usage,
    Traces,
    Account,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum IntegrationStatus {
    Connected,
    Detected,
    Disabled,
    Missing,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum IntegrationError {
    SourceUnavailable,
    AccountUnavailable,
    InvalidDefinition,
    UnsupportedFormat,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryItem {
    pub id: Tool,
    pub name: String,
    pub color: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub capabilities: Vec<Capability>,
    pub status: IntegrationStatus,
    pub last_success_us: Option<i64>,
    pub error: Option<IntegrationError>,
}

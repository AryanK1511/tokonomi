//! Sanitized, local-only account observations. Behavior in spec/agent.md.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Eq, PartialEq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ConnectionStatus {
    Authorized,
    Connected,
    Error,
    Disconnected,
}

#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq, TS)]
#[ts(export)]
pub struct Measurement {
    pub label: String,
    pub value: String,
    pub unit: String,
    pub reset_at: Option<String>,
    pub reset_interval: Option<String>,
    pub month: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq, TS)]
#[ts(export)]
pub struct AccountConnection {
    pub status: ConnectionStatus,
    pub last_attempt_us: Option<i64>,
    pub last_success_us: Option<i64>,
    pub measurements: Vec<Measurement>,
}

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use tokonomi_core::inventory::{Capability, IntegrationError, IntegrationStatus};
use tokonomi_core::model::{TokenCounts, Tool};
use tokonomi_core::pricing::PricingDetails;
use tokonomi_core::progress::{SourceCounts, StageStatus};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ToolUsageSummary {
    pub tool: Tool,
    pub cost_nanodollars: u64,
    pub tokens: TokenCounts,
    pub event_count: u64,
    pub unpriced_events: u64,
    pub session_count: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BurnPoint {
    pub bucket: String,
    pub start_us: i64,
    pub end_us: i64,
    pub event_count: usize,
    pub unpriced_events: u64,
    pub by_tool_nanodollars: BTreeMap<Tool, u64>,
    pub by_tool_tokens: BTreeMap<Tool, u64>,
    pub total_nanodollars: u64,
    pub total_tokens: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OverviewResponse {
    pub range: String,
    pub interval: String,
    pub since_us: Option<i64>,
    pub until_us: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<PricingDetails>,
    pub total_tokens: TokenCounts,
    pub cost_nanodollars: u64,
    pub actual_spend_nanodollars: Option<String>,
    pub time_zone: String,
    pub session_count: u64,
    pub by_tool: Vec<ToolUsageSummary>,
    pub burn_series: Vec<BurnPoint>,
    pub unpriced_models: Vec<String>,
    pub unpriced_events: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BillingReport {
    pub range: String,
    pub since_us: Option<i64>,
    pub until_us: i64,
    pub time_zone: String,
    pub total_tokens: TokenCounts,
    pub api_equivalent_nanodollars: u64,
    pub reported_charges_nanodollars: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<PricingDetails>,
    pub unpriced_models: Vec<String>,
    pub unpriced_events: u64,
    pub by_tool: Vec<ToolUsageSummary>,
}

impl From<OverviewResponse> for BillingReport {
    fn from(overview: OverviewResponse) -> Self {
        Self {
            range: overview.range,
            since_us: overview.since_us,
            until_us: overview.until_us,
            time_zone: overview.time_zone,
            total_tokens: overview.total_tokens,
            api_equivalent_nanodollars: overview.cost_nanodollars,
            reported_charges_nanodollars: overview.actual_spend_nanodollars,
            pricing: overview.pricing,
            unpriced_models: overview.unpriced_models,
            unpriced_events: overview.unpriced_events,
            by_tool: overview.by_tool,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AttributionRow {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_us: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_us: Option<i64>,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<Tool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_subagent: Option<bool>,
    pub tokens: TokenCounts,
    pub total_tokens: u64,
    pub cost_nanodollars: u64,
    pub share_bps: u64,
    pub event_count: u64,
    pub unpriced_events: u64,
    pub session_count: u64,
    pub by_tool_nanodollars: BTreeMap<Tool, u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AttributionResponse {
    pub group_by: String,
    pub range: String,
    pub total_cost_nanodollars: u64,
    pub total_tokens: u64,
    pub rows: Vec<AttributionRow>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TranscriptMatch {
    pub session_id: String,
    pub turn_index: usize,
    pub role: String,
    pub snippet: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SessionContribution {
    pub event_count: u64,
    pub unpriced_events: u64,
    pub session_id: String,
    pub parent_session_id: Option<String>,
    pub total_tokens: u64,
    pub cost_nanodollars: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub machine_id: String,
    pub machine_hostname: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub parent_session_id: Option<String>,
    pub tool: Tool,
    pub model: String,
    pub project: Option<String>,
    pub started_at: String,
    pub last_event_at: String,
    pub duration_ms: u64,
    pub tokens: TokenCounts,
    pub total_tokens: u64,
    pub cost_nanodollars: u64,
    pub event_count: u64,
    pub unpriced_events: u64,
    pub subagent_count: u64,
    pub has_traces: bool,
    pub matches: Vec<TranscriptMatch>,
    pub contributions: Vec<SessionContribution>,
    pub share_bps: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SessionsResponse {
    pub sessions: Vec<SessionSummary>,
    pub total: usize,
    pub matches_truncated: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SessionStep {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credited_machine_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credited_session_id: Option<String>,
    pub provider: Option<String>,
    pub actual_spend_nanodollars: Option<String>,
    pub priced: bool,
    pub estimated_using: Option<String>,
    pub event_id: String,
    pub timestamp: String,
    pub offset_ms: u64,
    pub duration_ms: u64,
    pub model: String,
    pub tool: Tool,
    pub session_id: String,
    pub is_subagent: bool,
    pub subagent_id: Option<String>,
    pub label: String,
    pub tokens: TokenCounts,
    pub cost_nanodollars: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SessionTreeNode {
    pub session_id: String,
    pub subagent_id: Option<String>,
    pub label: String,
    pub tool: Tool,
    pub model: String,
    pub is_subagent: bool,
    pub started_at: String,
    pub duration_ms: u64,
    pub tokens: TokenCounts,
    pub cost_nanodollars: u64,
    pub event_count: u64,
    pub unpriced_events: u64,
    pub children: Vec<SessionTreeNode>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SessionDetailResponse {
    pub session: SessionSummary,
    pub tree: SessionTreeNode,
    pub steps: Vec<SessionStep>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MachineSummary {
    pub machine_id: String,
    pub hostname: String,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub agent_version: Option<String>,
    pub status: String,
    pub is_local: bool,
    pub last_seen_at: Option<String>,
    pub created_at: String,
    pub revoked_at: Option<String>,
    pub event_count: u64,
    pub unpriced_events: u64,
    pub total_tokens: u64,
    pub cost_nanodollars: u64,
    pub active_tools: Vec<Tool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unresolved_repairs: Option<Vec<Tool>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MachinesResponse {
    pub machines: Vec<MachineSummary>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ToolStages {
    pub usage: SourceCounts,
    pub capture: SourceCounts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_sync: Option<StageStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_sync: Option<StageStatus>,
    pub indexing: StageStatus,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MachineProgress {
    pub machine_id: String,
    pub status: String,
    pub updated_at_us: Option<i64>,
    pub usage: SourceCounts,
    pub capture: SourceCounts,
    pub tools: BTreeMap<Tool, ToolStages>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PlanCycle {
    pub tool: Tool,
    pub profile: i64,
    pub minutes: i64,
    pub observed: i64,
    pub resets: i64,
    pub used_bps: i64,
    pub peak_bps: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PlanReport {
    pub cycles: Vec<PlanCycle>,
    pub claude_setup: String,
    pub claude_seen: Option<i64>,
    pub claude_supplied: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProgressResponse {
    pub machines: Vec<MachineProgress>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MachineIntegration {
    pub machine_id: String,
    pub name: Option<String>,
    pub color: Option<String>,
    pub icon: Option<String>,
    pub status: IntegrationStatus,
    pub allowed: bool,
    pub last_success_us: Option<i64>,
    pub error: Option<IntegrationError>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Integration {
    pub id: Tool,
    pub name: String,
    pub color: String,
    pub icon: Option<String>,
    pub capabilities: Vec<Capability>,
    pub machines: Vec<MachineIntegration>,
    pub built_in: bool,
    pub editable: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct IntegrationsResponse {
    pub integrations: Vec<Integration>,
    pub rejected: Vec<String>,
    pub local_machine_id: String,
    pub revision: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TraceTurn {
    pub turn_index: usize,
    pub timestamp: Option<String>,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    pub content: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TraceSessionResponse {
    pub machine_id: String,
    pub machine_hostname: String,
    pub session_id: String,
    pub tool: Tool,
    pub project: Option<String>,
    pub started_at: Option<String>,
    pub turn_count: usize,
    pub skipped_chunks: u64,
    pub turns: Vec<TraceTurn>,
}

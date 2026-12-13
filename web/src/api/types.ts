export type ToolId = "claude_code" | "codex" | "antigravity";

export interface TokenCounts {
  input_tokens: number;
  output_tokens: number;
  thinking_tokens: number;
  cache_read_tokens: number;
  cache_write_5m_tokens: number;
  cache_write_1h_tokens: number;
}

export interface ToolRoiSummary {
  tool: ToolId;
  plan_id: string | null;
  plan_label: string | null;
  plan_price_nanodollars: number | null;
  api_cost_nanodollars: number;
  roi_bps: number | null;
  tokens: TokenCounts;
  event_count: number;
  session_count: number;
}

export interface BurnPoint {
  bucket: string;
  claude_code_nanodollars: number;
  codex_nanodollars: number;
  antigravity_nanodollars: number;
  total_nanodollars: number;
  total_tokens: number;
}

export interface MachineSummary {
  machine_id: string;
  hostname: string;
  os: string | null;
  arch: string | null;
  agent_version: string | null;
  status: "online" | "offline" | "revoked";
  last_seen_at: string | null;
  created_at: string;
  revoked_at: string | null;
  event_count_24h: number;
  cost_nanodollars_30d: number;
  active_tools: ToolId[];
}

export interface OverviewResponse {
  range: string;
  generated_at: string;
  total_tokens: TokenCounts;
  total_api_cost_nanodollars: number;
  total_plan_price_nanodollars: number | null;
  overall_roi_bps: number | null;
  active_machine_count: number;
  total_machine_count: number;
  session_count: number;
  subagent_share_bps: number;
  cache_hit_ratio_bps: number;
  by_tool: ToolRoiSummary[];
  burn_series: BurnPoint[];
  machines: MachineSummary[];
  auto_review_estimates?: Record<string, number>;
  unpriced_models: string[];
  unpriced_events: number;
}

export type AttributionGroupBy =
  | "machine"
  | "project"
  | "tool"
  | "model"
  | "subagent"
  | "day";

export interface AttributionRow {
  key: string;
  label: string;
  tool?: ToolId;
  machine_id?: string;
  is_subagent?: boolean;
  tokens: TokenCounts;
  total_tokens: number;
  cost_nanodollars: number;
  share_bps: number;
  event_count: number;
  session_count: number;
  by_tool_nanodollars: Record<ToolId, number>;
}

export interface AttributionResponse {
  group_by: AttributionGroupBy;
  range: string;
  total_cost_nanodollars: number;
  total_tokens: number;
  rows: AttributionRow[];
}

export interface SessionSummary {
  machine_id: string;
  machine_hostname: string;
  session_id: string;
  parent_session_id: string | null;
  tool: ToolId;
  model: string;
  project: string | null;
  started_at: string;
  last_event_at: string;
  duration_ms: number;
  tokens: TokenCounts;
  total_tokens: number;
  cost_nanodollars: number;
  event_count: number;
  subagent_count: number;
  has_traces: boolean;
}

export interface SessionsResponse {
  sessions: SessionSummary[];
  total: number;
}

export interface SessionStep {
  event_id: string;
  timestamp: string;
  offset_ms: number;
  duration_ms: number;
  model: string;
  tool: ToolId;
  session_id: string;
  is_subagent: boolean;
  subagent_id: string | null;
  label: string;
  tokens: TokenCounts;
  cost_nanodollars: number;
}

export interface SessionTreeNode {
  session_id: string;
  subagent_id: string | null;
  label: string;
  tool: ToolId;
  model: string;
  is_subagent: boolean;
  started_at: string;
  duration_ms: number;
  tokens: TokenCounts;
  cost_nanodollars: number;
  event_count: number;
  children: SessionTreeNode[];
}

export interface SessionDetailResponse {
  session: SessionSummary;
  tree: SessionTreeNode;
  steps: SessionStep[];
}

export interface TraceSearchHit {
  hit_id: string;
  machine_id: string;
  machine_hostname: string;
  session_id: string;
  tool: ToolId;
  project: string | null;
  model: string;
  source_hash?: string;
  seq?: number;
  timestamp: string | null;
  turn_index: number;
  role: "user" | "assistant" | "tool_call" | "tool_result" | "thinking";
  snippet: string;
  token_count: number;
}

export interface TraceSearchResponse {
  query: string;
  total_hits: number;
  elapsed_ms: number;
  hits: TraceSearchHit[];
}

export interface TraceTurn {
  turn_index: number;
  timestamp: string | null;
  role: "user" | "assistant" | "tool_call" | "tool_result" | "thinking";
  model?: string;
  tool_name?: string;
  language?: string;
  content: string;
  tokens?: Partial<TokenCounts>;
  subagent_id?: string | null;
}

export interface TraceSessionResponse {
  machine_id: string;
  machine_hostname: string;
  session_id: string;
  tool: ToolId;
  project: string | null;
  started_at: string | null;
  turn_count: number;
  skipped_chunks?: number;
  turns: TraceTurn[];
}

export interface DeleteTracesRequest {
  machine_id?: string;
  project?: string;
  session_id?: string;
  tool?: ToolId;
  older_than_days?: number;
}

export interface DeleteTracesResponse {
  deleted_chunks: number;
  deleted_sessions: number;
  usage_events_preserved: boolean;
}

export interface CreateJoinTokenRequest {
  machine_id?: string;
}

export interface CreateJoinTokenResponse {
  join_token: string;
  expires_at_us: number;
  machine_id: string | null;
  join_command: string;
}

export interface HubSubscription {
  provider: string;
  plan: string;
  custom_monthly_usd?: number;
}

export interface HubRedactionOverride {
  enabled?: boolean;
  extra_patterns?: string[];
}

export interface HubLoggingOverride {
  traces?: boolean;
  tools?: ToolId[];
  exclude_projects?: string[];
  exclude_trace_projects?: string[];
  redaction?: HubRedactionOverride;
}

export interface HubMachineConfigEntry {
  hostname: string;
  logging?: HubLoggingOverride;
}

export interface HubSettings {
  server: {
    url: string;
  };
  logging: {
    traces: boolean;
    tools: ToolId[];
    exclude_projects: string[];
    exclude_trace_projects: string[];
    redaction: {
      enabled: boolean;
      extra_patterns: string[];
    };
  };
  machines: Record<string, HubMachineConfigEntry>;
}

export interface TokonomiConfig {
  subscriptions: HubSubscription[];
  hub: HubSettings;
  [agentOwnedKey: string]: unknown;
}

export interface HubConfigResponse {
  config: TokonomiConfig;
  revision: string | null;
  error: string | null;
  etag: string;
  raw_json: string;
}

export interface HubStreamEvent {
  type: "usage_updated" | "machine_heartbeat" | "config_changed" | "ping";
  timestamp: string;
  machine_id?: string;
  event_count?: number;
  revision?: string;
}

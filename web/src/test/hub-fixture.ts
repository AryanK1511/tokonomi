import { formatConfigJson } from "@/api/hub/config";
import type {
  AttributionGroupBy,
  AttributionResponse,
  AttributionRow,
} from "@/api/hub/attribution";
import type { BillingResponse, PayerTotals, AccountSummary } from "@/api/hub/billing";
import type {
  Integration,
  IntegrationSettings,
  IntegrationsResponse,
  UpdateIntegration,
} from "@/api/hub/integrations";
import bundledPlans from "../../../crates/core/src/bundled_plans.json";
import type { HubConfigResponse, TokonomiConfig } from "@/api/hub/config";
import type {
  CreateJoinTokenRequest,
  CreateJoinTokenResponse,
  MachineSummary,
} from "@/api/hub/machines";
import type { BurnPoint, OverviewResponse, ToolRoiSummary } from "@/api/hub/overview";
import type {
  SessionDetailResponse,
  SessionStep,
  SessionSummary,
  SessionTreeNode,
} from "@/api/hub/sessions";
import type {
  DeleteTracesRequest,
  DeleteTracesResponse,
  TraceSearchHit,
  TraceSearchResponse,
  TraceSessionResponse,
  TraceTurn,
} from "@/api/hub/traces";
import type { TokenCounts, ToolId } from "@/api/hub/types";
import { NANODOLLARS_PER_USD, sumTokens } from "@/lib/format";
import { plansForProvider, resolvePlanLabel, resolvePlanPriceNanodollars } from "@/lib/plans";

const USD = (dollars: number): number => Math.round(dollars * NANODOLLARS_PER_USD);

const INITIAL_CONFIG: TokonomiConfig = {
  billing: {
    accounts: [
      {
        id: "personal",
        name: "Personal plan",
        payer: "personal",
        kind: "subscription",
        provider: "openrouter",
        scope_id: null,
        prices: [{ month: "2026-01", months: 12, nanodollars: "120000000000" }],
        charges: [
          { id: "invoice", month: "2026-01", kind: "payment", nanodollars: "120000000000" },
        ],
      },
      {
        id: "work",
        name: "Office account",
        payer: "employer",
        kind: "metered",
        provider: null,
        scope_id: null,
        prices: [],
        charges: [],
      },
    ],
    assignments: [
      { account: "personal", tool: "codex", provider: null, machine_id: null, session_id: null },
    ],
    reports: [],
  },
  subscriptions: [
    { provider: "anthropic", plan: "ultra" },
    { provider: "openai", plan: "pro_200" },
    { provider: "google", plan: "ai_pro" },
  ],
  hub: {
    server: {
      url: "https://hub.tokonomi.ts.net",
    },
    logging: {
      traces: true,
      tools: ["claude_code", "codex", "antigravity"],
      exclude_projects: ["/Users/aryank/private/taxes"],
      exclude_trace_projects: ["/Users/aryank/work/secrets-ops"],
      redaction: {
        enabled: true,
        extra_patterns: ["sk-proj-[A-Za-z0-9_-]{20,}", "ghp_[A-Za-z0-9]{36}"],
      },
    },
    machines: {
      "mach-hetzner-03": {
        hostname: "dev-hetzner-eu1",
        logging: {
          traces: false,
          tools: ["claude_code", "codex"],
          exclude_trace_projects: ["/srv/prod-deploy"],
        },
      },
    },
  },
};

function makeInitialMachines(): MachineSummary[] {
  const now = Date.now();
  return [
    {
      machine_id: "mach-mbp-01",
      hostname: "mbp-m4-max.local",
      os: "macOS 15.4",
      arch: "arm64",
      agent_version: "0.4.2",
      status: "online",
      last_seen_at: new Date(now - 14_000).toISOString(),
      created_at: new Date(now - 26 * 86_400_000).toISOString(),
      revoked_at: null,
      is_local: false,
      event_count_24h: 418,
      event_count_30d: 390,
      unpriced_events_30d: 0,
      cost_nanodollars_30d: USD(482.64),
      active_tools: ["claude_code", "codex", "antigravity"],
    },
    {
      machine_id: "mach-linux-02",
      hostname: "workstation-nixos",
      os: "Linux 6.12",
      arch: "x86_64",
      agent_version: "0.4.2",
      status: "online",
      last_seen_at: new Date(now - 42_000).toISOString(),
      created_at: new Date(now - 19 * 86_400_000).toISOString(),
      revoked_at: null,
      is_local: false,
      event_count_24h: 264,
      event_count_30d: 390,
      unpriced_events_30d: 0,
      cost_nanodollars_30d: USD(309.18),
      active_tools: ["claude_code", "codex"],
    },
    {
      machine_id: "mach-hetzner-03",
      hostname: "dev-hetzner-eu1",
      os: "Ubuntu 24.04",
      arch: "x86_64",
      agent_version: "0.4.1",
      status: "offline",
      last_seen_at: new Date(now - 3 * 3_600_000).toISOString(),
      created_at: new Date(now - 41 * 86_400_000).toISOString(),
      revoked_at: null,
      is_local: false,
      event_count_24h: 52,
      event_count_30d: 390,
      unpriced_events_30d: 0,
      cost_nanodollars_30d: USD(96.42),
      active_tools: ["claude_code", "antigravity"],
    },
  ];
}

function makeBurnSeries() {
  const days = 14;
  const now = new Date();
  const profile: Array<[number, number, number]> = [
    [24.2, 16.1, 4.4],
    [31.8, 19.4, 6.2],
    [18.5, 11.2, 3.1],
    [42.1, 23.8, 8.9],
    [39.4, 27.5, 7.6],
    [22.0, 14.8, 5.1],
    [15.6, 9.4, 2.8],
    [48.2, 31.0, 11.4],
    [53.7, 29.3, 12.1],
    [44.9, 25.1, 9.8],
    [38.6, 22.7, 8.3],
    [61.2, 34.9, 14.6],
    [52.4, 30.2, 10.9],
    [46.8, 28.4, 11.2],
  ];

  return profile.map(([claude, codex, agy], idx) => {
    const d = new Date(now.getTime() - (days - 1 - idx) * 86_400_000);
    const bucket = d.toISOString().slice(0, 10);
    const total = claude + codex + agy;
    return {
      bucket,
      by_tool_nanodollars: { claude_code: USD(claude), codex: USD(codex), antigravity: USD(agy) },
      total_nanodollars: USD(total),
      total_tokens: Math.round(total * 340_000),
    };
  }) satisfies BurnPoint[];
}

function makeInitialSessions(): SessionSummary[] {
  const now = Date.now();
  return [
    {
      machine_id: "mach-mbp-01",
      machine_hostname: "mbp-m4-max.local",
      session_id: "sess-cl-9f2a41",
      parent_session_id: null,
      tool: "claude_code",
      model: "claude-opus-4-5",
      project: "/Users/aryank/dev/tokonomi",
      started_at: new Date(now - 52 * 60_000).toISOString(),
      last_event_at: new Date(now - 3 * 60_000).toISOString(),
      duration_ms: 49 * 60_000,
      tokens: {
        input_tokens: 184_200,
        output_tokens: 46_800,
        thinking_tokens: 38_400,
        cache_read_tokens: 2_840_000,
        cache_write_5m_tokens: 215_000,
        cache_write_1h_tokens: 64_000,
      },
      total_tokens: 3_388_400,
      cost_nanodollars: USD(29.84),
      unpriced_events: 0,
      event_count: 42,
      subagent_count: 3,
      has_traces: true,
      contributions: [],
      matches: [],
      share_bps: 0,
    },
    {
      machine_id: "mach-linux-02",
      machine_hostname: "workstation-nixos",
      session_id: "sess-cx-7c1b80",
      parent_session_id: null,
      tool: "codex",
      model: "gpt-5.3-codex",
      project: "/home/aryank/src/kestrel-db",
      started_at: new Date(now - 140 * 60_000).toISOString(),
      last_event_at: new Date(now - 74 * 60_000).toISOString(),
      duration_ms: 66 * 60_000,
      tokens: {
        input_tokens: 268_000,
        output_tokens: 58_900,
        thinking_tokens: 94_200,
        cache_read_tokens: 1_910_000,
        cache_write_5m_tokens: 120_000,
        cache_write_1h_tokens: 0,
      },
      total_tokens: 2_451_100,
      cost_nanodollars: USD(18.62),
      unpriced_events: 0,
      event_count: 31,
      subagent_count: 2,
      has_traces: true,
      contributions: [],
      matches: [],
      share_bps: 0,
    },
    {
      machine_id: "mach-mbp-01",
      machine_hostname: "mbp-m4-max.local",
      session_id: "sess-ag-44e9d2",
      parent_session_id: null,
      tool: "antigravity",
      model: "gemini-2.5-pro",
      project: "/Users/aryank/dev/tokonomi",
      started_at: new Date(now - 240 * 60_000).toISOString(),
      last_event_at: new Date(now - 195 * 60_000).toISOString(),
      duration_ms: 45 * 60_000,
      tokens: {
        input_tokens: 312_000,
        output_tokens: 41_300,
        thinking_tokens: 72_500,
        cache_read_tokens: 1_450_000,
        cache_write_5m_tokens: 80_000,
        cache_write_1h_tokens: 0,
      },
      total_tokens: 1_955_800,
      cost_nanodollars: USD(11.48),
      unpriced_events: 0,
      event_count: 27,
      subagent_count: 2,
      has_traces: true,
      contributions: [],
      matches: [],
      share_bps: 0,
    },
    {
      machine_id: "mach-hetzner-03",
      machine_hostname: "dev-hetzner-eu1",
      session_id: "sess-cl-18ab03",
      parent_session_id: null,
      tool: "claude_code",
      model: "claude-sonnet-4-5",
      project: "/srv/dev/edge-router",
      started_at: new Date(now - 6 * 3_600_000).toISOString(),
      last_event_at: new Date(now - 5.2 * 3_600_000).toISOString(),
      duration_ms: 48 * 60_000,
      tokens: {
        input_tokens: 145_000,
        output_tokens: 31_200,
        thinking_tokens: 18_000,
        cache_read_tokens: 1_120_000,
        cache_write_5m_tokens: 94_000,
        cache_write_1h_tokens: 0,
      },
      total_tokens: 1_408_200,
      cost_nanodollars: USD(7.92),
      unpriced_events: 0,
      event_count: 19,
      subagent_count: 1,
      has_traces: false,
      contributions: [],
      matches: [],
      share_bps: 0,
    },
    {
      machine_id: "mach-linux-02",
      machine_hostname: "workstation-nixos",
      session_id: "sess-cx-55f21c",
      parent_session_id: null,
      tool: "codex",
      model: "o4-mini-high",
      project: "/home/aryank/src/tokonomi",
      started_at: new Date(now - 9 * 3_600_000).toISOString(),
      last_event_at: new Date(now - 8.4 * 3_600_000).toISOString(),
      duration_ms: 36 * 60_000,
      tokens: {
        input_tokens: 98_400,
        output_tokens: 24_100,
        thinking_tokens: 61_200,
        cache_read_tokens: 620_000,
        cache_write_5m_tokens: 0,
        cache_write_1h_tokens: 0,
      },
      total_tokens: 803_700,
      cost_nanodollars: USD(4.15),
      unpriced_events: 0,
      event_count: 15,
      subagent_count: 0,
      has_traces: true,
      contributions: [],
      matches: [],
      share_bps: 0,
    },
  ];
}

function makeSessionDetail(session: SessionSummary): SessionDetailResponse {
  const startMs = Date.parse(session.started_at);
  const share = (total: number | bigint, fraction: number) => Math.round(Number(total) * fraction);
  const sub1Tokens: TokenCounts = {
    input_tokens: share(session.tokens.input_tokens, 0.24),
    output_tokens: share(session.tokens.output_tokens, 0.22),
    thinking_tokens: share(session.tokens.thinking_tokens, 0.28),
    cache_read_tokens: share(session.tokens.cache_read_tokens, 0.2),
    cache_write_5m_tokens: share(session.tokens.cache_write_5m_tokens, 0.18),
    cache_write_1h_tokens: 0,
  };
  const sub2Tokens: TokenCounts = {
    input_tokens: share(session.tokens.input_tokens, 0.18),
    output_tokens: share(session.tokens.output_tokens, 0.19),
    thinking_tokens: share(session.tokens.thinking_tokens, 0.21),
    cache_read_tokens: share(session.tokens.cache_read_tokens, 0.16),
    cache_write_5m_tokens: share(session.tokens.cache_write_5m_tokens, 0.14),
    cache_write_1h_tokens: 0,
  };

  const priceCounts = (count: number) => ({
    event_count: count,
    unpriced_events: session.event_count
      ? Math.round((count * session.unpriced_events) / session.event_count)
      : 0,
  });
  const tree: SessionTreeNode = {
    session_id: session.session_id,
    subagent_id: null,
    label: `Root Session · ${session.model}`,
    tool: session.tool,
    model: session.model,
    is_subagent: false,
    started_at: session.started_at,
    duration_ms: session.duration_ms,
    tokens: session.tokens,
    cost_nanodollars: session.cost_nanodollars,
    ...priceCounts(session.event_count),
    children:
      session.subagent_count > 0
        ? [
            {
              session_id: `${session.session_id}-sub-1`,
              subagent_id: "subagent-explorer",
              label: "Codebase Explorer (read-only)",
              tool: session.tool,
              model: session.tool === "claude_code" ? "claude-sonnet-4-5" : session.model,
              is_subagent: true,
              started_at: new Date(startMs + 4 * 60_000).toISOString(),
              duration_ms: Math.round(session.duration_ms * 0.28),
              tokens: sub1Tokens,
              cost_nanodollars: share(session.cost_nanodollars, 0.22),
              ...priceCounts(Math.max(4, Math.round(session.event_count * 0.24))),
              children: [],
            },
            ...(session.subagent_count > 1
              ? [
                  {
                    session_id: `${session.session_id}-sub-2`,
                    subagent_id: "subagent-verifier",
                    label: "Test & Mutation Verifier",
                    tool: session.tool,
                    model: session.model,
                    is_subagent: true,
                    started_at: new Date(startMs + 18 * 60_000).toISOString(),
                    duration_ms: Math.round(session.duration_ms * 0.34),
                    tokens: sub2Tokens,
                    cost_nanodollars: share(session.cost_nanodollars, 0.19),
                    ...priceCounts(Math.max(3, Math.round(session.event_count * 0.2))),
                    children: [
                      {
                        session_id: `${session.session_id}-sub-2a`,
                        subagent_id: "subagent-diff-check",
                        label: "Schema Compatibility Auditor",
                        tool: session.tool,
                        model: session.model,
                        is_subagent: true,
                        started_at: new Date(startMs + 24 * 60_000).toISOString(),
                        duration_ms: Math.round(session.duration_ms * 0.12),
                        tokens: {
                          input_tokens: 18_400,
                          output_tokens: 4_120,
                          thinking_tokens: 6_300,
                          cache_read_tokens: 142_000,
                          cache_write_5m_tokens: 12_000,
                          cache_write_1h_tokens: 0,
                        },
                        cost_nanodollars: share(session.cost_nanodollars, 0.06),
                        ...priceCounts(3),
                        children: [],
                      },
                    ],
                  },
                ]
              : []),
          ]
        : [],
  };

  const stepSpecs: Array<{
    label: string;
    offsetPct: number;
    durPct: number;
    share: number;
    subagentId: string | null;
  }> = [
    {
      label: "Prompt ingest & repo index warmup",
      offsetPct: 0.0,
      durPct: 0.1,
      share: 0.14,
      subagentId: null,
    },
    {
      label: "Subagent scan: spec & schema lookup",
      offsetPct: 0.09,
      durPct: 0.18,
      share: 0.13,
      subagentId: session.subagent_count > 0 ? "subagent-explorer" : null,
    },
    {
      label: "Architecture plan & type synthesis",
      offsetPct: 0.26,
      durPct: 0.16,
      share: 0.19,
      subagentId: null,
    },
    {
      label: "Implementation patch batch #1",
      offsetPct: 0.42,
      durPct: 0.19,
      share: 0.21,
      subagentId: null,
    },
    {
      label: "Subagent verification & test generation",
      offsetPct: 0.6,
      durPct: 0.21,
      share: 0.18,
      subagentId: session.subagent_count > 1 ? "subagent-verifier" : null,
    },
    {
      label: "Clippy / fmt pass & final summary",
      offsetPct: 0.82,
      durPct: 0.18,
      share: 0.15,
      subagentId: null,
    },
  ];

  const steps: SessionStep[] = stepSpecs.map((spec, idx) => {
    const offsetMs = Math.round(session.duration_ms * spec.offsetPct);
    const durationMs = Math.max(1500, Math.round(session.duration_ms * spec.durPct));
    return {
      event_id: `${session.session_id}-evt-${String(idx + 1).padStart(2, "0")}`,
      timestamp: new Date(startMs + offsetMs).toISOString(),
      offset_ms: offsetMs,
      duration_ms: durationMs,
      model:
        spec.subagentId === "subagent-explorer" && session.tool === "claude_code"
          ? "claude-sonnet-4-5"
          : session.model,
      tool: session.tool,
      session_id: spec.subagentId ? `${session.session_id}-${spec.subagentId}` : session.session_id,
      is_subagent: spec.subagentId !== null,
      subagent_id: spec.subagentId,
      label: spec.label,
      provider: session.tool === "codex" && idx === 0 ? "gateway" : null,
      billing_method: session.tool === "codex" ? "api" : null,
      subscription_id: null,
      plan: null,
      actual_spend_nanodollars: session.tool === "codex" && idx === 0 ? "0" : null,
      priced: session.unpriced_events === 0 || idx >= session.unpriced_events,
      estimated_using: null,
      tokens: {
        input_tokens: share(session.tokens.input_tokens, spec.share),
        output_tokens: share(session.tokens.output_tokens, spec.share),
        thinking_tokens: share(session.tokens.thinking_tokens, spec.share),
        cache_read_tokens: share(session.tokens.cache_read_tokens, spec.share),
        cache_write_5m_tokens: share(session.tokens.cache_write_5m_tokens, spec.share),
        cache_write_1h_tokens: share(session.tokens.cache_write_1h_tokens, spec.share),
      },
      cost_nanodollars: share(session.cost_nanodollars, spec.share),
    };
  });

  return { session, tree, steps };
}

function makeTraceTranscripts(): Record<string, TraceTurn[]> {
  const now = Date.now();
  return {
    "mach-mbp-01::claude_code::sess-cl-9f2a41": [
      {
        turn_index: 0,
        timestamp: new Date(now - 52 * 60_000).toISOString(),
        role: "user",
        content:
          "Implement the embedded SPA asset resolver in crates/web-assets so /api/* always returns 404 NotFound, immutable Vite assets get max-age=31536000, and ETag If-None-Match returns 304.",
      },
      {
        turn_index: 1,
        timestamp: new Date(now - 51 * 60_000).toISOString(),
        role: "thinking",
        model: "claude-opus-4-5",
        content:
          "Check deny.toml licenses before adding rust-embed. Avoid interpolate-folder-path since shellexpand pulls option-ext (MPL-2.0). Use build.rs cfg(tokonomi_has_web_dist) plus a compile-time placeholder/ folder so Rust CI passes with zero Node.js.",
      },
      {
        turn_index: 2,
        timestamp: new Date(now - 49 * 60_000).toISOString(),
        role: "tool_call",
        tool_name: "write_file",
        content: `pub fn resolve_asset<S: AssetSource>(
    source: &S,
    request_path: &str,
    if_none_match: Option<&str>,
) -> AssetLookup {
    let clean = strip_query_and_fragment(request_path);
    if has_forbidden_path_syntax(clean) {
        return AssetLookup::NotFound;
    }
    let normalized = clean.trim_start_matches('/');
    if is_api_path(normalized) {
        return AssetLookup::NotFound;
    }
    // Resolve exact asset or SPA fallback
    resolve_or_fallback(source, normalized, if_none_match)
}`,
      },
      {
        turn_index: 3,
        timestamp: new Date(now - 47 * 60_000).toISOString(),
        role: "tool_result",
        tool_name: "run_command",
        content: `$ scripts/hooks/verify.sh
==> cargo fmt --check
==> cargo clippy --workspace --all-targets -- -D warnings
==> cargo nextest run --workspace
    PASS [ 0.041s] tokonomi-web-assets::web_assets_oracles rejects_path_traversal_and_unsafe_characters
    PASS [ 0.038s] tokonomi-web-assets::web_assets_oracles excludes_api_paths_from_spa_and_placeholder_fallback
    PASS [ 0.019s] tokonomi-web-assets::web_assets_oracles computes_etag_and_handles_if_none_match
==> check-spec-links: OK (58 spec IDs linted and linked)
verify: PASS`,
      },
      {
        turn_index: 4,
        timestamp: new Date(now - 45 * 60_000).toISOString(),
        role: "assistant",
        model: "claude-opus-4-5",
        content:
          "Implemented `tokonomi-web-assets` with strict path traversal rejection, `/api/*` exclusion, deterministic MIME types, SHA-256 ETag conditional responses, and a self-contained HTML fallback when `web/dist/` is absent. All verification gates pass.",
      },
    ],
    "mach-linux-02::codex::sess-cx-7c1b80": [
      {
        turn_index: 0,
        timestamp: new Date(now - 140 * 60_000).toISOString(),
        role: "user",
        content:
          "Optimize the SQLite WAL checkpoint and FTS5 trace search query in hub-store so p99 search latency stays under 15ms across 100k trace chunks.",
      },
      {
        turn_index: 1,
        timestamp: new Date(now - 134 * 60_000).toISOString(),
        role: "tool_call",
        tool_name: "edit_file",
        content: `SELECT
  c.machine_id,
  c.session_id,
  snippet(trace_fts, 0, '<mark>', '</mark>', '…', 24) AS hit_snippet,
  bm25(trace_fts) AS rank
FROM trace_fts
JOIN trace_chunks c ON c.rowid = trace_fts.rowid
WHERE trace_fts MATCH ?1
ORDER BY rank
LIMIT 50;`,
      },
      {
        turn_index: 2,
        timestamp: new Date(now - 129 * 60_000).toISOString(),
        role: "assistant",
        model: "gpt-5.3-codex",
        content:
          "Indexed the `trace_fts` virtual table with `porter unicode61` tokenization and covered `machine_id` filtering on the join key. Benchmarked 100k chunks at 6.4ms p99.",
      },
    ],
    "mach-mbp-01::antigravity::sess-ag-44e9d2": [
      {
        turn_index: 0,
        timestamp: new Date(now - 240 * 60_000).toISOString(),
        role: "user",
        content:
          "Wire GET/PUT /api/v1/config with strong ETag optimistic locking and surface a 409 Conflict merge banner in the Settings editor.",
      },
      {
        turn_index: 1,
        timestamp: new Date(now - 232 * 60_000).toISOString(),
        role: "tool_call",
        tool_name: "write_file",
        content: `export async function saveHubConfig(config: TokonomiConfig, etag: string): Promise<HubConfigResponse> {
  const res = await fetch("/api/v1/config", {
    method: "PUT",
    headers: {
      "Content-Type": "application/json",
      "If-Match": etag,
    },
    body: JSON.stringify(config, null, 2),
  });
  if (res.status === 409) {
    throw new ConfigConflictError(await res.json());
  }
  return res.json();
}`,
      },
      {
        turn_index: 2,
        timestamp: new Date(now - 220 * 60_000).toISOString(),
        role: "assistant",
        model: "gemini-2.5-pro",
        content:
          "Optimistic locking is active with `If-Match`. On `409 Conflict`, the UI preserves unsaved local edits and lets the operator reload remote `config.json` or force-apply.",
      },
    ],
  };
}

const LOCAL_ID = "mach-mbp-01";

function makeIntegrations(): Integration[] {
  function item(
    id: string,
    name: string,
    color: string,
    state: Integration["machines"][number]["status"],
    subscription_provider: string | null = null,
    access: string | null = null,
    scope_label: string | null = null,
  ): Integration {
    const built_in = id !== "studio";
    return {
      id,
      name,
      color,
      icon: null,
      capabilities: access ? ["account"] : subscription_provider ? ["usage", "traces"] : ["usage"],
      built_in,
      editable: !access && built_in,
      subscription_provider,
      access,
      scope_label,
      machines: [
        {
          machine_id: built_in ? LOCAL_ID : "mach-linux-02",
          name: null,
          icon: null,
          color: null,
          status: state,
          allowed: built_in && state !== "disabled",
          error: state === "error" ? "source_unavailable" : null,
          last_success_us: state === "connected" ? Date.now() * 1000 : null,
        },
      ],
    };
  }
  return [
    item("claude_code", "Claude Code", "#D97757", "connected", "anthropic"),
    item("codex", "OpenAI Codex", "#10B981", "connected", "openai"),
    item("antigravity", "Antigravity", "#818CF8", "connected", "google"),
    item("studio", "Remote Studio", "#D946EF", "connected"),
    item("muse_code", "Muse Code", "#3164EE", "detected"),
    item("opencode", "OpenCode", "#657490", "error"),
    item("pi", "Pi", "#399D62", "disabled"),
    item("gemini_cli", "Gemini CLI", "#3B85FD", "missing"),
    item("openrouter", "OpenRouter", "#6566AD", "connected", null, "API key · limits and usage"),
    item(
      "github",
      "GitHub Copilot",
      "#455566",
      "missing",
      null,
      "Personal access token · net AI credits",
      "GitHub username",
    ),
    item("cursor", "Cursor", "#895577", "missing", null, "Team Admin API key · team token usage"),
  ];
}

function billingData(month: string, config: TokonomiConfig): BillingResponse {
  const settings = config.billing ?? { accounts: [], assignments: [], reports: [] };
  const personal: PayerTotals = {
    tokens: 52800,
    unpriced_events: 0,
    actual_spend_nanodollars: "120000000000",
    effective_cost_nanodollars: "10000000000",
    api_value_nanodollars: "35250000000",
    roi_bps: 35250,
  };
  const employer: PayerTotals = {
    tokens: 21000,
    unpriced_events: 2,
    actual_spend_nanodollars: null,
    effective_cost_nanodollars: null,
    api_value_nanodollars: null,
    roi_bps: null,
  };
  const accounts: AccountSummary[] = settings.accounts.map((a) => ({
    ...a,
    ...(a.payer === "personal" ? personal : employer),
    reported_tokens: null,
    unattributed_tokens: null,
    discrepancy_tokens: null,
    matched_responses: 0,
    unmatched_responses: 0,
    connection:
      a.id === "personal"
        ? {
            status: "connected",
            last_attempt_us: Date.now() * 1000,
            last_success_us: Date.now() * 1000,
            measurements: [
              {
                label: "Remaining",
                unit: "USD",
                value: "74.5",
                reset_interval: "monthly",
                reset_at: "2026-02-01T00:00:00Z",
                month: null,
              },
            ],
          }
        : null,
  }));
  return { month, settings, personal, employer, unassigned_tokens: 542, accounts };
}

class HubFixture {
  integrations = makeIntegrations();
  settings = new Map<string, IntegrationSettings>();
  getIntegrations(): IntegrationsResponse {
    return {
      integrations: this.integrations,
      local_machine_id: LOCAL_ID,
      revision: this.currentRevision(),
      rejected: [],
      plans: bundledPlans,
    };
  }

  getIntegration(id: string): IntegrationSettings | null {
    const local = this.integrations.find((t) => t.id === id && t.editable);
    if (!local) return null;
    return {
      ...(this.settings.get(id) ?? {
        id,
        enabled: local.machines[0].status !== "disabled",
        manifest: null,
        dirs: null,
        manifest_revision: null,
      }),
      revision: this.currentRevision(),
    };
  }

  saveIntegration(id: string, body: UpdateIntegration, ifMatch: string) {
    if (ifMatch !== this.currentEtag()) return { error: "conflict", status: 409 };
    const existing = this.integrations.find((t) => t.id === id);
    const current = this.getIntegration(id);
    if (
      body.manifest &&
      (existing?.built_in ||
        body.manifest.id !== id ||
        Object.values(body.manifest.fields).some(
          (path) => !path.startsWith("/") || /~(?![01])/.test(path),
        ))
    )
      return { error: "invalid definition", status: 400 };
    if (
      (body.create_only && current?.manifest) ||
      (body.manifest_revision && body.manifest_revision !== current?.manifest_revision)
    )
      return { error: "conflict", status: 409 };
    const others = (existing?.machines ?? [])
      .filter((m) => m.machine_id !== LOCAL_ID)
      .map((m) => ({
        ...m,
        name: m.name ?? existing?.name ?? null,
        icon: m.icon ?? existing?.icon ?? null,
        color: m.color ?? existing?.color ?? null,
      }));
    const obj = body.manifest ?? current?.manifest;
    const machine = {
      machine_id: LOCAL_ID,
      status: body.enabled ? ("detected" as const) : ("disabled" as const),
      allowed: body.enabled,
      error: null,
      last_success_us: null,
      name: null,
      icon: null,
      color: null,
    };
    const item: Integration = {
      id,
      name: obj?.name ?? existing?.name ?? id,
      color: obj?.color ?? existing?.color ?? "#123456",
      icon: obj?.icon ?? null,
      built_in: existing?.built_in ?? false,
      editable: true,
      capabilities: existing?.capabilities ?? ["usage"],
      machines: [machine, ...others],
      access: null,
      scope_label: null,
      subscription_provider: existing?.subscription_provider ?? null,
    };
    this.integrations = [...this.integrations.filter((t) => t.id !== id), item];
    this.configVersion++;
    this.settings.set(id, {
      ...current,
      ...body,
      id,
      manifest: obj ?? null,
      revision: this.currentRevision(),
      manifest_revision: obj ? "rev-manifest-" + this.configVersion : null,
    });
    return { revision: this.currentRevision(), status: 200 };
  }

  getBilling(month = new Date().toISOString().slice(0, 7)) {
    return billingData(month, this.config);
  }

  machines: MachineSummary[] = makeInitialMachines();
  sessions: SessionSummary[] = makeInitialSessions();
  transcripts: Record<string, TraceTurn[]> = makeTraceTranscripts();
  skippedChunks = 0;
  matchesTruncated = false;
  config: TokonomiConfig = structuredClone(INITIAL_CONFIG);
  rawJson: string = JSON.stringify(INITIAL_CONFIG, null, 2);
  configVersion = 1;
  parseError: string | null = null;
  configUpdatedAt = new Date().toISOString();

  reset(): void {
    this.integrations = makeIntegrations();
    this.settings.clear();
    this.machines = makeInitialMachines();
    this.sessions = makeInitialSessions();
    this.transcripts = makeTraceTranscripts();
    this.skippedChunks = 0;
    this.matchesTruncated = false;
    this.config = structuredClone(INITIAL_CONFIG);
    this.rawJson = JSON.stringify(INITIAL_CONFIG, null, 2);
    this.configVersion = 1;
    this.parseError = null;
    this.configUpdatedAt = new Date().toISOString();
  }

  currentRevision(): string {
    return `hub-cfg-v${this.configVersion}`;
  }

  currentEtag(): string {
    return `"${this.currentRevision()}"`;
  }

  getOverview(range = "30d", tools: string[] = []): OverviewResponse {
    const scale = range === "24h" ? 0.08 : range === "7d" ? 0.34 : 1;
    const toolStats: Record<
      ToolId,
      { cost: number; tokens: Record<keyof TokenCounts, number>; events: number; sessions: number }
    > = {
      claude_code: {
        cost: Math.round(USD(514.28) * scale),
        tokens: {
          input_tokens: Math.round(4_820_000 * scale),
          output_tokens: Math.round(1_140_000 * scale),
          thinking_tokens: Math.round(890_000 * scale),
          cache_read_tokens: Math.round(64_200_000 * scale),
          cache_write_5m_tokens: Math.round(5_180_000 * scale),
          cache_write_1h_tokens: Math.round(1_240_000 * scale),
        },
        events: Math.round(1420 * scale),
        sessions: Math.round(64 * scale),
      },
      codex: {
        cost: Math.round(USD(286.74) * scale),
        tokens: {
          input_tokens: Math.round(5_910_000 * scale),
          output_tokens: Math.round(1_380_000 * scale),
          thinking_tokens: Math.round(2_410_000 * scale),
          cache_read_tokens: Math.round(38_900_000 * scale),
          cache_write_5m_tokens: Math.round(1_620_000 * scale),
          cache_write_1h_tokens: 0,
        },
        events: Math.round(980 * scale),
        sessions: Math.round(47 * scale),
      },
      antigravity: {
        cost: Math.round(USD(87.22) * scale),
        tokens: {
          input_tokens: Math.round(3_420_000 * scale),
          output_tokens: Math.round(620_000 * scale),
          thinking_tokens: Math.round(1_190_000 * scale),
          cache_read_tokens: Math.round(19_400_000 * scale),
          cache_write_5m_tokens: Math.round(740_000 * scale),
          cache_write_1h_tokens: 0,
        },
        events: Math.round(512 * scale),
        sessions: Math.round(28 * scale),
      },
    };

    const byTool = Object.keys(toolStats)
      .filter((id) => !tools.length || tools.includes(id))
      .map((tool) => {
        const provider =
          this.integrations.find((item) => item.id === tool)?.subscription_provider ?? "";
        const plans = plansForProvider(bundledPlans, provider);
        const matching = this.config.subscriptions.filter((s) => s.provider === provider);
        const primary = matching[0];
        const planNanoRaw = matching.reduce(
          (sum, s) => sum + (resolvePlanPriceNanodollars(plans, s.plan, s.custom_monthly_usd) ?? 0),
          0,
        );
        const planNano = matching.length ? planNanoRaw : null;
        const apiNano = toolStats[tool].cost;
        const roiBps = planNano && planNano > 0 ? Math.round((apiNano * 10_000) / planNano) : null;
        return {
          tool,
          plan_id: primary ? primary.plan : null,
          plan_label: primary
            ? resolvePlanLabel(plans, primary.plan, primary.custom_monthly_usd)
            : null,
          plan_price_nanodollars: planNano,
          api_cost_nanodollars: apiNano,
          roi_bps: roiBps,
          tokens: toolStats[tool].tokens,
          event_count: toolStats[tool].events,
          unpriced_events: tool === "claude_code" ? 7 : 0,
          session_count: toolStats[tool].sessions,
        };
      }) satisfies ToolRoiSummary[];

    const totalTokens = byTool.reduce(
      (acc, t) => ({
        input_tokens: acc.input_tokens + t.tokens.input_tokens,
        output_tokens: acc.output_tokens + t.tokens.output_tokens,
        thinking_tokens: acc.thinking_tokens + t.tokens.thinking_tokens,
        cache_read_tokens: acc.cache_read_tokens + t.tokens.cache_read_tokens,
        cache_write_5m_tokens: acc.cache_write_5m_tokens + t.tokens.cache_write_5m_tokens,
        cache_write_1h_tokens: acc.cache_write_1h_tokens + t.tokens.cache_write_1h_tokens,
      }),
      {
        input_tokens: 0,
        output_tokens: 0,
        thinking_tokens: 0,
        cache_read_tokens: 0,
        cache_write_5m_tokens: 0,
        cache_write_1h_tokens: 0,
      },
    );

    const totalApi = byTool.reduce((s, t) => s + t.api_cost_nanodollars, 0);
    const totalPlanRaw = byTool.reduce((s, t) => s + (t.plan_price_nanodollars ?? 0), 0);
    const totalPlan = byTool.some((t) => t.plan_price_nanodollars !== null) ? totalPlanRaw : null;
    const overallRoi =
      totalPlan && totalPlan > 0 ? Math.round((totalApi * 10_000) / totalPlan) : null;

    const totalInputSide =
      totalTokens.input_tokens +
      totalTokens.cache_read_tokens +
      totalTokens.cache_write_5m_tokens +
      totalTokens.cache_write_1h_tokens;
    const cacheHitBps =
      totalInputSide > 0
        ? Math.round((totalTokens.cache_read_tokens * 10_000) / totalInputSide)
        : 0;

    return {
      range,
      generated_at: new Date().toISOString(),
      total_tokens: totalTokens,
      total_api_cost_nanodollars: totalApi,
      total_plan_price_nanodollars: totalPlan,
      overall_roi_bps: overallRoi,
      active_machine_count: this.machines.filter((m) => m.status === "online").length,
      total_machine_count: this.machines.length,
      session_count: byTool.reduce((s, t) => s + t.session_count, 0),
      subagent_share_bps: 3140,
      cache_hit_ratio_bps: cacheHitBps,
      by_tool: byTool,
      burn_series: makeBurnSeries().map((point) => {
        const values = Object.fromEntries(
          Object.entries(point.by_tool_nanodollars).filter(
            ([id]) => !tools.length || tools.includes(id),
          ),
        );
        return {
          ...point,
          by_tool_nanodollars: values,
          total_nanodollars: Object.values(values).reduce((n, x) => n + x, 0),
        };
      }),
      machines: this.machines,
      unpriced_models: byTool.some((row) => row.unpriced_events)
        ? ["claude-experimental-preview-202612"]
        : [],
      unpriced_events: byTool.reduce((sum, row) => sum + row.unpriced_events, 0),
      auto_review_estimates: { "gpt-5.6-luna": 12 },
    };
  }

  getAttribution(
    groupBy: AttributionGroupBy,
    range = "30d",
    tools: string[] = [],
  ): AttributionResponse {
    const rawRows: Array<{
      key: string;
      label: string;
      tool?: ToolId;
      is_subagent?: boolean;
      claude: number;
      codex: number;
      agy: number;
      events: number;
      sessions: number;
    }> = (() => {
      switch (groupBy) {
        case "machine":
          return [
            {
              key: "mach-mbp-01",
              label: "mbp-m4-max.local",
              claude: 286.4,
              codex: 138.2,
              agy: 58.04,
              events: 1520,
              sessions: 71,
            },
            {
              key: "mach-linux-02",
              label: "workstation-nixos",
              claude: 174.1,
              codex: 135.08,
              agy: 0,
              events: 990,
              sessions: 48,
            },
            {
              key: "mach-hetzner-03",
              label: "dev-hetzner-eu1",
              claude: 53.78,
              codex: 13.46,
              agy: 29.18,
              events: 402,
              sessions: 20,
            },
          ];
        case "project":
          return [
            {
              key: "/Users/aryank/dev/tokonomi",
              label: "dev/tokonomi",
              claude: 242.5,
              codex: 118.4,
              agy: 62.1,
              events: 1210,
              sessions: 56,
            },
            {
              key: "/home/aryank/src/kestrel-db",
              label: "src/kestrel-db",
              claude: 141.2,
              codex: 109.6,
              agy: 12.4,
              events: 840,
              sessions: 38,
            },
            {
              key: "/srv/dev/edge-router",
              label: "dev/edge-router",
              claude: 84.3,
              codex: 38.2,
              agy: 12.72,
              events: 510,
              sessions: 26,
            },
            {
              key: "unattributed",
              label: "unattributed",
              claude: 46.28,
              codex: 20.54,
              agy: 0,
              events: 352,
              sessions: 19,
            },
          ];
        case "tool":
          return [
            {
              key: "claude_code",
              label: "Claude Code",
              tool: "claude_code",
              claude: 514.28,
              codex: 0,
              agy: 0,
              events: 1420,
              sessions: 64,
            },
            {
              key: "codex",
              label: "OpenAI Codex",
              tool: "codex",
              claude: 0,
              codex: 286.74,
              agy: 0,
              events: 980,
              sessions: 47,
            },
            {
              key: "antigravity",
              label: "Antigravity",
              tool: "antigravity",
              claude: 0,
              codex: 0,
              agy: 87.22,
              events: 512,
              sessions: 28,
            },
          ];
        case "provider":
          return [
            {
              key: "openrouter",
              label: "OpenRouter",
              claude: 5,
              codex: 3,
              agy: 0,
              events: 20,
              sessions: 7,
            },
          ];
        case "account":
          return [
            {
              key: "personal",
              label: "Personal plan",
              claude: 10,
              codex: 2,
              agy: 4,
              events: 50,
              sessions: 10,
            },
          ];
        case "model":
          return [
            {
              key: "claude-opus-4-5",
              label: "claude-opus-4-5",
              tool: "claude_code",
              claude: 362.1,
              codex: 0,
              agy: 0,
              events: 790,
              sessions: 36,
            },
            {
              key: "gpt-5.3-codex",
              label: "gpt-5.3-codex",
              tool: "codex",
              claude: 0,
              codex: 214.5,
              agy: 0,
              events: 640,
              sessions: 31,
            },
            {
              key: "claude-sonnet-4-5",
              label: "claude-sonnet-4-5",
              tool: "claude_code",
              claude: 152.18,
              codex: 0,
              agy: 0,
              events: 630,
              sessions: 28,
            },
            {
              key: "gemini-2.5-pro",
              label: "gemini-2.5-pro",
              tool: "antigravity",
              claude: 0,
              codex: 0,
              agy: 87.22,
              events: 512,
              sessions: 28,
            },
            {
              key: "o4-mini-high",
              label: "o4-mini-high",
              tool: "codex",
              claude: 0,
              codex: 72.24,
              agy: 0,
              events: 340,
              sessions: 16,
            },
          ];
        case "subagent":
          return [
            {
              key: "primary",
              label: "Primary Sessions",
              is_subagent: false,
              claude: 348.2,
              codex: 196.4,
              agy: 65.1,
              events: 1988,
              sessions: 139,
            },
            {
              key: "subagent",
              label: "Subagent Workers",
              is_subagent: true,
              claude: 166.08,
              codex: 90.34,
              agy: 22.12,
              events: 924,
              sessions: 88,
            },
          ];
        case "day":
          return makeBurnSeries()
            .slice()
            .reverse()
            .map((b) => ({
              key: b.bucket,
              label: b.bucket,
              claude: b.by_tool_nanodollars.claude_code / NANODOLLARS_PER_USD,
              codex: b.by_tool_nanodollars.codex / NANODOLLARS_PER_USD,
              agy: b.by_tool_nanodollars.antigravity / NANODOLLARS_PER_USD,
              events: Math.round((b.total_nanodollars / NANODOLLARS_PER_USD) * 3.8),
              sessions: Math.max(2, Math.round(b.total_nanodollars / NANODOLLARS_PER_USD / 6.5)),
            }));
      }
    })();

    for (const row of rawRows) {
      if (tools.length && !tools.includes("claude_code")) row.claude = 0;
      if (tools.length && !tools.includes("codex")) row.codex = 0;
      if (tools.length && !tools.includes("antigravity")) row.agy = 0;
    }
    const totalCost = rawRows.reduce((s, r) => s + USD(r.claude + r.codex + r.agy), 0);
    const rows: AttributionRow[] = rawRows.map((r) => {
      const cost = USD(r.claude + r.codex + r.agy);
      const totalTok = Math.round((r.claude + r.codex + r.agy) * 310_000);
      const tokens: TokenCounts = {
        input_tokens: Math.round(totalTok * 0.14),
        output_tokens: Math.round(totalTok * 0.04),
        thinking_tokens: Math.round(totalTok * 0.05),
        cache_read_tokens: Math.round(totalTok * 0.69),
        cache_write_5m_tokens: Math.round(totalTok * 0.06),
        cache_write_1h_tokens: Math.round(totalTok * 0.02),
      };
      return {
        key: r.key,
        label: r.label,
        tool: r.tool,
        is_subagent: r.is_subagent,
        tokens,
        total_tokens: sumTokens(tokens),
        cost_nanodollars: cost,
        share_bps: totalCost > 0 ? Math.round((cost * 10_000) / totalCost) : 0,
        event_count: r.events,
        unpriced_events: 0,
        session_count: r.sessions,
        by_tool_nanodollars: {
          claude_code: USD(r.claude),
          codex: USD(r.codex),
          antigravity: USD(r.agy),
        },
      };
    });

    return {
      group_by: groupBy,
      range,
      total_cost_nanodollars: totalCost,
      total_tokens: rows.reduce((s, r) => s + BigInt(r.total_tokens), 0n),
      rows,
    };
  }

  getSessions(params: URLSearchParams): SessionSummary[] {
    const query = (params.get("q") ?? "").trim().toLowerCase();
    const allows = (key: string, value: string | null) =>
      !params.has(key) || params.getAll(key).includes(value ?? "");
    return this.sessions.flatMap((root) => {
      if (root.parent_session_id || !allows("tool", root.tool) ||
          !allows("machine_id", root.machine_id) || !allows("project", root.project) ||
          !allows("model", root.model)) return [];
      if (!query) return [root];
      const members = this.sessions.filter((s) =>
        s.machine_id === root.machine_id && s.tool === root.tool &&
        (s.session_id === root.session_id || s.parent_session_id === root.session_id),
      );
      const matches = members.flatMap((s) => {
        const turns = this.transcripts[`${s.machine_id}::${s.tool}::${s.session_id}`] ?? [];
        return turns.filter((t) => t.content.toLowerCase().includes(query)).map((t) => ({
          session_id: s.session_id,
          turn_index: t.turn_index,
          role: t.role,
          snippet: buildHighlightedSnippet(t.content, query),
        }));
      });
      const metadata = members.some((s) =>
        [s.session_id, s.model, s.project].some((value) => value?.toLowerCase().includes(query)),
      );
      return metadata || matches.length ? [{ ...root, matches }] : [];
    });
  }

  getSessionDetail(
    machineId: string,
    sessionId: string,
    tool?: string,
  ): SessionDetailResponse | null {
    const found = this.sessions.find(
      (s) => s.machine_id === machineId && s.session_id === sessionId && (!tool || s.tool === tool),
    );
    return found ? makeSessionDetail(found) : null;
  }

  searchTraces(
    query: string,
    filters?: { tool?: string; machine_id?: string },
  ): TraceSearchResponse {
    const q = query.trim().toLowerCase();
    const hits: TraceSearchHit[] = [];

    for (const session of this.sessions) {
      if (!session.has_traces) continue;
      if (filters?.tool && filters.tool !== "all" && session.tool !== filters.tool) continue;
      if (
        filters?.machine_id &&
        filters.machine_id !== "all" &&
        session.machine_id !== filters.machine_id
      )
        continue;

      const key = `${session.machine_id}::${session.tool}::${session.session_id}`;
      const turns = this.transcripts[key] ?? [];
      for (const turn of turns) {
        const matches =
          !q ||
          turn.content.toLowerCase().includes(q) ||
          (turn.tool_name?.toLowerCase().includes(q) ?? false);
        if (!matches) continue;
        const snippet = buildHighlightedSnippet(turn.content, q);
        hits.push({
          hit_id: `${key}#${turn.turn_index}`,
          machine_id: session.machine_id,
          machine_hostname: session.machine_hostname,
          session_id: session.session_id,
          tool: session.tool,
          project: session.project,
          model: session.model,
          timestamp: turn.timestamp,
          turn_index: turn.turn_index,
          role: turn.role,
          snippet,
          source_hash: `src-${session.session_id}`,
          seq: turn.turn_index,
          token_count: sumTokens(session.tokens),
        });
      }
    }

    return {
      query,
      total_hits: hits.length,
      elapsed_ms: 4,
      hits,
    };
  }

  getTraceSession(
    machineId: string,
    sessionId: string,
    tool?: string,
  ): TraceSessionResponse | null {
    const session = this.sessions.find(
      (s) => s.machine_id === machineId && s.session_id === sessionId && (!tool || s.tool === tool),
    );
    if (!session || !session.has_traces) return null;
    const key = `${machineId}::${session.tool}::${sessionId}`;
    const turns = this.transcripts[key] ?? [];
    return {
      machine_id: session.machine_id,
      machine_hostname: session.machine_hostname,
      session_id: session.session_id,
      tool: session.tool,
      project: session.project,
      started_at: session.started_at,
      turn_count: turns.length,
      skipped_chunks: this.skippedChunks,
      turns,
    };
  }

  deleteTraces(req: DeleteTracesRequest): DeleteTracesResponse {
    let deletedSessions = 0;
    let deletedChunks = 0;
    for (const s of this.sessions) {
      if (!s.has_traces) continue;
      if (req.machine_id && s.machine_id !== req.machine_id) continue;
      if (req.session_id && s.session_id !== req.session_id && s.parent_session_id !== req.session_id) continue;
      if (req.project && s.project !== req.project) continue;
      if (req.tool && s.tool !== req.tool) continue;
      const key = `${s.machine_id}::${s.tool}::${s.session_id}`;
      deletedChunks += this.transcripts[key]?.length ?? 1;
      delete this.transcripts[key];
      s.has_traces = false;
      deletedSessions += 1;
    }
    return {
      deleted_chunks: deletedChunks,
      deleted_sessions: deletedSessions,
      usage_events_preserved: true,
    };
  }

  createJoinToken(req: CreateJoinTokenRequest): CreateJoinTokenResponse {
    const rand = Math.random().toString(36).slice(2, 12) + Math.random().toString(36).slice(2, 12);
    const join_token = `tkj_${rand}`;
    const hubUrl = this.config.hub.server.url || "https://hub.tokonomi.ts.net";
    const expires_at_us = (Date.now() + 15 * 60_000) * 1000;
    return {
      join_token,
      expires_at_us,
      machine_id: req.machine_id ?? null,
      join_command: `tokonomi agent enroll ${hubUrl} ${join_token}`,
    };
  }

  revokeMachine(machineId: string): void {
    const found = this.machines.find((m) => m.machine_id === machineId);
    if (found) {
      found.status = "revoked";
      found.revoked_at = new Date().toISOString();
    }
  }

  getConfig(): HubConfigResponse {
    return {
      config: structuredClone(this.config),
      revision: this.currentRevision(),
      error: this.parseError,
      etag: this.currentEtag(),
      raw_json: this.rawJson,
    };
  }

  updateConfig(
    nextConfig: TokonomiConfig,
    ifMatch: string,
  ): { ok: true; response: HubConfigResponse } | { ok: false; latest: HubConfigResponse } {
    const normalized = ifMatch.trim().replace(/^W\//, "").replace(/^"|"$/g, "");
    if (normalized !== "*" && normalized !== this.currentRevision()) {
      return { ok: false, latest: this.getConfig() };
    }
    this.config = structuredClone(nextConfig);
    this.rawJson = formatConfigJson(nextConfig);
    this.configVersion += 1;
    this.parseError = null;
    this.configUpdatedAt = new Date().toISOString();
    return { ok: true, response: this.getConfig() };
  }

  simulateExternalConfigEdit(): void {
    this.configVersion += 1;
    this.configUpdatedAt = new Date().toISOString();
  }

  simulateBrokenExternalJson(): void {
    this.rawJson =
      '{\n  "hub": {\n    "server": { "url": "https://hub.tokonomi.ts.net" },\n  // trailing comma & comment syntax error\n}';
    this.parseError = "JSON parse error at line 4, column 3: unexpected token '/'";
    this.configVersion += 1;
    this.configUpdatedAt = new Date().toISOString();
  }
}

function buildHighlightedSnippet(content: string, query: string): string {
  const flat = content.replace(/\s+/g, " ").trim();
  if (!query) {
    return flat.length > 160 ? `${flat.slice(0, 160)}…` : flat;
  }
  const idx = flat.toLowerCase().indexOf(query);
  if (idx === -1) {
    return flat.length > 160 ? `${flat.slice(0, 160)}…` : flat;
  }
  const start = Math.max(0, idx - 55);
  const end = Math.min(flat.length, idx + query.length + 85);
  const prefix = start > 0 ? "…" : "";
  const suffix = end < flat.length ? "…" : "";
  const before = flat.slice(start, idx);
  const hit = flat.slice(idx, idx + query.length);
  const after = flat.slice(idx + query.length, end);
  return `${prefix}${before}<mark>${hit}</mark>${after}${suffix}`;
}

export const hubFixture = new HubFixture();

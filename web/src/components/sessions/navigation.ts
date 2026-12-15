import type { SessionFilters, SessionSummary } from "@/api/hub/sessions";
import type { ActivityFilters } from "@/api/hub/types";

export type SessionLocation = {
  returnTo: { pathname: string; search: string };
  scope?: ScopedUsage;
};

export type ScopedUsage = Pick<
  SessionSummary,
  "total_tokens" | "cost_nanodollars" | "unpriced_events" | "event_count"
> & { includesChildren: boolean };

export function scopedUsage(root: SessionSummary, sessionId: string): ScopedUsage | undefined {
  const row =
    root.session_id === sessionId
      ? root
      : root.contributions.find((entry) => entry.session_id === sessionId);
  if (!row) return;
  return {
    total_tokens: row.total_tokens,
    cost_nanodollars: row.cost_nanodollars,
    unpriced_events: row.unpriced_events,
    event_count: row.event_count,
    includesChildren: row === root && root.subagent_count > 0,
  };
}

export function sessionFilters(filters: ActivityFilters, params: URLSearchParams): SessionFilters {
  const start = params.get("bucket_start_us");
  const bucket = start && Number.isSafeInteger(Number(start)) ? Number(start) : undefined;
  const measure = params.get("measure") ?? (bucket != null ? "tokens" : undefined);
  return {
    ...filters,
    q: params.get("q")?.trim() || undefined,
    measure: measure === "cost" || measure === "tokens" ? measure : undefined,
    bucket_start_us: bucket,
  };
}

export function detailUrl(
  params: URLSearchParams,
  source: Pick<SessionSummary, "machine_id" | "tool">,
  sessionId: string,
  turn?: number,
) {
  const query = new URLSearchParams(params);
  query.set("session_tool", source.tool);
  if (turn == null) query.delete("turn");
  else query.set("turn", String(turn));
  return {
    pathname: `/sessions/${encodeURIComponent(source.machine_id)}/${encodeURIComponent(sessionId)}`,
    search: query.toString(),
  };
}

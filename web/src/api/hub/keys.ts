import type { QueryKey } from "@tanstack/react-query";
import type { AttributionGroupBy } from "./generated/AttributionGroupBy";
import type { SessionFilters } from "./sessions";
import type { ActivityFilters } from "./types";
import type { TraceFilters } from "./traces";

function resource<P extends object>(name: string) {
  return (params?: P): QueryKey => (params ? ["hub", name, params] : ["hub", name]);
}

export const hubKeys = {
  all: ["hub"] as const,
  progress: resource<never>("progress"),
  integrations: resource<never>("integrations"),
  integration: resource<{ id: string }>("integration"),
  billing: resource<{ month?: string; time_zone?: string }>("billing"),
  initialScan: resource<never>("initial-scan"),
  overview: resource<ActivityFilters>("overview"),
  attribution: resource<ActivityFilters & { groupBy: AttributionGroupBy }>("attribution"),
  sessions: resource<SessionFilters>("sessions"),
  sessionDetail: resource<{ machineId: string; sessionId: string; tool?: string }>(
    "session-detail",
  ),
  traceSearch: resource<{ query: string } & TraceFilters>("trace-search"),
  traceSession: resource<{ machineId?: string; sessionId?: string; tool?: string }>(
    "trace-session",
  ),
  machines: resource<ActivityFilters>("machines"),
  config: resource<never>("config"),
};

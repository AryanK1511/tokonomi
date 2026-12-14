import type { QueryKey } from "@tanstack/react-query";
import type { AttributionGroupBy } from "./generated/AttributionGroupBy";
import type { SessionFilters } from "./sessions";
import type { TraceFilters } from "./traces";

function resource<P extends object>(name: string) {
  return (params?: P): QueryKey => (params ? ["hub", name, params] : ["hub", name]);
}

export const hubKeys = {
  all: ["hub"] as const,
  integrations: resource<never>("integrations"),
  integration: resource<{ id: string }>("integration"),
  billing: resource<{ month?: string }>("billing"),
  overview: resource<{ range: string; tools: string[] }>("overview"),
  attribution: resource<{ groupBy: AttributionGroupBy; range: string; tools: string[] }>(
    "attribution",
  ),
  sessions: resource<SessionFilters>("sessions"),
  sessionDetail: resource<{ machineId: string; sessionId: string; tool?: string }>(
    "session-detail",
  ),
  traceSearch: resource<{ query: string } & TraceFilters>("trace-search"),
  traceSession: resource<{ machineId?: string; sessionId?: string; tool?: string }>(
    "trace-session",
  ),
  machines: resource<never>("machines"),
  config: resource<never>("config"),
};

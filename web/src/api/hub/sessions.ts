import { useQuery } from "@tanstack/react-query";
import { getMetrics, withFilters } from "./client";
import type { SessionDetailResponse } from "./generated/SessionDetailResponse";
import type { SessionsResponse } from "./generated/SessionsResponse";
import { hubKeys } from "./keys";

export type { SessionDetailResponse } from "./generated/SessionDetailResponse";
export type { SessionStep } from "./generated/SessionStep";
export type { SessionSummary } from "./generated/SessionSummary";
export type { SessionsResponse } from "./generated/SessionsResponse";
export type { SessionTreeNode } from "./generated/SessionTreeNode";

export interface SessionFilters {
  tool?: string;
  machine_id?: string;
  q?: string;
}

export function getSessions(filters: SessionFilters = {}): Promise<SessionsResponse> {
  const qs = withFilters(new URLSearchParams(), { ...filters });
  const suffix = qs.size ? `?${qs}` : "";
  return getMetrics(`/sessions${suffix}`);
}

export function getSessionDetail(
  machineId: string,
  sessionId: string,
  tool?: string,
): Promise<SessionDetailResponse> {
  return getMetrics(
    `/sessions/${encodeURIComponent(machineId)}/${encodeURIComponent(sessionId)}${tool ? `?tool=${encodeURIComponent(tool)}` : ""}`,
  );
}

export function useSessionsQuery(filters: SessionFilters) {
  return useQuery({
    queryKey: hubKeys.sessions(filters),
    queryFn: () => getSessions(filters),
  });
}

export function useSessionDetailQuery(machineId: string, sessionId: string, tool?: string) {
  return useQuery({
    queryKey: hubKeys.sessionDetail({ machineId, sessionId, tool }),
    queryFn: () => getSessionDetail(machineId, sessionId, tool),
    enabled: Boolean(machineId && sessionId),
  });
}

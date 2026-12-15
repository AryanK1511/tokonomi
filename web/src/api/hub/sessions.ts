import { useQuery } from "@tanstack/react-query";
import { activityRefresh, filteredPath, getMetrics } from "./client";
import type { ActivityFilters } from "./types";
import type { SessionDetailResponse } from "./generated/SessionDetailResponse";
import type { SessionsResponse } from "./generated/SessionsResponse";
import { hubKeys } from "./keys";

export type { SessionDetailResponse } from "./generated/SessionDetailResponse";
export type { SessionContribution } from "./generated/SessionContribution";
export type { TranscriptMatch } from "./generated/TranscriptMatch";
export type { SessionStep } from "./generated/SessionStep";
export type { SessionSummary } from "./generated/SessionSummary";
export type { SessionsResponse } from "./generated/SessionsResponse";
export type { SessionTreeNode } from "./generated/SessionTreeNode";

export interface SessionFilters extends ActivityFilters {
  q?: string;
  measure?: "tokens" | "cost";
  bucket_start_us?: number;
}

export function getSessions(filters: SessionFilters = {}): Promise<SessionsResponse> {
  return getMetrics(filteredPath("/sessions", { ...filters }));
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

export function useSessionsQuery(filters: SessionFilters, enabled = true) {
  return useQuery({
    ...activityRefresh(filters),
    queryKey: hubKeys.sessions(filters),
    queryFn: () => getSessions(filters),
    enabled,
  });
}

export function useSessionDetailQuery(machineId: string, sessionId: string, tool?: string) {
  return useQuery({
    queryKey: hubKeys.sessionDetail({ machineId, sessionId, tool }),
    queryFn: () => getSessionDetail(machineId, sessionId, tool),
    enabled: Boolean(machineId && sessionId),
  });
}

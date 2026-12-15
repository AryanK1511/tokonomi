import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { getMetrics, hubFetch, sendJson, withFilters } from "./client";
import type { DeleteTracesRequest } from "./generated/DeleteTracesRequest";
import type { DeleteTracesResponse } from "./generated/DeleteTracesResponse";
import type { TraceSearchResponse } from "./generated/TraceSearchResponse";
import type { TraceSessionResponse } from "./generated/TraceSessionResponse";
import { hubKeys } from "./keys";
import type { MutationCallbacks } from "./mutation";

export type { DeleteTracesRequest } from "./generated/DeleteTracesRequest";
export type { DeleteTracesResponse } from "./generated/DeleteTracesResponse";
export type { TraceSearchHit } from "./generated/TraceSearchHit";
export type { TraceSearchResponse } from "./generated/TraceSearchResponse";
export type { TraceSessionResponse } from "./generated/TraceSessionResponse";
export type { TraceTurn } from "./generated/TraceTurn";

export interface TraceFilters {
  tool?: string;
  machine_id?: string;
  project?: string;
  session_id?: string;
}

export function searchTraces(
  query: string,
  filters: TraceFilters = {},
): Promise<TraceSearchResponse> {
  const qs = withFilters(new URLSearchParams({ q: query }), { ...filters });
  return getMetrics(`/traces/search?${qs}`);
}

export function getTraceSession(
  machineId: string,
  sessionId: string,
  tool?: string,
): Promise<TraceSessionResponse> {
  return hubFetch(
    `/traces/sessions/${encodeURIComponent(machineId)}/${encodeURIComponent(sessionId)}${tool ? `?tool=${encodeURIComponent(tool)}` : ""}`,
  );
}

export function deleteTraces(req: DeleteTracesRequest): Promise<DeleteTracesResponse> {
  return hubFetch("/traces", sendJson("DELETE", req));
}

export function useTraceSearchQuery(query: string, filters: TraceFilters) {
  return useQuery({
    queryKey: hubKeys.traceSearch({ query, ...filters }),
    queryFn: () => searchTraces(query, filters),
  });
}

export function useTraceSessionQuery(
  target: { machineId: string; sessionId: string; tool?: string } | null,
) {
  return useQuery({
    queryKey: hubKeys.traceSession({
      machineId: target?.machineId,
      sessionId: target?.sessionId,
      tool: target?.tool,
    }),
    queryFn: () => getTraceSession(target!.machineId, target!.sessionId, target!.tool),
    enabled: Boolean(target),
  });
}

export function useDeleteTracesMutation(
  callbacks?: MutationCallbacks<DeleteTracesResponse, DeleteTracesRequest>,
) {
  const queryClient = useQueryClient();
  return useMutation({
    ...callbacks,
    mutationFn: deleteTraces,
    onSuccess: (...args) => {
      void queryClient.invalidateQueries({ queryKey: hubKeys.traceSearch() });
      void queryClient.invalidateQueries({ queryKey: hubKeys.traceSession() });
      void queryClient.invalidateQueries({ queryKey: hubKeys.sessions() });
      void queryClient.invalidateQueries({ queryKey: hubKeys.sessionDetail() });
      return callbacks?.onSuccess?.(...args);
    },
  });
}

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { getMetrics, hubFetch, sendJson } from "./client";
import type { CreateJoinTokenRequest } from "./generated/CreateJoinTokenRequest";
import type { CreateJoinTokenResponse } from "./generated/CreateJoinTokenResponse";
import type { MachineSummary } from "./generated/MachineSummary";
import type { MachinesResponse } from "./generated/MachinesResponse";
import { hubKeys } from "./keys";
import type { MutationCallbacks } from "./mutation";

export type { CreateJoinTokenRequest } from "./generated/CreateJoinTokenRequest";
export type { CreateJoinTokenResponse } from "./generated/CreateJoinTokenResponse";
export type { MachineSummary } from "./generated/MachineSummary";

export async function getMachines(): Promise<MachineSummary[]> {
  return (await getMetrics<MachinesResponse>("/machines")).machines;
}

export function createJoinToken(req: CreateJoinTokenRequest): Promise<CreateJoinTokenResponse> {
  return hubFetch("/join-tokens", sendJson("POST", req.machine_id ? req : {}));
}

export async function revokeMachine(machineId: string): Promise<void> {
  await hubFetch<void>(`/machines/${encodeURIComponent(machineId)}`, {
    method: "DELETE",
  });
}

export function useMachinesQuery() {
  return useQuery({
    queryKey: hubKeys.machines(),
    queryFn: getMachines,
  });
}

export function useCreateJoinTokenMutation(
  callbacks?: MutationCallbacks<CreateJoinTokenResponse, string | undefined>,
) {
  return useMutation({
    ...callbacks,
    mutationFn: (machineId?: string) => createJoinToken(machineId ? { machine_id: machineId } : {}),
  });
}

export function useRevokeMachineMutation(callbacks?: MutationCallbacks<void, string>) {
  const queryClient = useQueryClient();
  return useMutation({
    ...callbacks,
    mutationFn: revokeMachine,
    onSuccess: (...args) => {
      void queryClient.invalidateQueries({ queryKey: hubKeys.machines() });
      void queryClient.invalidateQueries({ queryKey: hubKeys.overview() });
      return callbacks?.onSuccess?.(...args);
    },
  });
}

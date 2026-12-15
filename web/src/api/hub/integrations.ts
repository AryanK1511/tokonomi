import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { HttpError } from "../http";
import { hubFetch } from "./client";
import { hubKeys } from "./keys";
import type { IntegrationsResponse } from "./generated/IntegrationsResponse";
import type { IntegrationSettings } from "./generated/IntegrationSettings";
import type { UpdateIntegration } from "./generated/UpdateIntegration";
import type { SavedIntegration } from "./generated/SavedIntegration";
import type { MutationCallbacks } from "./mutation";

export type { IntegrationsResponse, IntegrationSettings, UpdateIntegration, SavedIntegration };
export type { Integration } from "./generated/Integration";
export type { MachineIntegration } from "./generated/MachineIntegration";
export type { IntegrationStatus } from "./generated/IntegrationStatus";
export type { IntegrationError } from "./generated/IntegrationError";
export type { Capability } from "./generated/Capability";
export type { CustomManifest } from "./generated/CustomManifest";
export type { PlanEntry } from "./generated/PlanEntry";

export function getIntegrations() {
  return hubFetch<IntegrationsResponse>("/integrations");
}

export function useIntegrationsQuery() {
  return useQuery({
    queryKey: hubKeys.integrations(),
    queryFn: getIntegrations,
    refetchInterval: 60_000,
  });
}

export function getIntegration(id: string) {
  return hubFetch<IntegrationSettings>(`/integrations/${encodeURIComponent(id)}`);
}

export function useIntegrationQuery(id: string) {
  return useQuery({
    queryKey: hubKeys.integration({ id }),
    queryFn: () => getIntegration(id),
    enabled: !!id,
  });
}

interface SaveIntegration {
  id: string;
  revision: string;
  settings: Pick<UpdateIntegration, "enabled"> & Partial<Omit<UpdateIntegration, "enabled">>;
}

export function saveIntegration({ id, revision, settings }: SaveIntegration) {
  return hubFetch<SavedIntegration>(`/integrations/${encodeURIComponent(id)}`, {
    method: "PUT",
    headers: { "If-Match": `"${revision}"`, "Content-Type": "application/json" },
    body: JSON.stringify(settings),
  });
}

export function useSaveIntegrationMutation(
  callbacks?: MutationCallbacks<SavedIntegration, SaveIntegration>,
) {
  const client = useQueryClient();
  function refresh(id: string) {
    return Promise.all(
      [hubKeys.integrations(), hubKeys.integration({ id }), hubKeys.config()].map((queryKey) =>
        client.invalidateQueries({ queryKey }),
      ),
    );
  }
  return useMutation({
    mutationFn: saveIntegration,
    onSuccess: async (...args) => {
      await refresh(args[1].id);
      return callbacks?.onSuccess?.(...args);
    },
    onError: async (...args) => {
      const [error, variables] = args;
      if (error instanceof HttpError && (error.status === 409 || error.status === 428))
        await refresh(variables.id);
      return callbacks?.onError?.(...args);
    },
  });
}

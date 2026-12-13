import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { HttpError } from "../http";
import { hubKeys } from "./keys";
import type { MutationCallbacks } from "./mutation";
import type { ToolId } from "./types";

// shortcut: hand-written because the hub serves config.json as untyped JSON; generate once the hub returns a typed config DTO.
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

interface ConfigPayload {
  config: TokonomiConfig;
  revision: string | null;
  error: string | null;
}

export class ConfigConflictError extends HttpError {
  readonly latest: HubConfigResponse | null;

  constructor(message: string, latest: HubConfigResponse | null) {
    super(409, message, latest);
    this.name = "ConfigConflictError";
    this.latest = latest;
  }
}

function normalizeConfigResponse(
  payload: ConfigPayload,
  headerEtag: string | null,
): HubConfigResponse {
  const etag = headerEtag ?? (payload.revision ? `"${payload.revision}"` : "");
  return {
    config: payload.config,
    revision: payload.revision,
    error: payload.error,
    etag,
    raw_json: JSON.stringify(payload.config, null, 2),
  };
}

export async function getConfig(): Promise<HubConfigResponse> {
  const response = await fetch("/api/v1/config", {
    headers: { Accept: "application/json" },
  });
  if (!response.ok) {
    throw new HttpError(
      response.status,
      `Failed to load config (${response.status})`,
    );
  }
  const data = (await response.json()) as ConfigPayload;
  return normalizeConfigResponse(data, response.headers.get("etag"));
}

export async function saveConfig(
  config: TokonomiConfig,
  ifMatch: string,
): Promise<HubConfigResponse> {
  const response = await fetch("/api/v1/config", {
    method: "PUT",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      "If-Match": ifMatch,
    },
    body: JSON.stringify(config, null, 2),
  });

  if (response.status === 409) {
    let latest: HubConfigResponse | null = null;
    try {
      const payload = (await response.json()) as Partial<ConfigPayload>;
      if (payload && payload.config) {
        latest = normalizeConfigResponse(
          {
            config: payload.config,
            revision: payload.revision ?? null,
            error: payload.error ?? null,
          },
          response.headers.get("etag"),
        );
      }
    } catch {
      latest = null;
    }
    throw new ConfigConflictError(
      "config.json was modified externally (409 Conflict)",
      latest,
    );
  }

  if (!response.ok) {
    const text = await response.text().catch(() => "");
    throw new HttpError(
      response.status,
      text || `Failed to save config (${response.status})`,
    );
  }

  const data = (await response.json()) as { revision: string };
  return normalizeConfigResponse(
    { config, revision: data.revision, error: null },
    response.headers.get("etag"),
  );
}

export function useConfigQuery() {
  return useQuery({
    queryKey: hubKeys.config(),
    queryFn: getConfig,
  });
}

export interface SaveConfigVariables {
  nextConfig: TokonomiConfig;
  etag: string;
}

export function useSaveConfigMutation(
  callbacks?: MutationCallbacks<HubConfigResponse, SaveConfigVariables>,
) {
  const queryClient = useQueryClient();
  return useMutation({
    ...callbacks,
    mutationFn: ({ nextConfig, etag }: SaveConfigVariables) =>
      saveConfig(nextConfig, etag),
    onSuccess: (...args) => {
      queryClient.setQueryData(hubKeys.config(), args[0]);
      void queryClient.invalidateQueries({ queryKey: hubKeys.overview() });
      return callbacks?.onSuccess?.(...args);
    },
  });
}

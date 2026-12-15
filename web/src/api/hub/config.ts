import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import json from "core-js-pure/es/json";
import { decimalAmount, parseAmount } from "@/lib/amounts";
import { parseExactJson, stringifyExactJson } from "../exact-json";
import { HttpError } from "../http";
import type { RateCard } from "./generated/RateCard";
export type { RateCard };
export type { ModelRates } from "./generated/ModelRates";
export type { TierMode } from "./generated/TierMode";
import { hubKeys } from "./keys";
import type { MutationCallbacks } from "./mutation";
import type { ToolId } from "./types";

// The Hub exposes the original config.json document, including omitted defaults.
export interface HubSubscription {
  id: string;
  provider: string;
  plan: string;
  price_usd?: string;
  period?: "monthly" | "annual";
  include_in_roi?: boolean;
}

export interface UsageMapping {
  tool?: ToolId;
  provider?: string;
  machine_id?: string;
  subscription_id?: string;
  api?: true;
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

export interface CapturePolicy extends Omit<HubLoggingOverride, "tools"> {
  trace_retention_days?: number | bigint | null;
}

export interface WatcherSettings {
  debounce_ms?: number | bigint;
  rescan_interval_secs?: number | bigint;
  wake_jump_threshold_secs?: number | bigint;
}

export interface HubSettings {
  local_collection?: boolean;
  server: {
    url: string;
  };
  logging: {
    traces: boolean;
    tools?: ToolId[];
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
  db_path?: string | null;
  watcher?: WatcherSettings;
  capture?: CapturePolicy;
  sync?: { usage?: boolean; traces?: boolean };
  subscriptions: HubSubscription[];
  usage_mappings?: UsageMapping[];
  reporting_time_zone?: string | null;
  model_aliases?: Record<string, string>;
  pricing_overrides?: Record<string, RateCard>;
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

export function parseConfigJson(text: string): TokonomiConfig {
  const value = parseExactJson(text);
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new SyntaxError("Expected a settings object");
  }
  const draft = value as TokonomiConfig;
  if (draft.hub?.local_collection !== undefined && typeof draft.hub.local_collection !== "boolean")
    throw new SyntaxError("hub.local_collection must be a boolean");
  const days = draft.capture?.trace_retention_days;
  if (days != null && ((typeof days !== "number" && typeof days !== "bigint") || days <= 0))
    throw new SyntaxError("capture.trace_retention_days must be a positive integer or null");
  for (const section of ["watcher", "capture", "sync"] as const) {
    const part = draft[section];
    if (part !== undefined && (part === null || Array.isArray(part) || typeof part !== "object"))
      throw new SyntaxError(`Expected an object for ${section}`);
  }
  for (const list of [
    draft.capture?.exclude_projects,
    draft.capture?.exclude_trace_projects,
    draft.capture?.redaction?.extra_patterns,
  ]) {
    if (list !== undefined && (!Array.isArray(list) || list.some((v) => typeof v !== "string")))
      throw new SyntaxError("Capture exclusions and redaction patterns must be lists of strings");
  }
  if (draft.subscriptions !== undefined) {
    if (!Array.isArray(draft.subscriptions))
      throw new SyntaxError("Expected a subscriptions array");
    // Reject quoted overrides in the raw editor before they can become form inputs.
    const originals = JSON.parse(text).subscriptions;
    draft.subscriptions.forEach((entry, i) => {
      if (
        typeof entry?.id !== "string" ||
        typeof entry.provider !== "string" ||
        typeof entry.plan !== "string"
      ) {
        throw new SyntaxError("Expected a subscription ID, provider and plan");
      }
      if (
        entry.price_usd !== undefined &&
        (typeof originals[i].price_usd !== "number" || parseAmount(String(entry.price_usd)) == null)
      ) {
        throw new SyntaxError(
          "Use a non-negative USD number with up to nine decimal places and no exponent",
        );
      }
    });
  }
  return draft;
}

export function formatConfigJson(config: TokonomiConfig): string {
  if (!Array.isArray(config.subscriptions)) return stringifyExactJson(config);
  const subscriptions = config.subscriptions.map((entry) => {
    if (entry?.price_usd == null) return entry;
    const amount = parseAmount(String(entry.price_usd));
    if (amount === null) throw new SyntaxError("Invalid price_usd");
    return { ...entry, price_usd: json.rawJSON(decimalAmount(amount)) };
  });
  return stringifyExactJson({ ...config, subscriptions });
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
    raw_json: formatConfigJson(payload.config),
  };
}

export async function getConfig(): Promise<HubConfigResponse> {
  const response = await fetch("/api/v1/config", {
    headers: { Accept: "application/json" },
  });
  if (!response.ok) {
    throw new HttpError(response.status, `Failed to load config (${response.status})`);
  }
  const data = parseExactJson(await response.text()) as ConfigPayload;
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
    body: formatConfigJson(config),
  });

  if (response.status === 409) {
    let latest: HubConfigResponse | null = null;
    try {
      const payload = parseExactJson(await response.text()) as Partial<ConfigPayload>;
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
    throw new ConfigConflictError("config.json was modified externally (409 Conflict)", latest);
  }

  if (!response.ok) {
    const body = await response.json().catch(() => null);
    throw new HttpError(
      response.status,
      typeof body?.error === "string" ? body.error : `Failed to save config (${response.status})`,
      body,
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
    mutationFn: ({ nextConfig, etag }: SaveConfigVariables) => saveConfig(nextConfig, etag),
    onSuccess: async (...args) => {
      // A sparse PUT preserves Agent-owned fields on disk but returns only a revision.
      await queryClient.invalidateQueries({ queryKey: hubKeys.config() });
      for (const key of [
        hubKeys.overview,
        hubKeys.attribution,
        hubKeys.integrations,
        hubKeys.integration,
        hubKeys.billing,
        hubKeys.sessions,
        hubKeys.sessionDetail,
        hubKeys.machines,
      ]) {
        void queryClient.invalidateQueries({ queryKey: key() });
      }
      return callbacks?.onSuccess?.(...args);
    },
  });
}

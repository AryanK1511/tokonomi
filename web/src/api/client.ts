import type {
  AttributionGroupBy,
  AttributionResponse,
  CreateJoinTokenRequest,
  CreateJoinTokenResponse,
  DeleteTracesRequest,
  DeleteTracesResponse,
  TokonomiConfig,
  HubConfigResponse,
  MachineSummary,
  OverviewResponse,
  SessionDetailResponse,
  SessionsResponse,
  TraceSearchResponse,
  TraceSessionResponse,
} from "./types";
import { demoHubStore } from "./demo-data";

export class HttpError extends Error {
  readonly status: number;
  readonly body: unknown;

  constructor(status: number, message: string, body?: unknown) {
    super(message);
    this.name = "HttpError";
    this.status = status;
    this.body = body;
  }
}

export class ConfigConflictError extends HttpError {
  readonly latest: HubConfigResponse | null;

  constructor(message: string, latest: HubConfigResponse | null) {
    super(409, message, latest);
    this.name = "ConfigConflictError";
    this.latest = latest;
  }
}

const DEMO_STORAGE_KEY = "tokonomi-demo-mode";

let demoModeOverride: boolean | null = null;

export function isDemoMode(): boolean {
  if (demoModeOverride !== null) {
    return demoModeOverride;
  }
  if (typeof window !== "undefined") {
    const params = new URLSearchParams(window.location.search);
    if (params.get("demo") === "1") return true;
    if (params.get("demo") === "0") return false;
    if (typeof window.localStorage?.getItem === "function") {
      const stored = window.localStorage.getItem(DEMO_STORAGE_KEY);
      if (stored === "true") return true;
      if (stored === "false") return false;
    }
  }
  return false;
}

export function setDemoMode(enabled: boolean): void {
  demoModeOverride = enabled;
  if (
    typeof window !== "undefined" &&
    typeof window.localStorage?.setItem === "function"
  ) {
    window.localStorage.setItem(DEMO_STORAGE_KEY, String(enabled));
  }
}

async function fetchJson<T>(url: string, init?: RequestInit): Promise<T> {
  const response = await fetch(url, {
    ...init,
    headers: {
      Accept: "application/json",
      ...init?.headers,
    },
  });

  if (!response.ok) {
    let body: unknown = null;
    try {
      body = await response.json();
    } catch {
      body = await response.text().catch(() => null);
    }
    throw new HttpError(
      response.status,
      `Request to ${url} failed with status ${response.status}`,
      body,
    );
  }

  if (response.status === 204) {
    return undefined as T;
  }

  return (await response.json()) as T;
}

function normalizeConfigResponse(
  payload: { config: TokonomiConfig; revision: string | null; error: string | null },
  headerEtag: string | null,
): HubConfigResponse {
  const etag =
    headerEtag ?? (payload.revision ? `"${payload.revision}"` : "");
  return {
    config: payload.config,
    revision: payload.revision,
    error: payload.error,
    etag,
    raw_json: JSON.stringify(payload.config, null, 2),
  };
}

export const hubApi = {
  async getOverview(range = "30d"): Promise<OverviewResponse> {
    if (isDemoMode()) {
      return demoHubStore.getOverview(range);
    }
    const qs = new URLSearchParams({ range });
    return fetchJson<OverviewResponse>(`/api/v1/overview?${qs.toString()}`);
  },

  async getAttribution(
    groupBy: AttributionGroupBy,
    range = "30d",
    filters?: { tool?: string; machine_id?: string },
  ): Promise<AttributionResponse> {
    if (isDemoMode()) {
      return demoHubStore.getAttribution(groupBy, range);
    }
    const qs = new URLSearchParams({ by: groupBy, range });
    if (filters?.tool && filters.tool !== "all") qs.set("tool", filters.tool);
    if (filters?.machine_id && filters.machine_id !== "all") {
      qs.set("machine_id", filters.machine_id);
    }
    return fetchJson<AttributionResponse>(`/api/v1/attribution?${qs.toString()}`);
  },

  async getSessions(filters?: {
    tool?: string;
    machine_id?: string;
    q?: string;
  }): Promise<SessionsResponse> {
    if (isDemoMode()) {
      const sessions = demoHubStore.getSessions(filters);
      return { sessions, total: sessions.length };
    }
    const qs = new URLSearchParams();
    if (filters?.tool && filters.tool !== "all") qs.set("tool", filters.tool);
    if (filters?.machine_id && filters.machine_id !== "all") {
      qs.set("machine_id", filters.machine_id);
    }
    if (filters?.q) qs.set("q", filters.q);
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    return fetchJson<SessionsResponse>(`/api/v1/sessions${suffix}`);
  },

  async getSessionDetail(
    machineId: string,
    sessionId: string,
  ): Promise<SessionDetailResponse> {
    if (isDemoMode()) {
      const detail = demoHubStore.getSessionDetail(machineId, sessionId);
      if (!detail) {
        throw new HttpError(404, "Session not found");
      }
      return detail;
    }
    return fetchJson<SessionDetailResponse>(
      `/api/v1/sessions/${encodeURIComponent(machineId)}/${encodeURIComponent(sessionId)}`,
    );
  },

  async searchTraces(
    query: string,
    filters?: {
      tool?: string;
      machine_id?: string;
      project?: string;
      session_id?: string;
    },
  ): Promise<TraceSearchResponse> {
    if (isDemoMode()) {
      return demoHubStore.searchTraces(query, filters);
    }
    const qs = new URLSearchParams({ q: query });
    if (filters?.tool && filters.tool !== "all") qs.set("tool", filters.tool);
    if (filters?.machine_id && filters.machine_id !== "all") {
      qs.set("machine_id", filters.machine_id);
    }
    if (filters?.project) qs.set("project", filters.project);
    if (filters?.session_id) qs.set("session_id", filters.session_id);
    return fetchJson<TraceSearchResponse>(`/api/v1/traces/search?${qs.toString()}`);
  },

  async getTraceSession(
    machineId: string,
    sessionId: string,
  ): Promise<TraceSessionResponse> {
    if (isDemoMode()) {
      const trace = demoHubStore.getTraceSession(machineId, sessionId);
      if (!trace) {
        throw new HttpError(404, "Trace transcript not found");
      }
      return trace;
    }
    return fetchJson<TraceSessionResponse>(
      `/api/v1/traces/sessions/${encodeURIComponent(machineId)}/${encodeURIComponent(sessionId)}`,
    );
  },

  async deleteTraces(req: DeleteTracesRequest): Promise<DeleteTracesResponse> {
    if (isDemoMode()) {
      return demoHubStore.deleteTraces(req);
    }
    return fetchJson<DeleteTracesResponse>("/api/v1/traces", {
      method: "DELETE",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(req),
    });
  },

  async getMachines(): Promise<MachineSummary[]> {
    if (isDemoMode()) {
      return [...demoHubStore.machines];
    }
    const data = await fetchJson<{ machines: MachineSummary[] } | MachineSummary[]>(
      "/api/v1/machines",
    );
    return Array.isArray(data) ? data : data.machines;
  },

  async createJoinToken(
    req: CreateJoinTokenRequest,
  ): Promise<CreateJoinTokenResponse> {
    if (isDemoMode()) {
      return demoHubStore.createJoinToken(req);
    }
    const body = req.machine_id ? { machine_id: req.machine_id } : {};
    return fetchJson<CreateJoinTokenResponse>("/api/v1/join-tokens", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
  },

  async revokeMachine(machineId: string): Promise<void> {
    if (isDemoMode()) {
      demoHubStore.revokeMachine(machineId);
      return;
    }
    await fetchJson<void>(`/api/v1/machines/${encodeURIComponent(machineId)}`, {
      method: "DELETE",
    });
  },

  async getConfig(): Promise<HubConfigResponse> {
    if (isDemoMode()) {
      return demoHubStore.getConfig();
    }
    const response = await fetch("/api/v1/config", {
      headers: { Accept: "application/json" },
    });
    if (!response.ok) {
      throw new HttpError(
        response.status,
        `Failed to load config (${response.status})`,
      );
    }
    const data = (await response.json()) as {
      config: TokonomiConfig;
      revision: string | null;
      error: string | null;
    };
    return normalizeConfigResponse(data, response.headers.get("etag"));
  },

  async saveConfig(
    config: TokonomiConfig,
    ifMatch: string,
  ): Promise<HubConfigResponse> {
    if (isDemoMode()) {
      const result = demoHubStore.updateConfig(config, ifMatch);
      if (!result.ok) {
        throw new ConfigConflictError(
          "config.json was modified externally (ETag mismatch)",
          result.latest,
        );
      }
      return result.response;
    }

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
        const payload = (await response.json()) as Partial<{
          config: TokonomiConfig;
          revision: string | null;
          error: string | null;
        }>;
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
    const headerEtag = response.headers.get("etag");
    return normalizeConfigResponse(
      { config, revision: data.revision, error: null },
      headerEtag,
    );
  },
};

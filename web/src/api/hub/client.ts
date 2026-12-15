import { parseMetricsJson } from "../exact-json";
import { fetchJson } from "../http";
import type { ActivityFilters } from "./types";

export function hubFetch<T>(
  path: string,
  init?: RequestInit,
  decode?: (text: string) => unknown,
): Promise<T> {
  return fetchJson<T>(`/api/v1${path}`, init, decode);
}

export function getMetrics<T>(path: string): Promise<T> {
  return hubFetch<T>(path, undefined, parseMetricsJson);
}

export function sendJson(method: string, body: unknown): RequestInit {
  return {
    method,
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  };
}

// Rolling windows can lose old events even while the Hub is idle.
export function activityRefresh({ range }: ActivityFilters) {
  return range && range !== "all" ? { staleTime: 0, refetchInterval: 60_000 } : {};
}

export function withFilters(
  qs: URLSearchParams,
  filters: Record<string, string | string[] | number | undefined>,
): URLSearchParams {
  for (const [key, value] of Object.entries(filters)) {
    if (value == null || value === "" || (value === "all" && key === "machine_id")) continue;
    for (const item of Array.isArray(value) ? value : [value]) {
      qs.append(key, String(item));
    }
  }
  return qs;
}

export function filteredPath(
  path: string,
  filters: Record<string, string | string[] | number | undefined>,
) {
  const params = withFilters(new URLSearchParams(), filters);
  return params.size ? path + "?" + params : path;
}

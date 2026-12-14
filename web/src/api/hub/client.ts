import { parseMetricsJson } from "../exact-json";
import { fetchJson } from "../http";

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

export function withFilters(
  qs: URLSearchParams,
  filters: Record<string, string | undefined>,
): URLSearchParams {
  for (const [key, value] of Object.entries(filters)) {
    if (!value || (value === "all" && key === "machine_id")) continue;
    qs.set(key, value);
  }
  return qs;
}

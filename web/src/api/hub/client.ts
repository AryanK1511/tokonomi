import { fetchJson } from "../http";

const SCOPE_KEYS = new Set(["tool", "machine_id"]);

export function hubFetch<T>(path: string, init?: RequestInit): Promise<T> {
  return fetchJson<T>(`/api/v1${path}`, init);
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
    if (!value || (value === "all" && SCOPE_KEYS.has(key))) continue;
    qs.set(key, value);
  }
  return qs;
}

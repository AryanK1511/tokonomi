import { parseExactJson } from "../exact-json";
import { fetchJson, HttpError } from "../http";
import type { ActivityFilters } from "./types";

export const signedOut = "tokonomi:signed-out";
export const checkAccess = "tokonomi:check-access";

export function hubRequest(init?: RequestInit): RequestInit | undefined {
  if (!init?.method || init.method === "GET") return init;
  return { ...init, headers: { ...init.headers, "X-Tokonomi-Request": "1" } };
}

export async function hubFetch<T>(
  path: string,
  init?: RequestInit,
  decode?: (text: string) => unknown,
): Promise<T> {
  try {
    return await fetchJson<T>(`/api/v1${path}`, hubRequest(init), decode);
  } catch (error) {
    if (
      error instanceof HttpError &&
      error.status === 401 &&
      path !== "/auth/login" &&
      path !== "/auth/setup"
    ) {
      window.dispatchEvent(new Event(signedOut));
    }
    throw error;
  }
}

export function getMetrics<T>(path: string): Promise<T> {
  return hubFetch<T>(path, undefined, parseExactJson);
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

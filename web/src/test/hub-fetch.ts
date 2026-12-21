import { stringifyExactJson } from "@/api/exact-json";
import { formatConfigJson, parseConfigJson } from "@/api/hub/config";
import { hubFixture as f } from "./hub-fixture";

type Handler = (
  match: RegExpMatchArray,
  query: URLSearchParams,
  init: RequestInit | undefined,
) => Response;

function json(body: unknown, status = 200, headers: Record<string, string> = {}): Response {
  return new Response(stringifyExactJson(body), {
    status,
    headers: { "Content-Type": "application/json", ...headers },
  });
}

function orNotFound(body: unknown): Response {
  return body ? json(body) : json({ error: "not found" }, 404);
}

function configResponse(status: number) {
  const { config, revision, error } = f.getConfig();
  const body =
    '{"config":' +
    formatConfigJson(config) +
    ',"revision":' +
    JSON.stringify(revision) +
    ',"error":' +
    JSON.stringify(error) +
    "}";
  return new Response(body, {
    status,
    headers: { "Content-Type": "application/json", ETag: f.currentEtag() },
  });
}

function opt(query: URLSearchParams, key: string): string | undefined {
  return query.get(key) ?? undefined;
}

const routes: Array<[method: string, path: RegExp, handler: Handler]> = [
  [
    "GET",
    /^\/api\/v1\/auth\/status$/,
    () =>
      f.auth.statusError ? json({ error: "Unavailable" }, 503) : json({ status: f.auth.status }),
  ],
  [
    "POST",
    /^\/api\/v1\/auth\/setup$/,
    () => {
      if (f.auth.setupStatus === 409) f.auth.status = "signed_out";
      if (f.auth.setupStatus !== 201) return json({ error: "Setup failed" }, f.auth.setupStatus);
      f.auth.status = "signed_in";
      return json(f.auth.account, 201);
    },
  ],
  [
    "POST",
    /^\/api\/v1\/auth\/login$/,
    () => {
      if (f.auth.loginStatus === 429) return json({ error: "Too many requests" }, 429);
      if (f.auth.loginStatus !== 200) return json({ error: "Invalid credentials" }, 401);
      f.auth.status = "signed_in";
      return json(f.auth.account);
    },
  ],
  [
    "POST",
    /^\/api\/v1\/auth\/logout$/,
    () => {
      f.auth.status = "signed_out";
      return new Response(null, { status: 204 });
    },
  ],
  ["GET", /^\/api\/v1\/auth\/account$/, () => json(f.auth.account)],
  [
    "PATCH",
    /^\/api\/v1\/auth\/account$/,
    (_, __, init) => {
      const edit = JSON.parse(String(init?.body));
      if ((edit.email || edit.password) && edit.current_password !== "Original1") {
        return json({ error: "Incorrect current password" }, 403);
      }
      if (edit.name) f.auth.account.name = edit.name;
      if (edit.email) f.auth.account.email = edit.email;
      if (edit.password) f.auth.status = "signed_out";
      return json(f.auth.account);
    },
  ],
  ["GET", /^\/api\/v1\/auth\/sessions$/, () => json({ sessions: f.auth.sessions })],
  [
    "DELETE",
    /^\/api\/v1\/auth\/sessions\/([^/]+)$/,
    ([, id]) => {
      f.auth.sessions = f.auth.sessions.filter((session) =>
        id === "others" ? session.current : session.id !== id,
      );
      return new Response(null, { status: 204 });
    },
  ],
  ["GET", /^\/api\/v1\/progress$/, () => json(f.getProgress())],
  ["GET", /^\/api\/v1\/integrations$/, () => json(f.getIntegrations())],
  ["GET", /^\/api\/v1\/integrations\/([^/]+)$/, (m) => orNotFound(f.getIntegration(m[1]))],
  [
    "PUT",
    /^\/api\/v1\/integrations\/([^/]+)$/,
    (m, _, init) => {
      const { status, ...body } = f.saveIntegration(
        m[1],
        JSON.parse(String(init?.body)),
        new Headers(init?.headers).get("If-Match") ?? "",
      );
      return json(body, status);
    },
  ],
  [
    "GET",
    /^\/api\/v1\/plan-usage$/,
    () => json(f.getPlanUsage()),
  ],
  ["POST", /^\/api\/v1\/plan-usage\/claude$/, () => json(true)],
  ["POST", /^\/api\/v1\/plan-usage\/claude\/refresh$/, () => json(f.refreshClaude())],
  [
    "GET",
    /^\/api\/v1\/overview$/,
    (_, q) => json(f.getOverview(opt(q, "range"), q.getAll("tool"))),
  ],
  [
    "GET",
    /^\/api\/v1\/attribution$/,
    (_, q) =>
      json(
        f.getAttribution(
          q.get("by") as Parameters<typeof f.getAttribution>[0],
          opt(q, "range"),
          q.getAll("tool"),
        ),
      ),
  ],
  [
    "GET",
    /^\/api\/v1\/sessions$/,
    (_, q) => {
      const sessions = f.getSessions(q);
      return json({ sessions, total: sessions.length, matches_truncated: f.matchesTruncated });
    },
  ],
  [
    "GET",
    /^\/api\/v1\/sessions\/([^/]+)\/([^/]+)$/,
    (m, q) => orNotFound(f.getSessionDetail(m[1], m[2], opt(q, "tool"))),
  ],
  [
    "GET",
    /^\/api\/v1\/traces\/sessions\/([^/]+)\/([^/]+)$/,
    (m, q) => orNotFound(f.getTraceSession(m[1], m[2], opt(q, "tool"))),
  ],
  [
    "DELETE",
    /^\/api\/v1\/traces$/,
    (_, __, init) => json(f.deleteTraces(JSON.parse(String(init?.body)))),
  ],
  ["GET", /^\/api\/v1\/machines$/, () => json({ machines: [...f.machines] })],
  [
    "POST",
    /^\/api\/v1\/join-tokens$/,
    (_, __, init) => json(f.createJoinToken(JSON.parse(String(init?.body))), 201),
  ],
  [
    "DELETE",
    /^\/api\/v1\/machines\/([^/]+)$/,
    (m) => {
      f.revokeMachine(m[1]);
      return new Response(null, { status: 204 });
    },
  ],
  ["GET", /^\/api\/v1\/config$/, () => configResponse(200)],
  [
    "PUT",
    /^\/api\/v1\/config$/,
    (_, __, init) => {
      const ifMatch = new Headers(init?.headers).get("If-Match") ?? "";
      const config = parseConfigJson(String(init?.body));
      const url = config.hub?.server?.url;
      if (url && !/^https?:\/\//.test(url)) {
        return json({ error: "hub.server.url: scheme must be http or https" }, 400);
      }
      const result = f.updateConfig(config, ifMatch);
      if (!result.ok) return configResponse(409);
      return json({ revision: result.response.revision }, 200, { ETag: result.response.etag });
    },
  ],
];

export async function hubFetchMock(
  input: RequestInfo | URL,
  init?: RequestInit,
): Promise<Response> {
  const url = new URL(String(input), "http://hub.test");
  const method = init?.method ?? "GET";
  for (const [routeMethod, path, handler] of routes) {
    const match = url.pathname.match(path);
    if (match && routeMethod === method) {
      return handler(match.map(decodeURIComponent) as RegExpMatchArray, url.searchParams, init);
    }
  }
  return json({ error: `no fixture route for ${method} ${url.pathname}` }, 404);
}

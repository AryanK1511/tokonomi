import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ConfigConflictError, getConfig, parseConfigJson, saveConfig } from "@/api/hub/config";
import { createJoinToken, revokeMachine } from "@/api/hub/machines";
import { deleteTraces } from "@/api/hub/traces";
import { getOverview } from "@/api/hub/overview";
import { hubFixture } from "./hub-fixture";

describe("hub API HTTP contract", () => {
  const originalFetch = globalThis.fetch;

  beforeEach(() => {
    hubFixture.reset();
  });

  afterEach(() => {
    globalThis.fetch = originalFetch;
    vi.restoreAllMocks();
  });

  it.each(["Bad input", { error: "Bad input" }])("preserves the error body %j", async (body) => {
    const text = typeof body === "string" ? body : JSON.stringify(body);
    globalThis.fetch = vi.fn().mockResolvedValue(new Response(text, { status: 400 }));

    await expect(createJoinToken({})).rejects.toMatchObject({ status: 400, body });
  });

  it("loads GET /api/v1/config with ETag and saves PUT /api/v1/config with If-Match", async () => {
    const sample = hubFixture.getConfig();
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            config: sample.config,
            revision: "rev-1",
            error: null,
          }),
          {
            status: 200,
            headers: {
              "Content-Type": "application/json",
              ETag: '"rev-1"',
            },
          },
        ),
      )
      .mockResolvedValueOnce(
        new Response(JSON.stringify({ revision: "rev-2" }), {
          status: 200,
          headers: {
            "Content-Type": "application/json",
            ETag: '"rev-2"',
          },
        }),
      );
    globalThis.fetch = fetchMock;

    const loaded = await getConfig();
    expect(loaded.revision).toBe("rev-1");
    expect(loaded.etag).toBe('"rev-1"');
    expect(loaded.error).toBeNull();

    const saved = await saveConfig(loaded.config, loaded.etag);
    expect(saved.revision).toBe("rev-2");
    expect(saved.etag).toBe('"rev-2"');
    expect(fetchMock).toHaveBeenNthCalledWith(
      2,
      "/api/v1/config",
      expect.objectContaining({
        method: "PUT",
        headers: expect.objectContaining({
          "If-Match": '"rev-1"',
          "Content-Type": "application/json",
        }),
      }),
    );
  });

  it("keeps large integer amounts and arbitrary tool IDs distinct from config fields", async () => {
    const wire = `{"burn_series":[{"by_tool_nanodollars":{"price_usd":7,"constructor":18446744073709551615},"total_nanodollars":18446744073709551615}]}`;
    globalThis.fetch = vi.fn().mockResolvedValue(new Response(wire, { status: 200 }));
    const [point] = (await getOverview()).burn_series;
    expect(point.by_tool_nanodollars).toEqual({
      price_usd: 7,
      constructor: 18_446_744_073_709_551_615n,
    });
    expect(point.total_nanodollars).toBe(18_446_744_073_709_551_615n);
  });

  // Covers: R-VIEW-7 R-VIEW-18 R-STYLE-3
  it("preserves exact prices and large counts through editing and a stale save", async () => {
    const payload = `{
      "config": {
        "subscriptions":[{"id":"one","provider":"openai","plan":"plus","price_usd":0.000000001}],
        "watcher":{"debounce_ms":9007199254740993},
        "pricing_overrides":{"m":{"base":{"input_micro_per_mtok":18446744073709551615,
          "output_micro_per_mtok":0,"thinking_micro_per_mtok":0,"cache_read_micro_per_mtok":0,
          "cache_write_5m_micro_per_mtok":0,"cache_write_1h_micro_per_mtok":0}}},
        "model_aliases":{"__proto__":"m","isLosslessNumber":"m"}
      },
      "revision":"first","error":null
    }`;
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(new Response(payload))
      .mockResolvedValueOnce(new Response(payload.replace("first", "next"), { status: 409 }))
      .mockResolvedValueOnce(new Response('{"revision":"saved"}'));
    globalThis.fetch = fetchMock;
    const { config, etag } = await getConfig();
    expect(config.subscriptions[0].price_usd).toBe("0.000000001");
    expect(config.watcher?.debounce_ms).toBe(9007199254740993n);
    const draft = structuredClone(config);
    draft.subscriptions[0].price_usd = "18446744073.709551615";
    await expect(saveConfig(draft, etag)).rejects.toMatchObject({
      latest: {
        revision: "next",
        raw_json: expect.stringContaining('"price_usd": 0.000000001'),
      },
    });
    const saved = await saveConfig(draft, '"next"');
    expect(saved.raw_json).toContain('"price_usd": 18446744073.709551615');
    expect(saved.raw_json).toContain('"input_micro_per_mtok": 18446744073709551615');
    expect(saved.raw_json).toContain('"debounce_ms": 9007199254740993');
    expect(saved.raw_json).toContain('"__proto__": "m"');
    expect(saved.raw_json).toContain('"isLosslessNumber": "m"');
    expect(fetchMock.mock.calls[2][1].body).toBe(saved.raw_json);
  });

  it.each(['"25"', "-1", "1e-9", "0.0000000001", "18446744073.709551616"])(
    "does not coerce an invalid raw monthly price %s into a valid override",
    (price) => {
      const text = `{"subscriptions":[{"id":"one","provider":"openai","plan":"plus","price_usd":${price}}]}`;
      expect(() => parseConfigJson(text)).toThrow(/non-negative USD/);
    },
  );

  // Covers: R-VIEW-7 R-PAY-4
  it.each([
    { usage_mappings: [null] },
    { usage_mappings: [{ tool: {}, api: true }] },
    { usage_mappings: [{ provider: "", api: true }] },
    { usage_mappings: [{ tool: "codex", subscription_id: {} }] },
    { usage_mappings: [{ provider: "openai", subscription_id: "missing" }] },
    { usage_mappings: [{ api: true }] },
    { hub: { logging: { tools: {} } } },
    { hub: { machines: { remote: null } } },
    { hub: { machines: { remote: { hostname: {} } } } },
    { hub: { machines: { remote: { logging: { exclude_projects: [{}] } } } } },
    { hub: { logging: { redaction: { extra_patterns: "bad" } } } },
    { model_aliases: { alias: {} } },
    { pricing_overrides: { model: null } },
  ])("rejects a raw value the settings forms cannot display safely: %j", (invalid) => {
    expect(() => parseConfigJson(JSON.stringify(invalid))).toThrow(SyntaxError);
  });

  it("surfaces 409 ConfigConflictError on stale If-Match", async () => {
    const remoteLatest = hubFixture.getConfig();
    const fetchMock = vi.fn().mockResolvedValue(new Response(null, { status: 409 }));
    globalThis.fetch = fetchMock;

    await expect(saveConfig(remoteLatest.config, '"stale-etag"')).rejects.toBeInstanceOf(
      ConfigConflictError,
    );
  });

  it("calls DELETE /api/v1/traces with JSON body and returns preservation confirmation", async () => {
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(
        JSON.stringify({
          deleted_chunks: 4,
          deleted_sessions: 1,
          usage_events_preserved: true,
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      ),
    );
    globalThis.fetch = fetchMock;

    const res = await deleteTraces({
      machine_id: "mach-1",
      session_id: "sess-1",
    });

    expect(res.usage_events_preserved).toBe(true);
    expect(res.deleted_chunks).toBe(4);
    expect(fetchMock).toHaveBeenCalledWith(
      "/api/v1/traces",
      expect.objectContaining({ method: "DELETE" }),
    );
  });

  it("calls POST /api/v1/join-tokens and DELETE /api/v1/machines/:id with real Hub contract", async () => {
    const expiresAtUs = (Date.now() + 900_000) * 1000;
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            join_token: "tkj_abc123",
            expires_at_us: expiresAtUs,
            machine_id: "mach-1",
            join_command: "tokonomi agent enroll https://hub.example.ts.net tkj_abc123",
          }),
          { status: 201, headers: { "Content-Type": "application/json" } },
        ),
      )
      .mockResolvedValueOnce(new Response(null, { status: 204 }));
    globalThis.fetch = fetchMock;

    const token = await createJoinToken({ machine_id: "mach-1" });
    expect(token.join_token).toBe("tkj_abc123");
    expect(token.join_command).toBe("tokonomi agent enroll https://hub.example.ts.net tkj_abc123");
    expect(token.expires_at_us).toBe(expiresAtUs);

    await revokeMachine("mach-1");
    expect(fetchMock).toHaveBeenNthCalledWith(
      2,
      "/api/v1/machines/mach-1",
      expect.objectContaining({ method: "DELETE" }),
    );
  });
});

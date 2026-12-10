import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ConfigConflictError, hubApi, setDemoMode } from "@/api/client";
import { demoHubStore } from "@/api/demo-data";

describe("hubApi HTTP contract", () => {
  const originalFetch = globalThis.fetch;

  beforeEach(() => {
    setDemoMode(false);
    demoHubStore.reset();
  });

  afterEach(() => {
    globalThis.fetch = originalFetch;
    vi.restoreAllMocks();
  });

  it("loads GET /api/v1/config with ETag and saves PUT /api/v1/config with If-Match", async () => {
    const sample = demoHubStore.getConfig();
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

    const loaded = await hubApi.getConfig();
    expect(loaded.revision).toBe("rev-1");
    expect(loaded.etag).toBe('"rev-1"');
    expect(loaded.error).toBeNull();

    const saved = await hubApi.saveConfig(loaded.config, loaded.etag);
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

  it("surfaces 409 ConfigConflictError on stale If-Match", async () => {
    const remoteLatest = demoHubStore.getConfig();
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(null, { status: 409 }),
    );
    globalThis.fetch = fetchMock;

    await expect(
      hubApi.saveConfig(remoteLatest.config, '"stale-etag"'),
    ).rejects.toBeInstanceOf(ConfigConflictError);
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

    const res = await hubApi.deleteTraces({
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

    const token = await hubApi.createJoinToken({ machine_id: "mach-1" });
    expect(token.join_token).toBe("tkj_abc123");
    expect(token.join_command).toBe(
      "tokonomi agent enroll https://hub.example.ts.net tkj_abc123",
    );
    expect(token.expires_at_us).toBe(expiresAtUs);

    await hubApi.revokeMachine("mach-1");
    expect(fetchMock).toHaveBeenNthCalledWith(
      2,
      "/api/v1/machines/mach-1",
      expect.objectContaining({ method: "DELETE" }),
    );
  });
});

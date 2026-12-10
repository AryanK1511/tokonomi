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

  it("sends If-Match ETag header on PUT /api/v1/config and surfaces 409 ConfigConflictError", async () => {
    const remoteLatest = demoHubStore.getConfig();
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(JSON.stringify(remoteLatest), {
        status: 409,
        headers: { "Content-Type": "application/json" },
      }),
    );
    globalThis.fetch = fetchMock;

    await expect(
      hubApi.saveConfig(remoteLatest.config, '"stale-etag"'),
    ).rejects.toBeInstanceOf(ConfigConflictError);

    expect(fetchMock).toHaveBeenCalledWith(
      "/api/v1/config",
      expect.objectContaining({
        method: "PUT",
        headers: expect.objectContaining({
          "If-Match": '"stale-etag"',
          "Content-Type": "application/json",
        }),
      }),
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

  it("calls POST /api/v1/join-tokens and DELETE /api/v1/machines/:id", async () => {
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            token: "tkj_abc123",
            expires_at: new Date().toISOString(),
            ttl_seconds: 900,
            hub_url: "https://hub.example.ts.net",
            target_machine_id: "mach-1",
            command: "tokonomi join https://hub.example.ts.net tkj_abc123",
          }),
          { status: 201, headers: { "Content-Type": "application/json" } },
        ),
      )
      .mockResolvedValueOnce(new Response(null, { status: 204 }));
    globalThis.fetch = fetchMock;

    const token = await hubApi.createJoinToken({ machine_id: "mach-1" });
    expect(token.token).toBe("tkj_abc123");

    await hubApi.revokeMachine("mach-1");
    expect(fetchMock).toHaveBeenNthCalledWith(
      2,
      "/api/v1/machines/mach-1",
      expect.objectContaining({ method: "DELETE" }),
    );
  });
});

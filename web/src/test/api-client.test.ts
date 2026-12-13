import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ConfigConflictError, getConfig, saveConfig } from "@/api/hub/config";
import { createJoinToken, revokeMachine } from "@/api/hub/machines";
import { deleteTraces } from "@/api/hub/traces";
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

  it("surfaces 409 ConfigConflictError on stale If-Match", async () => {
    const remoteLatest = hubFixture.getConfig();
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(null, { status: 409 }),
    );
    globalThis.fetch = fetchMock;

    await expect(
      saveConfig(remoteLatest.config, '"stale-etag"'),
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
    expect(token.join_command).toBe(
      "tokonomi agent enroll https://hub.example.ts.net tkj_abc123",
    );
    expect(token.expires_at_us).toBe(expiresAtUs);

    await revokeMachine("mach-1");
    expect(fetchMock).toHaveBeenNthCalledWith(
      2,
      "/api/v1/machines/mach-1",
      expect.objectContaining({ method: "DELETE" }),
    );
  });
});

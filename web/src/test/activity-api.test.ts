import { afterEach, expect, it, vi } from "vitest";
import { getAttribution } from "@/api/hub/attribution";
import { getBilling } from "@/api/hub/billing";
import { getMachines } from "@/api/hub/machines";
import { getOverview } from "@/api/hub/overview";
import { getSessions } from "@/api/hub/sessions";

afterEach(() => vi.unstubAllGlobals());

// Covers: R-RANGE-1 R-RANGE-2 R-NAV-3
it("sends repeated event dimensions and the same explicit microsecond window to every activity route", async () => {
  const fetch = vi.fn(async (_url: string) => Response.json({ machines: [] }));
  vi.stubGlobal("fetch", fetch);
  const scope = {
    since_us: 0, until_us: 100, interval: "hour", time_zone: "America/Toronto",
    tool: ["codex", "opencode"], machine_id: ["box", "laptop"],
    project: ["local:box:~/a+b", "git.test/org/repos"], provider: "anthropic", model: "claude",
  };
  await getOverview(scope);
  await getAttribution("project", scope);
  await getMachines(scope);
  await getSessions({ ...scope, q: "fix me", bucket_start_us: 0, measure: "tokens" });
  expect(fetch).toHaveBeenCalledTimes(4);
  for (const [path] of fetch.mock.calls) {
    const query = new URL(path, "http://localhost").searchParams;
    expect(query.has("range")).toBe(false);
    for (const [key, value] of Object.entries(scope)) {
      expect(query.getAll(key)).toEqual(Array.isArray(value) ? value : [String(value)]);
    }
    if (path.includes("/sessions?")) {
      expect(query.get("bucket_start_us")).toBe("0");
      expect(query.get("measure")).toBe("tokens");
      expect(query.get("q")).toBe("fix me");
    }
  }
});

// Covers: R-VIEW-6 R-STYLE-3
it("preserves the billing month, zone and exact integer ROI independent of chart filters", async () => {
  const fetch = vi.fn(async (_url: string) =>
    new Response('{"overall":{"roi_bps":18446744073709551615,"effective_cost_nanodollars":"1"}}'),
  );
  vi.stubGlobal("fetch", fetch);
  const billing = await getBilling("2026-05", "Europe/Paris");
  expect(billing.overall.roi_bps).toEqual(18_446_744_073_709_551_615n);
  expect(billing.overall.effective_cost_nanodollars).toBe("1");
  expect(fetch.mock.calls[0][0]).toBe("/api/v1/billing?month=2026-05&time_zone=Europe%2FParis");
});

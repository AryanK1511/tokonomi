import { afterEach, expect, it, vi } from "vitest";
import { getAttribution } from "@/api/hub/attribution";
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

// Covers: R-VIEW-5 R-STYLE-3
it("preserves exact charges and model-rate estimates independently", async () => {
  vi.stubGlobal("fetch", vi.fn(async () =>
    new Response('{"cost_nanodollars":18446744073709551615,"actual_spend_nanodollars":"9007199254740993"}'),
  ));
  const report = await getOverview();
  expect(report.cost_nanodollars).toBe(18_446_744_073_709_551_615n);
  expect(report.actual_spend_nanodollars).toBe("9007199254740993");
});

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { groupSeries, toolSeries } from "@/components/charts/tool-series";
import { formatUsdFromNanodollars } from "@/lib/format";
import { catalogFrom } from "@/components/integrations/Catalog";
import { decimalAmount, formatMoney, parseAmount } from "@/lib/amounts";
import { hubFetchMock } from "./hub-fetch";
import { hubFixture as hub } from "./hub-fixture";
import { renderAppAt } from "./render-app";

const button = (name: string | RegExp) => screen.getByRole("button", { name });
const requests = vi.fn(hubFetchMock);

describe("Activity and tools", () => {
  beforeEach(() => {
    hub.reset();
    window.localStorage.clear();
    requests.mockClear();
    vi.stubGlobal("fetch", requests);
  });
  afterEach(() => vi.unstubAllGlobals());

  it("renders large session totals without rounding at the JSON boundary", async () => {
    const session = hub.sessions[0];
    session.cost_nanodollars = 10_000_000_004_999_999n;
    session.total_tokens = 10_000_000_004_999_999n;
    renderAppAt("/sessions");
    const row = (await screen.findByRole("link", { name: session.session_id })).closest("tr")!;
    expect(within(row).getByText("$10,000,000.00")).toBeVisible();
    expect(within(row).getByText("10000000.00B")).toBeVisible();
  });

  // Covers: R-VIEW-5 R-STYLE-3
  it("keeps an unpriced session and tiny explicit spend distinct from zero", async () => {
    const session = hub.sessions.find((s) => s.tool === "codex")!;
    session.unpriced_events = session.event_count;
    session.cost_nanodollars = 0;
    renderAppAt("/sessions");
    const link = await screen.findByRole("link", { name: session.session_id });
    expect(within(link.closest("tr")!).getByText("Unavailable")).toBeInTheDocument();
  });

  // Covers: R-STYLE-3 R-VIEW-5
  it("preserves exact large amounts, tiny charges and absent estimates on Overview", async () => {
    const summary = hub.getOverview();
    summary.unpriced_events = 0;
    summary.cost_nanodollars = 10_000_000_004_999_999n;
    summary.actual_spend_nanodollars = "1";
    summary.estimated_api_spend_nanodollars = null;
    const overview = vi.spyOn(hub, "getOverview").mockReturnValue(summary);
    try {
      renderAppAt("/");
      expect(await screen.findByText("$10,000,000.00")).toBeVisible();
      expect(screen.getByText("$0.000000001")).toBeVisible();
      expect(screen.getAllByText("Unavailable").length).toBeGreaterThan(0);
    } finally {
      overview.mockRestore();
    }
  });

  // Covers: R-VIEW-1 R-VIEW-2 R-NAV-3
  it("searches the tool catalog and sends repeated selections across reports", async () => {
    const user = userEvent.setup();
    renderAppAt("/");
    await screen.findByRole("heading", { name: "Subscription ROI" });
    await user.click(button(/Filter tools/));
    const search = screen.getByRole("textbox", { name: "Search tools" });
    await user.type(search, "studio");
    await user.click(button("Remote Studio"));
    await user.clear(search);
    await user.click(button("OpenAI Codex"));
    await user.keyboard("{Escape}");
    const selected = (endpoint: string) =>
      requests.mock.calls
        .map(([url]) => String(url))
        .filter((url) => url.startsWith("/api/v1/" + endpoint + "?"))
        .map((url) => new URL(url, "http://test").searchParams.getAll("tool"))
        .at(-1);
    await waitFor(() => expect(selected("overview")).toEqual(["studio", "codex"]));
    await user.click(screen.getByRole("link", { name: "Analytics" }));
    await user.click(screen.getByRole("tab", { name: "Provider" }));
    expect((await screen.findAllByText("OpenRouter"))[0]).toBeVisible();
    expect(selected("attribution")).toEqual(["studio", "codex"]);
  });
});

// Covers: R-VIEW-1 R-VIEW-2 R-STYLE-2 R-STYLE-3
describe("Catalog charts and money", () => {
  it("sums the original integers in Other and rounds its tooltip only after addition", () => {
    const large = 10_000_000_004_999_998n;
    const rows = [
      {
        by_tool_nanodollars: {
          a: large + 10n,
          b: large + 9n,
          c: large + 8n,
          d: large + 7n,
          e: large + 6n,
          sixth: large,
          seventh: 1,
        },
      },
    ];
    const other = groupSeries(toolSeries(rows, catalogFrom(), false), false, false).at(-1)!;
    expect(other.name).toBe("Other (2)");
    expect(other.values[0]).toBe(10_000_000_004_999_999n);
    expect(formatUsdFromNanodollars(other.values[0])).toBe("$10,000,000.00");
  });

  it("includes every group in Other and restores individual labels on expansion", () => {
    const rows = Array.from({ length: 18 }, (_, i) => ({
      by_tool_nanodollars: {
        studio: i + 1,
        constructor: 3,
        a: 4,
        b: 5,
        c: 6,
        d: 2,
        tail: i === 17 ? 1 : 0,
      },
    }));
    const tools = toolSeries(rows, catalogFrom(), true);
    const bars = groupSeries(tools, true, false);
    const expanded = groupSeries(tools, true, true);
    expect(bars).toHaveLength(6);
    expect(expanded).toHaveLength(7);
    expect(bars.slice(0, 5)).toEqual(expanded.slice(0, 5));
    expect(bars.at(-1)?.name).toBe("Other (2)");
    expect(bars.at(-1)?.values).toEqual(rows.map((_, i) => (i === 17 ? 3n : 2n)));
    expect(expanded.map((s) => s.name)).toEqual(expect.arrayContaining(["Tail", "D"]));
    for (const series of [bars, expanded]) {
      const totals = rows.map((_, i) => series.reduce((sum, s) => sum + BigInt(s.values[i]), 0n));
      expect(totals).toEqual(rows.map((_, i) => BigInt(21 + i + (i === 17 ? 1 : 0))));
    }
    expect(formatUsdFromNanodollars(1n)).toBe("$0.000000001");
  });
  it.each([true, false])(
    "retains every contributing tool, disambiguates colors and preserves sub-cent amounts · dark %s",
    (dark) => {
      const data = structuredClone(hub.getIntegrations());
      const tool = data.integrations[0];
      data.integrations.push({ ...tool, id: "custom", color: tool.color });
      const rows = [
        { by_tool_nanodollars: { custom: 1, claude_code: 7, studio: 0, uninstalled: 300 } },
        { by_tool_nanodollars: { custom: 2, claude_code: 0, studio: 0, uninstalled: 4 } },
      ];
      const series = toolSeries(rows, catalogFrom(data), dark);
      expect(series.map((s) => s.id).sort()).toEqual(["claude_code", "custom", "uninstalled"]);
      expect(series[0].color).toBe("#D97757");
      expect(new Set(series.map((s) => s.color)).size).toBe(3);
      expect(new Set(series.map((s) => s.name)).size).toBe(3);
      expect(rows.map((_, i) => series.reduce((n, s) => n + Number(s.values[i]), 0))).toEqual([
        308, 6,
      ]);
    },
  );
  it.each([true, false])(
    "keeps the full series navigable when many colors and labels collide · dark %s",
    (dark) => {
      const data = structuredClone(hub.getIntegrations());
      data.integrations = Array.from({ length: 25 }, (_, i) => ({
        ...data.integrations[0],
        color: dark ? "#111318" : "#FFFFFF",
        id: "tool_" + i,
      }));
      const by_tool_nanodollars = Object.fromEntries(
        data.integrations.map((item, i) => [item.id, i + 1]),
      );
      const series = toolSeries([{ by_tool_nanodollars }], catalogFrom(data), dark);
      expect(series).toHaveLength(25);
      expect(new Set(series.map((s) => s.color)).size).toBe(25);
      expect(new Set(series.map((s) => s.name)).size).toBe(25);
      expect(series.reduce((sum, s) => sum + Number(s.values[0]), 0)).toBe(325);
    },
  );

  it("distinguishes an absent payment, a free plan and the smallest exact payment", () => {
    expect(formatMoney(null)).toBe("Unavailable");
    expect(formatMoney("0")).toBe("$0.00");
    expect(formatMoney("1")).toBe("$0.000000001");
    expect(formatMoney("9999999999")).toBe("$10.00");
    expect(parseAmount(decimalAmount("18446744073709551615"))).toBe("18446744073709551615");
    for (const invalid of ["-1", "1e5", "1.", "0.0000000001", "18446744073.709551616"])
      expect(parseAmount(invalid)).toBeNull();
  });
});

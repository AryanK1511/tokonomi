import { screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import userEvent from "@testing-library/user-event";
import { renderAppAt } from "./render-app";
import { hubFetchMock } from "./hub-fetch";
import { hubFixture as hub } from "./hub-fixture";

beforeEach(() => {
  hub.reset();
  vi.stubGlobal("fetch", hubFetchMock);
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

// Covers: R-VIEW-1 R-VIEW-2 R-STYLE-3
it("shows the leading contributors and expands Other without losing tokens or value", async () => {
  const report = hub.getOverview();
  const tools = Array.from({ length: 10 }, (_, i) => "custom_" + i);
  const amounts = Object.fromEntries(tools.map((tool, i) => [tool, i + 1]));
  const point = {
    ...report.burn_series[0],
    by_tool_nanodollars: amounts,
    by_tool_tokens: amounts,
    total_tokens: 55,
    total_nanodollars: 55,
  };
  const by_tool = tools.map((tool) => ({
    ...report.by_tool[0],
    tool,
    cost_nanodollars: amounts[tool],
  }));
  vi.spyOn(hub, "getOverview").mockReturnValue({ ...report, burn_series: [point], by_tool });
  renderAppAt("/");
  const legend = within(await screen.findByRole("list", { name: "Chart series" }));
  const expand = legend.getByRole("button", { name: /Other/ });
  expect(legend.getAllByRole("listitem")[0]).toHaveTextContent("Custom 9");
  await userEvent.click(expand);
  for (let id = 0; id < 10; id++) expect(legend.getByText("Custom " + id)).toBeVisible();
  expect(screen.getByRole("button", { name: /Show sessions for.*55 tokens/ })).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "API-equivalent value" }));
  expect(
    await screen.findByRole("button", { name: /Show sessions for.*0\.000000055/ }),
  ).toBeVisible();
});

// Covers: R-VIEW-5 R-VIEW-9 R-STYLE-3
it("distinguishes free, missing and partial rates for individual buckets", async () => {
  const report = hub.getOverview();
  const series = report.burn_series.slice(0, 3).map((point, i) => ({
    ...point,
    total_nanodollars: i === 2 ? 25_000_000 : 0,
    by_tool_nanodollars: { codex: i === 2 ? 25_000_000 : 0 },
    unpriced_events: i === 0 ? 0 : 1,
    event_count: i === 2 ? 2 : 1,
  }));
  vi.spyOn(hub, "getOverview").mockReturnValue({
    ...report,
    burn_series: series,
    unpriced_events: 2,
  });
  renderAppAt("/?measure=cost");
  const bars = await screen.findAllByRole("button", { name: /Show sessions for/ });
  expect(bars[0]).toHaveAccessibleName(/\$0\.00$/);
  expect(bars[1]).toHaveAccessibleName(/Unavailable$/);
  expect(bars[2]).toHaveAccessibleName(/\$0\.03 \(partial\)$/);
});

// Covers: R-VIEW-9 R-DRILL-3 R-RANGE-5
it("uses the actual month interval after freezing an all-time report with a short history", async () => {
  const requests = vi.fn(hubFetchMock);
  vi.stubGlobal("fetch", requests);
  const report = { ...hub.getOverview(), interval: "month" };
  vi.spyOn(hub, "getOverview").mockReturnValue(report);
  renderAppAt("/?range=all");
  await userEvent.click((await screen.findAllByRole("button", { name: /Show sessions for/ }))[0]);
  await screen.findByRole("table", { name: "Sessions" });
  const selected = requests.mock.calls
    .map(([url]) => new URL(String(url), "http://hub.test"))
    .reverse()
    .find((url) => url.pathname === "/api/v1/sessions");
  expect(selected?.searchParams.get("interval")).toBe("month");
  expect(selected?.searchParams.get("since_us")).toBe(String(report.since_us));
});

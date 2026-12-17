import { act, screen, within } from "@testing-library/react";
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
    await screen.findByRole("button", { name: /Show sessions for.*<\$0\.01/ }),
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

// Covers: R-VIEW-9 R-TIME-6 R-DRILL-3
it("navigates dense timelines by keyboard and selects the exact minute", async () => {
  const report = hub.getOverview();
  const start = report.burn_series[0].start_us;
  const minute = 60_000_000;
  const burn_series = Array.from({ length: 1000 }, (_, index) => ({
    ...report.burn_series[0],
    start_us: start + index * minute,
    end_us: start + (index + 1) * minute,
    total_tokens: index + 1,
    by_tool_tokens: { codex: index + 1 },
  }));
  vi.spyOn(hub, "getOverview").mockReturnValue({
    ...report,
    burn_series,
    since_us: start,
    until_us: start + 1000 * minute,
    interval: "minute",
  });
  const requests = vi.fn(hubFetchMock);
  vi.stubGlobal("fetch", requests);
  const user = userEvent.setup();
  renderAppAt("/?interval=minute");
  const controls = await screen.findAllByRole("button", { name: /Show sessions for/ });
  expect(controls).toHaveLength(1);
  const cursor = controls[0];
  act(() => cursor.focus());
  await user.keyboard("{End}");
  expect(cursor).toHaveAccessibleName(/1,000 tokens/);
  await user.keyboard("{Home}{ArrowRight}");
  expect(cursor).toHaveAccessibleName(/2 tokens/);
  await user.keyboard("{End}{ArrowLeft}{Enter}");
  await screen.findByRole("table", { name: "Sessions" });
  const request = requests.mock.calls
    .map(([url]) => new URL(String(url), "http://hub.test"))
    .find((url) => url.pathname === "/api/v1/sessions");
  expect(request?.searchParams.get("bucket_start_us")).toBe(String(burn_series[998].start_us));
});

// Covers: R-VIEW-9
it("keeps ordinary ranges to one tab stop and drills into the focused bar", async () => {
  const user = userEvent.setup();
  renderAppAt("/");
  const bars = await screen.findAllByRole("button", { name: /Show sessions for/ });
  expect(bars.length).toBeGreaterThan(2);
  expect(bars.filter((bar) => bar.tabIndex === 0)).toEqual([bars[0]]);
  act(() => bars[0].focus());
  await user.keyboard("{End}");
  expect(bars.at(-1)).toHaveFocus();
  await user.keyboard("{Home}{ArrowRight}{ArrowRight}{ArrowLeft}");
  expect(bars[1]).toHaveFocus();
  await user.keyboard("{Enter}");
  await screen.findByRole("table", { name: "Sessions" });
  const points = screen.getAllByRole("button", { name: /Show sessions for/ });
  expect(points[1]).toHaveAttribute("aria-pressed", "true");
  expect(points.filter((bar) => bar.tabIndex === 0)).toEqual([points[1]]);
});

// Covers: R-TIME-5 R-TIME-6 R-VIEW-8 R-VIEW-9 R-DRILL-3
it.each([
  ["2026-03-08T05:00:00Z", 23],
  ["2026-11-01T04:00:00Z", 25],
  ["2026-12-17T05:00:00Z", 24],
] as const)("gives today its calendar width from %s while keeping the exact cutoff", async (iso, hours) => {
  const hour = 3_600_000_000;
  const midnight = Date.parse(iso) * 1000;
  const until = midnight + hour / 2;
  vi.spyOn(Date, "now").mockReturnValue(until / 1000);
  hub.config.reporting_time_zone = "America/Toronto";
  const report = hub.getOverview();
  const point = report.burn_series[0];
  const since = midnight - 24 * hour;
  vi.spyOn(hub, "getOverview").mockReturnValue({
    ...report,
    since_us: since,
    until_us: until,
    burn_series: [
      { ...point, start_us: since, end_us: midnight },
      { ...point, start_us: midnight, end_us: until },
    ],
  });
  const requests = vi.fn(hubFetchMock);
  vi.stubGlobal("fetch", requests);
  renderAppAt("/");
  const today = await screen.findByRole("button", { name: /today so far.*tokens/ });
  expect(parseFloat(today.style.width)).toBeCloseTo((100 * hours) / (24 + hours));
  await userEvent.hover(today);
  expect(screen.getByRole("tooltip")).toHaveTextContent("today so far");
  await userEvent.click(screen.getByRole("button", { name: "API-equivalent value" }));
  const cost = await screen.findByRole("button", { name: /today so far.*\$/ });
  expect(parseFloat(cost.style.width)).toBeCloseTo((100 * hours) / (24 + hours));
  await userEvent.click(cost);
  await screen.findByRole("table", { name: "Sessions" });
  const request = requests.mock.calls
    .map(([url]) => new URL(String(url), "http://hub.test"))
    .find((url) => url.pathname === "/api/v1/sessions");
  expect(request?.searchParams.get("bucket_start_us")).toBe(String(midnight));
  expect(request?.searchParams.get("until_us")).toBe(String(until));
});

// Covers: R-TIME-5 R-VIEW-8
it("keeps a clipped historical day at its actual width", async () => {
  vi.spyOn(Date, "now").mockReturnValue(Date.parse("2026-12-18T12:00:00Z"));
  const report = hub.getOverview();
  const midnight = Date.parse("2026-12-17T00:00:00Z") * 1000;
  const hour = 3_600_000_000;
  vi.spyOn(hub, "getOverview").mockReturnValue({
    ...report,
    since_us: midnight - 24 * hour,
    until_us: midnight + hour,
    burn_series: [{ ...report.burn_series[0], start_us: midnight, end_us: midnight + hour }],
  });
  renderAppAt("/");
  const bar = await screen.findByRole("button", { name: /Show sessions for/ });
  expect(parseFloat(bar.style.width)).toBeCloseTo(4);
  expect(bar).not.toHaveAccessibleName(/today/i);
});

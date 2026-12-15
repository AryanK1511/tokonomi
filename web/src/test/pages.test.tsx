/// <reference types="vite/client" />
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { hubFetchMock } from "./hub-fetch";
import { hubFixture as hub } from "./hub-fixture";
import { renderAppAt } from "./render-app";
import styles from "../index.css?raw";
import entry from "../main.tsx?raw";

const requests = vi.fn(hubFetchMock);
const calls = (path: string) =>
  requests.mock.calls
    .map(([input]) => new URL(String(input), "http://hub.test"))
    .filter((url) => url.pathname === "/api/v1/" + path)
    .map((url) => url.searchParams);
const button = (name: string | RegExp) => screen.getByRole("button", { name });

beforeEach(() => {
  hub.reset();
  localStorage.clear();
  requests.mockReset().mockImplementation(hubFetchMock);
  vi.stubGlobal("fetch", requests);
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

// Covers: R-NAV-1 R-NAV-2 R-NAV-3 R-STYLE-1 R-STYLE-2
it("uses the local brand typefaces, saves the selected theme and preserves filters across activity destinations", async () => {
  const user = userEvent.setup();
  renderAppAt("/?range=7d&tool=codex&tool=claude_code&interval=hour&model=gpt-5");
  const nav = within(await screen.findByRole("navigation", { name: "Primary" }));
  expect(nav.getAllByRole("link").map((link) => link.textContent?.trim())).toEqual([
    "Overview",
    "Analytics",
    "Sessions",
    "Projects",
    "Machines",
    "Settings",
  ]);
  expect(
    screen.queryByRole("button", { name: /launch agent|resume session|send prompt/i }),
  ).toBeNull();
  expect(document.documentElement).toHaveClass("dark");
  for (const name of ["geist", "space-grotesk", "ibm-plex-mono"]) expect(entry).toContain(name);
  for (const token of [
    "Space Grotesk",
    "IBM Plex Mono",
    "Geist",
    "tabular-nums",
    "#DA7856",
    "#F8F6EF",
    "#FFFCF6",
    "#262521",
    "#141414",
    "#F9F8F4",
  ]) {
    expect(styles).toContain(token);
  }
  await user.click(button(/switch to light theme/i));
  await user.click(nav.getByRole("link", { name: "Sessions" }));
  await waitFor(() => expect(calls("sessions").length).toBeGreaterThan(0));
  const filters = calls("sessions").at(-1)!;
  expect(filters.getAll("tool")).toEqual(["codex", "claude_code"]);
  expect(filters.get("range")).toBe("7d");
  expect(filters.get("model")).toBe("gpt-5");
  expect(filters.get("interval")).toBe("hour");
  cleanup();
  renderAppAt("/projects");
  expect(document.documentElement).not.toHaveClass("dark");
});

// Covers: R-VIEW-5 R-VIEW-8 R-STYLE-3
it("shows model-rate value and available charges without subscription accounting", async () => {
  const user = userEvent.setup();
  renderAppAt("/");
  expect(await screen.findByRole("heading", { name: "Usage over time" })).toBeVisible();
  expect(await screen.findByText("API-equivalent value", { selector: "dt" })).toBeVisible();
  expect(screen.getByText("Reported charges")).toBeVisible();
  expect(screen.getByText("$9.87")).toBeVisible();
  expect(screen.queryByText(/unknown billing|unassigned tokens|subscription ROI|estimated API spend|effective cost/i)).toBeNull();
  expect(calls("billing")).toHaveLength(0);
  expect(screen.getByText(/claude-experimental-preview-202612/)).toBeVisible();
  expect(screen.queryByText(/codex-auto-review events estimated at/i)).not.toBeInTheDocument();
  expect(screen.getByTestId("sse-indicator")).toBeVisible();
  const activityCalls = calls("overview").length;
  await user.selectOptions(screen.getByRole("combobox", { name: /interval/i }), "hour");
  await waitFor(() => expect(calls("overview").length).toBeGreaterThan(activityCalls));
  expect(calls("billing")).toHaveLength(0);
});

// Covers: R-VIEW-1 R-VIEW-2 R-VIEW-5 R-VIEW-8
it("lists contributing tools with their token breakdown and pricing coverage", async () => {
  renderAppAt("/?range=30d&tool=codex&tool=claude_code");
  const usage = within(await screen.findByRole("region", { name: "Usage by tool" }));
  const cards = usage.getAllByRole("listitem");
  expect(cards).toHaveLength(2);
  expect(cards[0]).toHaveTextContent("Claude Code");
  expect(cards[0]).toHaveTextContent("$514.28 (partial)");
  const codex = within(cards[1]);
  expect(codex.getByText("OpenAI Codex")).toBeVisible();
  expect(codex.getByText("47 sessions")).toBeVisible();
  expect(codex.getByText("$286.74")).toBeVisible();
  expect(codex.getByTitle("50,220,000")).toHaveTextContent("50.22M");
  expect(codex.getByTitle("38,900,000")).toHaveTextContent("38.90M");
  expect(codex.getByTitle("2,410,000")).toHaveTextContent("2.41M");
  expect(codex.getByText("39.3% of tokens")).toBeVisible();
  expect(usage.queryByText("Antigravity")).toBeNull();
});

// Covers: R-BILL-1 R-VIEW-5
it.each([null, "0"])("distinguishes missing charges from a recorded zero (%s)", async (amount) => {
  const report = hub.getOverview();
  const overview = vi.spyOn(hub, "getOverview").mockReturnValue({
    ...report,
    actual_spend_nanodollars: amount,
  });
  try {
    renderAppAt("/");
    await screen.findByText("Tokens", { selector: "dt" });
    if (amount === null) {
      expect(screen.queryByText("Reported charges")).toBeNull();
      expect(screen.queryByText("Unavailable")).toBeNull();
    } else {
      expect(screen.getByText("Reported charges")).toBeVisible();
      expect(screen.getByText("$0.00")).toBeVisible();
    }
  } finally {
    overview.mockRestore();
  }
});

// Covers: R-VIEW-2 R-VIEW-8 R-VIEW-9 R-VIEW-10 R-NAV-3 R-DRILL-3
it("freezes the chart bounds for keyboard and click drill-down, and keeps filters when clearing the point", async () => {
  const user = userEvent.setup();
  const report = hub.getOverview();
  vi.spyOn(hub, "getOverview").mockReturnValue(report);
  renderAppAt("/?range=7d&tool=codex&provider=openai");
  const points = await screen.findAllByRole("button", { name: /Show sessions for/ });
  act(() => points[1].focus());
  await user.keyboard("{Enter}");
  expect(await screen.findByRole("heading", { name: "Contributing sessions" })).toBeVisible();
  await waitFor(() => expect(calls("sessions")).toHaveLength(1));
  const first = calls("sessions")[0];
  expect(first.get("since_us")).toBe(String(report.since_us));
  expect(first.get("until_us")).toBe(String(report.until_us));
  expect(first.has("range")).toBe(false);
  expect(first.get("bucket_start_us")).toBe(String(report.burn_series[1].start_us));
  expect(first.get("measure")).toBe("tokens");
  expect(first.get("tool")).toBe("codex");
  expect(first.get("provider")).toBe("openai");
  await user.click(button("API-equivalent value"));
  await waitFor(() => expect(calls("sessions").at(-1)?.get("measure")).toBe("cost"));
  await user.click(screen.getAllByRole("button", { name: /Show sessions for/ })[2]);
  await waitFor(() =>
    expect(calls("sessions").at(-1)?.get("bucket_start_us")).toBe(
      String(report.burn_series[2].start_us),
    ),
  );
  await user.click(button("Clear selection"));
  expect(screen.queryByRole("heading", { name: "Contributing sessions" })).toBeNull();
  const sessions = screen.getByRole("link", { name: "Sessions" });
  expect(sessions.getAttribute("href")).toContain("range=7d");
  expect(sessions.getAttribute("href")).toContain("tool=codex");
});

// Covers: R-TIME-6 R-NAV-3
it("zooms a drag selection and restores the original rolling window without losing the tool", async () => {
  const user = userEvent.setup();
  const report = hub.getOverview();
  vi.spyOn(hub, "getOverview").mockReturnValue(report);
  renderAppAt("/?range=30d&tool=codex");
  const points = await screen.findAllByRole("button", { name: /Show sessions for/ });
  fireEvent.pointerDown(points[1], { button: 0, pointerId: 1 });
  fireEvent.pointerEnter(points[4], { pointerId: 1 });
  fireEvent.pointerUp(points[4], { button: 0, pointerId: 1 });
  await waitFor(() =>
    expect(calls("overview").at(-1)?.get("since_us")).toBe(String(report.burn_series[1].start_us)),
  );
  expect(calls("overview").at(-1)?.get("until_us")).toBe(String(report.burn_series[4].end_us));
  expect(calls("overview").at(-1)?.get("tool")).toBe("codex");
  await user.click(button("Undo zoom"));
  await waitFor(() => expect(calls("overview").at(-1)?.get("range")).toBe("30d"));
});

// Covers: R-NAV-4 R-VIEW-5
it("clears stale numbers when a request fails, then keeps the controls available in the empty state", async () => {
  const user = userEvent.setup();
  let failed = true;
  requests.mockImplementation((url, init) => {
    if (!String(url).startsWith("/api/v1/overview?") || !String(url).includes("interval=week"))
      return hubFetchMock(url, init);
    return Promise.resolve(
      failed
        ? Response.json({ error: "Unavailable" }, { status: 503 })
        : Response.json({
            ...hub.getOverview(),
            session_count: 0,
            by_tool: [],
            burn_series: [],
            unpriced_events: 0,
          }),
    );
  });
  renderAppAt("/");
  await screen.findByText("$9.87");
  const interval = screen.getByRole("combobox", { name: /interval/i });
  await user.selectOptions(interval, "week");
  expect(await screen.findByRole("button", { name: /retry/i })).toBeVisible();
  expect(screen.queryByText("$9.87")).toBeNull();
  expect(screen.queryByRole("region", { name: "Usage by tool" })).toBeNull();
  failed = false;
  await user.click(button(/retry/i));
  expect(await screen.findByText(/No activity in this range/i)).toBeVisible();
  expect(screen.queryByRole("region", { name: "Usage by tool" })).toBeNull();
  expect(interval).toBeVisible();
});

// Covers: R-VIEW-13 R-TIME-3 R-NAV-3
it.each([
  ["/machines?since_us=100&until_us=200", "machines", true],
  ["/?range=7d", "overview", true],
  ["/sessions?range=24h", "sessions", true],
  ["/analytics?range=30d", "attribution", true],
  ["/?since_us=100&until_us=200", "overview", false],
])(
  "refreshes idle machine health and rolling usage without moving fixed windows on %s",
  async (path, resource, refreshes) => {
    vi.useFakeTimers();
    try {
      renderAppAt(path);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(10);
      });
      const initial = calls(resource).length;
      expect(initial).toBeGreaterThan(0);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(61_000);
      });
      expect(calls(resource).length).toBe(initial + (refreshes ? 1 : 0));
    } finally {
      cleanup();
      vi.useRealTimers();
    }
  },
);

// Covers: R-VIEW-17
it("discloses the scope of a project deletion and leaves transcripts intact on cancel", async () => {
  const user = userEvent.setup();
  renderAppAt("/settings?section=privacy");
  await user.selectOptions(await screen.findByLabelText("Delete transcripts by"), "project");
  await user.type(screen.getByLabelText("Project"), "git.example/team/editor");
  await user.click(button("Review deletion"));
  const dialog = within(await screen.findByRole("dialog"));
  expect(dialog.getByText(/git\.example\/team\/editor/)).toHaveTextContent(
    /across all machines, including subagents/i,
  );
  await user.click(dialog.getByRole("button", { name: "Cancel" }));
  expect(requests.mock.calls.some(([, init]) => init?.method === "DELETE")).toBe(false);
});

it("shows initial file progress and stops polling on completion", async () => {
  const scan = vi.spyOn(hub, "getInitialScan").mockReturnValue({
    status: "scanning", total_files: 80, checked_files: 20, imported_events: 1200, skipped_files: 0,
  });
  renderAppAt("/");
  const bar = await screen.findByRole("progressbar", { name: "Local files checked" });
  expect(bar).toHaveAttribute("max", "80");
  expect(bar).toHaveAttribute("value", "20");
  expect(screen.getByText("25%")).toBeVisible();
  expect(screen.getByText(/20 of 80 files checked/)).toHaveTextContent("1,200 new usage events imported");
  scan.mockReturnValue({
    status: "complete", total_files: 80, checked_files: 80, imported_events: 2810, skipped_files: 0,
  });
  expect(await screen.findByText("Local scan complete", {}, { timeout: 2000 })).toBeVisible();
  expect(screen.queryByRole("progressbar")).toBeNull();
  expect(screen.getByText(/80 of 80 files checked/)).toHaveTextContent("2,810 new usage events imported");
});

it("keeps discovery indeterminate and reports an interrupted import", async () => {
  const counts = { total_files: 0, checked_files: 0, imported_events: 0, skipped_files: 0 };
  const scan = vi.spyOn(hub, "getInitialScan").mockReturnValue({ ...counts, status: "discovering" });
  renderAppAt("/");
  expect(await screen.findByRole("progressbar")).not.toHaveAttribute("value");
  expect(screen.getByText("Finding local usage files…")).toBeVisible();
  scan.mockReturnValue({ ...counts, total_files: 50, checked_files: 12, status: "failed" });
  expect(await screen.findByText("Local scan stopped early", {}, { timeout: 2000 })).toBeVisible();
  expect(screen.queryByRole("progressbar")).toBeNull();
});

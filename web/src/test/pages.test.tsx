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
it("uses the local brand typefaces and preserves filters across activity destinations", async () => {
  const user = userEvent.setup();
  renderAppAt("/?range=7d&tool=codex&tool=claude_code&interval=hour&model=gpt-5");
  const nav = within(await screen.findByRole("navigation", { name: "Primary" }));
  expect(nav.getAllByRole("link").map((link) => link.textContent?.trim())).toEqual([
    "Overview",
    "Analytics",
    "Subscriptions",
    "Sessions",
    "Projects",
    "Machines",
    "Settings",
  ]);
  expect(
    screen.queryByRole("button", { name: /launch agent|resume session|send prompt|switch to light theme/i }),
  ).toBeNull();
  for (const name of ["geist", "space-grotesk", "ibm-plex-mono"]) expect(entry).toContain(name);
  for (const token of ["Space Grotesk", "IBM Plex Mono", "Geist", "tabular-nums", "--accent: #FF4925", "#08090A", "#F9F8F4"]) {
    expect(styles).toContain(token);
  }
  expect(styles).not.toContain("#F8F6EF");
  await user.click(nav.getByRole("link", { name: "Sessions" }));
  await waitFor(() => expect(calls("sessions").length).toBeGreaterThan(0));
  const filters = calls("sessions").at(-1)!;
  expect(filters.getAll("tool")).toEqual(["codex", "claude_code"]);
  expect(filters.get("range")).toBe("7d");
  expect(filters.get("model")).toBe("gpt-5");
  expect(filters.get("interval")).toBe("hour");
  cleanup();
  renderAppAt("/projects");
});

// Covers: R-NAV-3 R-DRILL-1
it("uses filter display names on reload and keeps each key for inspection and removal", async () => {
  const model = hub.getAttribution("model");
  model.rows[0].label = "Opus";
  const getAttribution = hub.getAttribution.bind(hub);
  vi.spyOn(hub, "getAttribution").mockImplementation((by, ...args) =>
    by === "model" ? model : getAttribution(by, ...args),
  );
  const filters = [
    ["machine_id", "mach-mbp-01", "Machine mbp-m4-max.local"],
    ["project", "/Users/aryank/dev/tokonomi", "Project dev/tokonomi"],
    ["project", "unattributed", "Project Unattributed"],
    ["model", model.rows[0].key, "Model Opus"],
    ["provider", "openrouter", "Provider OpenRouter"],
    ["subagents", "exclude", "Subagents Primary sessions only"],
  ];
  const query = new URLSearchParams(filters.map(([field, key]) => [field, key]));
  renderAppAt("/?" + query);
  for (const [, key, name] of filters) {
    const chip = await screen.findByRole("button", { name });
    expect(within(chip).getByTitle(key)).toBeVisible();
  }
  await userEvent.click(button("Project Unattributed"));
  await waitFor(() => expect(calls("overview").at(-1)?.getAll("project")).toEqual([filters[1][1]]));
  expect(calls("overview").at(-1)?.get("machine_id")).toBe("mach-mbp-01");
});

it("shows a selected hostname and keeps an unknown machine removable", async () => {
  const user = userEvent.setup();
  renderAppAt("/?machine_id=missing");
  await user.click(await screen.findByRole("button", { name: /Filters/ }));
  await user.click(await screen.findByRole("button", { name: /mbp-m4-max.local/ }));
  await user.click(button("Done"));
  expect(button("Machine mbp-m4-max.local")).toBeVisible();
  await user.click(button("Machine missing"));
  await waitFor(() => expect(calls("overview").at(-1)?.getAll("machine_id")).toEqual(["mach-mbp-01"]));
});

it("remembers both sidebar positions across page loads", async () => {
  const user = userEvent.setup();
  renderAppAt("/");
  await screen.findByRole("button", { name: "Toggle sidebar" });
  for (const collapsed of [true, false]) {
    await user.click(button("Toggle sidebar"));
    cleanup();
    document.documentElement.classList.toggle("narrow-rail", !collapsed);
    renderAppAt("/projects");
    await screen.findByRole("button", { name: "Toggle sidebar" });
    expect(document.documentElement.classList.contains("narrow-rail")).toBe(collapsed);
    expect(button("Toggle sidebar")).toHaveAttribute("aria-expanded", String(!collapsed));
  }
});

it("still toggles the sidebar when browser storage is unavailable", async () => {
  vi.spyOn(window, "localStorage", "get").mockImplementation(() => {
    throw new Error("Storage unavailable");
  });
  renderAppAt("/");
  await screen.findByRole("button", { name: "Toggle sidebar" });
  expect(document.documentElement).not.toHaveClass("narrow-rail");
  await userEvent.click(button("Toggle sidebar"));
  expect(document.documentElement).toHaveClass("narrow-rail");
});

// Covers: R-VIEW-5 R-VIEW-8 R-STYLE-3
it("shows model-rate value and available charges", async () => {
  const user = userEvent.setup();
  renderAppAt("/");
  expect(await screen.findByRole("heading", { name: "Usage over time" })).toBeVisible();
  expect(await screen.findByText("API-equivalent value", { selector: "dt" })).toBeVisible();
  expect(screen.getByText("Reported charges")).toBeVisible();
  expect(screen.getByText("$9.87")).toBeVisible();
  expect(screen.getByText(/claude-experimental-preview-202612/)).toBeVisible();
  expect(screen.getByTestId("sse-indicator")).toBeVisible();
  const activityCalls = calls("overview").length;
  await user.selectOptions(screen.getByRole("combobox", { name: /interval/i }), "hour");
  await waitFor(() => expect(calls("overview").length).toBeGreaterThan(activityCalls));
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
  expect(screen.getByRole("alert")).toHaveTextContent("HTTP 503");
  expect(screen.getByRole("alert")).not.toHaveTextContent("/api/v1/");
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

// Covers: R-NAV-3 R-SIGNIN-6
it("links the signed-in name to Account while preserving the activity scope", async () => {
  hub.auth.account.name = "Morgan Tan";
  renderAppAt("/analytics?range=7d&tool=codex&by=model");
  const rail = within(await screen.findByRole("complementary"));
  const profile = await rail.findByRole("link", { name: "Account for Morgan Tan" });
  expect(profile).toHaveTextContent("Morgan Tan");
  expect(rail.queryByText(hub.auth.account.email)).toBeNull();
  expect(rail.queryByTestId("sse-indicator")).toBeNull();
  expect(profile).toHaveAttribute("href", "/settings?range=7d&tool=codex&section=account");
  await userEvent.click(profile);
  expect(await screen.findByLabelText("Display name")).toHaveValue("Morgan Tan");
});

// Covers: R-NAV-1 R-NAV-3
it("restores focus after keyboard navigation and help without losing the current scope", async () => {
  const user = userEvent.setup();
  renderAppAt("/analytics?tool=codex");
  const menu = await screen.findByRole("button", { name: "Open navigation" });
  await user.click(menu);
  expect(screen.getByRole("link", { name: "Overview" })).toHaveFocus();
  await user.keyboard("{Escape}");
  expect(menu).toHaveFocus();
  expect(menu).toHaveAttribute("aria-expanded", "false");
  const help = button("Dashboard help");
  await user.click(help);
  expect(await screen.findByRole("dialog", { name: "Dashboard help" })).toBeVisible();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(help).toHaveFocus());
  expect(screen.getByRole("link", { name: "Sessions" })).toHaveAttribute(
    "href",
    "/sessions?tool=codex",
  );
});

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CatalogProvider } from "@/components/integrations/Catalog";
import { AnalyticsPage } from "@/pages/AnalyticsPage";
import { MachinesPage } from "@/pages/MachinesPage";
import { ProjectsPage } from "@/pages/ProjectsPage";
import { hubFetchMock } from "./hub-fetch";
import { hubFixture as hub } from "./hub-fixture";

const requests = vi.fn(hubFetchMock);

function mount(page: "analytics" | "projects" | "machines", params = "") {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: 60_000 } },
  });
  const Component = { analytics: AnalyticsPage, projects: ProjectsPage, machines: MachinesPage }[
    page
  ];
  render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={["/" + page + "?" + params]}>
        <CatalogProvider>
          <Component />
        </CatalogProvider>
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return userEvent.setup();
}

function lastQuery(resource: string) {
  const urls = requests.mock.calls.map(([u]) => new URL(String(u), "http://hub.test"));
  return urls.filter((u) => u.pathname === "/api/v1/" + resource).at(-1)?.searchParams;
}

beforeEach(() => {
  hub.reset();
  requests.mockReset().mockImplementation(hubFetchMock);
  vi.stubGlobal("fetch", requests);
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("Explore usage", () => {
  // Covers: R-VIEW-11 R-NAV-3
  it("switches all seven groupings without losing filters and shows exact values and shares", async () => {
    const user = mount("analytics", "range=7d&interval=hour&machine_id=box&machine_id=dev");
    expect(await screen.findByText("dev/tokonomi")).toBeInTheDocument();
    expect(screen.getByText("API-equivalent value")).toBeVisible();
    expect(screen.getByText("Tokens")).toBeVisible();
    expect(screen.getByText("Value share")).toBeVisible();
    expect(screen.getAllByText(/\d+(\.\d+)?%/).length).toBeGreaterThan(0);
    for (const [name, label] of [
      ["Project", "dev/tokonomi"],
      ["Model", "claude-opus-4-5"],
      ["Subagent", "Subagent Workers"],
      ["Machine", "workstation-nixos"],
      ["Provider", "OpenRouter"],
      ["Tool", "OpenAI Codex"],
      ["Day", null],
    ] as const) {
      await user.click(screen.getByRole("tab", { name }));
      expect(screen.getByRole("tab", { name })).toHaveAttribute("aria-selected", "true");
      if (label) expect(await screen.findByText(label)).toBeVisible();
      await waitFor(() => expect(lastQuery("attribution")?.get("by")).toBe(name.toLowerCase()));
      const query = lastQuery("attribution")!;
      expect(query.get("range")).toBe("7d");
      expect(query.get("interval")).toBe("hour");
      expect(query.getAll("machine_id")).toEqual(["box", "dev"]);
    }
    await user.click(screen.getByRole("tab", { name: "Project" }));
    expect(await screen.findByText("dev/tokonomi")).toBeVisible();
  });

  // Covers: R-VIEW-11 R-RANGE-2
  it("narrows only the chosen dimension even when a model row names one tool", async () => {
    const user = mount(
      "analytics",
      "by=model&range=7d&tool=codex&tool=claude_code&provider=gateway&subagents=only&machine_id=mach-mbp-01",
    );
    await user.click(await screen.findByText("claude-opus-4-5"));
    await waitFor(() => expect(lastQuery("sessions")?.get("model")).toBe("claude-opus-4-5"));
    const query = lastQuery("sessions")!;
    expect(query.getAll("tool")).toEqual(["codex", "claude_code"]);
    expect(query.get("machine_id")).toBe("mach-mbp-01");
    expect(query.get("provider")).toBe("gateway");
    expect(query.get("subagents")).toBe("only");
    expect(query.get("range")).toBe("7d");
    await user.click(screen.getByRole("tab", { name: "Subagent" }));
    await user.click(await screen.findByText("Subagent Workers"));
    await waitFor(() => expect(lastQuery("sessions")?.has("model")).toBe(false));
    expect(lastQuery("sessions")?.getAll("subagents")).toEqual(["only"]);
  });

  // Covers: R-VIEW-11 R-RANGE-2
  it.each([
    ["machine", "workstation-nixos", "machine_id", "mach-linux-02"],
    ["tool", "OpenAI Codex", "tool", "codex"],
    ["provider", "OpenRouter", "provider", "openrouter"],
    ["subagent", "Primary Sessions", "subagents", "exclude"],
  ])("expands %s rows into matching sessions", async (by, label, dimension, value) => {
    const user = mount("analytics", "by=" + by);
    await user.click(await screen.findByText(label));
    const table = await screen.findByRole("table", { name: "Sessions" });
    expect(within(table).getAllByRole("link").length).toBeGreaterThan(0);
    expect(lastQuery("sessions")?.getAll(dimension)).toEqual([value]);
  });

  // Covers: R-VIEW-11 R-STYLE-3
  it("labels token shares when usage has no rates", async () => {
    const result = hub.getAttribution("provider");
    const row = result.rows[0];
    Object.assign(row, { cost_nanodollars: 0, unpriced_events: row.event_count, share_bps: 10000 });
    result.total_cost_nanodollars = 0;
    vi.spyOn(hub, "getAttribution").mockReturnValue(result);
    const user = mount("analytics", "by=provider");
    expect(await screen.findByText("Token share")).toBeVisible();
    expect(screen.getByText("Unavailable")).toBeVisible();
    expect(screen.getByText("100.0%")).toBeVisible();
    await user.click(screen.getByText("OpenRouter"));
    await waitFor(() => expect(lastQuery("sessions")?.get("measure")).toBe("tokens"));
  });

  // Covers: R-VIEW-11 R-TIME-6
  it("restores the day range and filters after zooming into an uncached window", async () => {
    const user = mount("analytics", "by=day&range=30d&tool=codex&machine_id=box");
    const points = await screen.findAllByRole("button", { name: /Show sessions for/ });
    fireEvent.pointerDown(points[1], { button: 0, pointerId: 1 });
    fireEvent.pointerUp(points[4], { button: 0, pointerId: 1 });
    await waitFor(() => expect(lastQuery("attribution")?.has("since_us")).toBe(true));

    await screen.findByRole("region", { name: "Daily usage" });
    await user.click(await screen.findByRole("button", { name: "Undo zoom" }));
    await waitFor(() => expect(lastQuery("attribution")?.get("range")).toBe("30d"));
    const query = lastQuery("attribution")!;
    expect(query.has("since_us")).toBe(false);
    expect(query.has("until_us")).toBe(false);
    expect(query.get("tool")).toBe("codex");
    expect(query.get("machine_id")).toBe("box");
  });

  // Covers: R-VIEW-11 R-TIME-5 R-RANGE-4
  it("uses exact clipped bounds from a reporting day spanning a clock change", async () => {
    hub.config.reporting_time_zone = "America/Toronto";
    const response = hub.getAttribution("day");
    const start_us = Date.parse("2026-11-01T04:00:00Z") * 1000 + 1001;
    const end_us = Date.parse("2026-11-02T05:00:00Z") * 1000;
    response.rows = [
      { ...response.rows[0], key: "2026-11-01", label: "2026-11-01", start_us, end_us },
    ];
    vi.spyOn(hub, "getAttribution").mockReturnValue(response);
    const overview = hub.getOverview();
    overview.burn_series = [{
      ...overview.burn_series[0], start_us, end_us, total_nanodollars: 0, by_tool_nanodollars: {},
    }];
    vi.spyOn(hub, "getOverview").mockReturnValue({ ...overview, since_us: start_us, until_us: end_us });
    const user = mount("analytics", "by=day&range=30d&interval=hour&tool=codex&machine_id=box");
    await user.click(await screen.findByRole("button", { name: /^Show sessions for / }));
    await waitFor(() => expect(lastQuery("sessions")?.get("since_us")).toBe(String(start_us)));
    const query = lastQuery("sessions")!;
    expect(query.has("range")).toBe(false);
    expect(query.get("until_us")).toBe(String(end_us));
    expect(query.get("tool")).toBe("codex");
    expect(query.get("machine_id")).toBe("box");
    expect(query.get("interval")).toBe("hour");
  });

  // Covers: R-NAV-4 R-DRILL-1
  it("keeps the selected project visible while its session preview loads", async () => {
    let release!: () => void;
    const pause = new Promise<void>((resolve) => { release = resolve; });
    requests.mockImplementation(async (input, init) => {
      if (String(input).includes("/sessions?")) await pause;
      return hubFetchMock(input, init);
    });
    vi.spyOn(hub, "getSessions").mockReturnValue(hub.sessions.slice(0, 1));
    const user = mount("projects");
    const project = await screen.findByRole("button", { name: "Unattributed" });
    await user.click(project);
    expect((await screen.findByText("Loading sessions")).closest('[role="status"]')).toBeInTheDocument();
    expect(project).toBeVisible();
    expect(screen.queryByText("No matching sessions.")).toBeNull();
    release();
    expect(await screen.findByRole("link", { name: "View all sessions" })).toBeVisible();
    expect(screen.queryByText("Loading sessions")).toBeNull();
  });

  // Covers: R-VIEW-11 R-VIEW-12 R-DRILL-1
  it.each(["projects", "analytics"] as const)("labels the Unattributed project on %s", async (page) => {
    const user = mount(page, "by=project");
    await user.click(await screen.findByRole("button", { name: "Unattributed" }));
    await waitFor(() => expect(lastQuery("sessions")?.get("project")).toBe("unattributed"));
  });

  // Covers: R-VIEW-12 R-DRILL-1 R-STYLE-3
  it("keeps matching Windows paths on separate machines and preserves exact keys", async () => {
    const result = hub.getAttribution("project");
    const keys = ["local:mach-mbp-01:C:\\dev\\app", "local:mach-linux-02:C:\\dev\\app", "unattributed"];
    result.rows = keys.map((key) => ({ ...result.rows[0], key, label: key }));
    vi.spyOn(hub, "getAttribution").mockReturnValue(result);
    const user = mount("projects", "view=tree");
    const apps = await screen.findAllByRole("button", { name: /C:\\dev\\app · / });
    await waitFor(() => expect(apps[0]).toHaveAccessibleName(/mbp-m4-max.local/));
    expect(apps[1]).toHaveAccessibleName(/workstation-nixos/);
    expect(apps).toHaveLength(2);
    await user.click(apps[1]);
    await waitFor(() => expect(lastQuery("sessions")?.get("project")).toBe(keys[1]));
    expect(screen.getByText("Unattributed")).toBeVisible();
  });

  // Covers: R-VIEW-12 R-DRILL-1
  it("separates direct activity from descendants and keeps filters when drilling in", async () => {
    const result = hub.getAttribution("project");
    const keys = ["local:mac:~/Pipeline", "local:mac:~/Pipeline/Studio", "git.test/org/Studio"];
    result.rows = keys.map((key) => ({ ...result.rows[0], key, total_tokens: 100, label: key }));
    vi.spyOn(hub, "getAttribution").mockReturnValue(result);
    const user = mount("projects", "tool=codex");
    const toggle = screen.getByRole("button", { name: "Group by folder" });
    await user.click(toggle);
    const folder = await screen.findByRole("button", { name: /Pipeline · mac/ });
    expect(folder).toHaveAttribute("aria-expanded", "false");
    expect(within(folder.closest("tr")!).getByText("200")).toBeVisible();
    expect(screen.queryByText("This folder")).toBeNull();
    expect(screen.getByText("Git repositories")).toBeVisible();
    await user.click(folder);
    await user.click(screen.getByText("This folder"));
    await waitFor(() => expect(lastQuery("sessions")?.get("project")).toBe(keys[0]));
    await user.click(screen.getByText("Studio"));
    await waitFor(() => expect(lastQuery("sessions")?.get("project")).toBe(keys[1]));
    expect(lastQuery("sessions")?.get("tool")).toBe("codex");
    await user.click(toggle);
    expect(screen.queryByText("This folder")).toBeNull();
    await user.click(toggle);
    expect(screen.getByRole("button", { name: /Studio · mac/ })).toHaveAttribute("aria-expanded", "true");
    await user.click(screen.getByRole("button", { name: "Collapse all" }));
    expect(screen.queryByText("This folder")).toBeNull();
    expect(screen.queryByText("Studio")).toBeNull();
    await user.click(screen.getByRole("button", { name: /Pipeline · mac/ }));
    expect(screen.getByText("This folder")).toBeVisible();
  });

  // Covers: R-VIEW-12 R-DRILL-1 R-STYLE-3
  it("shows exact folder value and share, finds hidden projects and links to scoped sessions", async () => {
    const result = hub.getAttribution("project");
    const path = "local:mach-mbp-01:~/Developer/Projects";
    const value = 10_000_000_004_999_999n;
    result.total_cost_nanodollars = (value + 1n) * 2n;
    result.rows = ["Studio", "Notes"].map((label, i) => ({
      ...result.rows[i], label, key: path + "/" + label,
      cost_nanodollars: i ? 1n : value, unpriced_events: i,
    }));
    vi.spyOn(hub, "getAttribution").mockReturnValue(result);
    vi.spyOn(hub, "getSessions").mockReturnValue(hub.sessions.slice(0, 4));
    const user = mount("projects", "view=tree&range=7d&tool=codex&tool=claude_code");
    const folder = await screen.findByRole("button", { name: /Developer.*mbp-m4-max/ });
    const totals = within(folder.closest("tr")!);
    expect(totals.getByText("$10,000,000.01 (partial)")).toBeVisible();
    expect(totals.getByText("50.0%")).toBeVisible();
    expect(screen.queryByText("Studio")).toBeNull();
    const search = screen.getByRole("searchbox");
    await user.type(search, "STUDIO");
    await user.click(screen.getByText("Studio"));
    expect(await screen.findByText("Value share of Studio")).toBeVisible();
    const link = screen.getByRole("link", { name: "View all sessions" });
    const url = new URL((link as HTMLAnchorElement).href);
    expect(url.pathname).toBe("/sessions");
    expect(url.searchParams.get("project")).toBe(path + "/Studio");
    expect(url.searchParams.getAll("tool")).toEqual(["codex", "claude_code"]);
    expect(url.searchParams.get("range")).toBe("7d");
    expect(screen.getAllByRole("link")).toHaveLength(4);
    await user.clear(search);
    expect(screen.getByRole("button", { name: /Developer.*mbp-m4-max/ })).toHaveAttribute("aria-expanded", "false");
  });

  // Covers: R-VIEW-12 R-DRILL-1 R-STYLE-3
  it("keeps equal project labels distinct and drills into their full keys across machines", async () => {
    const result = hub.getAttribution("project");
    const keys = ["git.test/org/repo", "local:dev:~/org/repo"];
    result.rows = keys.map((key, i) => ({
      ...result.rows[i],
      key,
      label: "org/repo",
      cost_nanodollars: i ? 42 : 10_000_000_004_999_999n,
    }));
    vi.spyOn(hub, "getAttribution").mockReturnValue(result);
    const user = mount("projects", "since_us=10&until_us=35&tool=codex&tool=claude_code");
    const rows = await screen.findAllByText("org/repo");
    expect(rows).toHaveLength(2);
    expect(screen.getByText("$10,000,000.00")).toBeVisible();
    for (const key of keys) {
      const trigger = screen.getByText(key);
      expect(trigger).toBeVisible();
      await user.click(trigger);
      await waitFor(() => expect(lastQuery("sessions")?.getAll("project")).toEqual([key]));
      const query = lastQuery("sessions")!;
      expect(query.get("since_us")).toEqual("10");
      expect(query.get("until_us")).toEqual("35");
      expect(query.getAll("tool")).toEqual(["codex", "claude_code"]);
      expect(query.has("machine_id")).toBe(false);
    }
    expect(lastQuery("attribution")?.get("by")).toEqual("project");
  });

  // Covers: R-VIEW-11 R-NAV-4
  it("retries a failed breakdown and distinguishes an empty selection", async () => {
    vi.spyOn(hub, "getAttribution")
      .mockImplementationOnce(() => {
        throw new Error("not available");
      })
      .mockReturnValueOnce({
        group_by: "project",
        range: "7d",
        total_tokens: 0,
        total_cost_nanodollars: 0,
        rows: [],
      });
    const user = mount("analytics", "range=7d");
    await user.click(await screen.findByRole("button", { name: "Retry" }));
    expect(await screen.findByText(/No.*activity/i)).toBeVisible();
    expect(screen.getByRole("tab", { name: "Model" })).toBeVisible();
  });
});

describe("Machines", () => {
  // Covers: R-VIEW-13 R-RANGE-2
  it("keeps enrollment status and telemetry visible for machines without matching activity", async () => {
    const remote = hub.machines[1];
    Object.assign(remote, {
      event_count: 0,
      total_tokens: 0,
      cost_nanodollars: 0,
      active_tools: [],
    });
    mount("machines", "range=90d&tool=codex&tool=claude_code&subagents=exclude");
    const row = within((await screen.findByText(remote.hostname)).closest("tr")!);
    expect(row.getByText("Online")).toBeVisible();
    expect(row.getByText(/Linux 6\.12/)).toHaveTextContent("x86_64");
    expect(row.getByText(/0\.4\.2/)).toBeVisible();
    expect(row.getByText(/ago/)).toBeVisible();
    expect(row.getByText(/no tools allowed/i)).toBeVisible();
    const local = within(screen.getByText(hub.machines[0].hostname).closest("tr")!);
    expect(await local.findByText(/1 scan error/i)).toHaveAttribute("title", "OpenCode");
    expect(row.getByText("$0.00")).toBeVisible();
    const query = lastQuery("machines")!;
    expect(query.get("range")).toBe("90d");
    expect(query.getAll("tool")).toEqual(["codex", "claude_code"]);
    expect(query.get("subagents")).toBe("exclude");
  });

  // Covers: R-VIEW-13 R-AUTH-1 R-AUTH-8 R-AUTH-14
  it("identifies destination and history sync defaults, revokes only after confirmation and allows re-enrollment", async () => {
    const user = mount("machines");
    const local = within((await screen.findByText("mbp-m4-max.local")).closest("tr")!);
    expect(local.queryByRole("button", { name: /Revoke|Re-enroll/ })).toBeNull();
    await user.click(screen.getByRole("button", { name: /Add Machine/i }));
    const dialog = within(await screen.findByRole("dialog"));
    const command = await dialog.findByTestId("join-command-text");
    expect(command.textContent).toMatch(/^tokonomi agent enroll https:\/\/.+ tkj_/);
    expect(dialog.getByText("https://hub.tokonomi.ts.net")).toBeVisible();
    expect(dialog.getByText(/expires in 15 minutes/i)).toBeVisible();
    expect(dialog.getByText(/eligible prior usage and original transcripts/i)).toHaveTextContent(
      /by default.*credentials/i,
    );
    await user.click(dialog.getByRole("button", { name: "Done" }));
    const machine = hub.machines[1];
    const remote = within(screen.getByText(machine.hostname).closest("tr")!);
    await user.click(remote.getByRole("button", { name: "Revoke" }));
    const confirmation = within(await screen.findByRole("dialog"));
    expect(confirmation.getByText(new RegExp(machine.hostname))).toBeVisible();
    expect(confirmation.getByText(/history/i)).toBeVisible();
    expect(confirmation.getByText(/join tokens/i)).toBeVisible();
    expect(machine.revoked_at).toBeNull();
    await user.click(confirmation.getByRole("button", { name: /Confirm revoke/i }));
    await waitFor(() => expect(remote.getByText("Revoked")).toBeVisible());
    await user.click(remote.getByRole("button", { name: "Re-enroll" }));
    await screen.findByTestId("join-command-text");
    expect(screen.getByText("--force")).toBeVisible();
    const join = requests.mock.calls.filter(([, init]) => init?.method === "POST").at(-1);
    expect(JSON.parse(String(join?.[1]?.body))).toEqual({ machine_id: machine.machine_id });
    expect(machine.revoked_at).not.toBeNull();
  });

  // Covers: R-VIEW-13 R-CFG-33
  it("marks a loopback destination and never leaves an old command visible after a failure", async () => {
    hub.config.hub.server.url = "http://127.0.0.1:7742";
    const user = mount("machines");
    const add = await screen.findByRole("button", { name: /Add machine/i });
    await user.click(add);
    await screen.findByTestId("join-command-text");
    expect(screen.getByText(/loopback/i)).toBeVisible();
    await user.click(screen.getByRole("button", { name: "Done" }));
    vi.spyOn(hub, "createJoinToken").mockImplementationOnce(() => {
      throw new Error("Cannot issue command");
    });
    await user.click(add);
    expect(await screen.findByRole("alert")).toHaveTextContent(/command/i);
    expect(screen.queryByTestId("join-command-text")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByTestId("join-command-text")).toBeVisible();
  });

  // Covers: R-VIEW-13 R-AUTH-15
  it("keeps the machine active and surfaces a failed revocation in the confirmation", async () => {
    const user = mount("machines");
    const machine = hub.machines[1];
    const remote = within((await screen.findByText(machine.hostname)).closest("tr")!);
    await user.click(remote.getByRole("button", { name: "Revoke" }));
    vi.spyOn(hub, "revokeMachine").mockImplementationOnce(() => {
      throw new Error("Revoke failed");
    });
    await user.click(screen.getByRole("button", { name: /Confirm revoke/i }));
    expect(await screen.findByRole("alert")).toHaveTextContent(/Revoke failed/);
    expect(machine.revoked_at).toBeNull();
    expect(remote.queryByText("Revoked")).toBeNull();
  });
});

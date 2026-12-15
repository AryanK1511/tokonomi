import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { CatalogProvider } from "@/components/integrations/Catalog";
import { SessionRows } from "@/components/sessions/SessionRows";
import { SessionDetailPage } from "@/pages/SessionDetailPage";
import { SessionsPage } from "@/pages/SessionsPage";
import { hubFetchMock } from "./hub-fetch";
import { hubFixture } from "./hub-fixture";

const fetchMock = vi.fn(hubFetchMock);
const search = "Search sessions and transcripts";

function open(path: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: 60000 } } });
  render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[path]}>
        <CatalogProvider>
          <Routes>
            <Route
              path="/"
              element={<SessionRows sessions={[hubFixture.sessions[0]]} showShares measure="tokens" />}
            />
            <Route path="/sessions" element={<SessionsPage />} />
            <Route path="/sessions/:machineId/:sessionId" element={<SessionDetailPage />} />
          </Routes>
        </CatalogProvider>
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return userEvent.setup();
}

beforeEach(() => {
  hubFixture.reset();
  fetchMock.mockReset();
  vi.stubGlobal("fetch", fetchMock);
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function withChild() {
  const root = hubFixture.sessions[0];
  const child = {
    ...root,
    session_id: "worker-1",
    parent_session_id: root.session_id,
    total_tokens: 640,
    cost_nanodollars: 550_000_000,
    subagent_count: 0,
  };
  root.contributions = [child];
  root.share_bps = 6250;
  hubFixture.sessions.push(child);
  hubFixture.transcripts[`${child.machine_id}::${child.tool}::${child.session_id}`] = [
    { turn_index: 0, role: "user", timestamp: null, content: "Look at the database" },
    { turn_index: 1, role: "tool_call", timestamp: null, content: "query needle" },
    { turn_index: 2, role: "tool_result", timestamp: null, content: "Before the result" },
    {
      turn_index: 3,
      role: "assistant",
      timestamp: null,
      content: "<img src=x> <mark>literal</mark> Needle found",
    },
    { turn_index: 4, role: "user", timestamp: null, content: "After the result" },
  ];
  return child;
}

// Covers: R-VIEW-15 R-VIEW-16 R-NAV-3 R-DRILL-4 R-DRILL-5
it("finds child-only matches, opens the exact turn and preserves the search and repeated filters", async () => {
  withChild();
  hubFixture.matchesTruncated = true;
  const user = open("/sessions?tool=codex&tool=claude_code&machine_id=mach-mbp-01&range=7d");
  await user.type(screen.getByRole("searchbox", { name: search }), "needle");
  await user.click(await screen.findByRole("button", { name: /2 matches/i }));
  expect(screen.getByText(/more matches may exist/i)).toBeInTheDocument();
  const hit = screen.getByRole("link", { name: /Needle found/i });
  expect(hit.querySelector("mark")).toHaveTextContent("Needle");
  expect(hit.querySelector("img")).toBeNull();
  expect(hit).toHaveTextContent("<mark>literal</mark>");
  const path = new URL((hit as HTMLAnchorElement).href);
  expect(path.pathname).toBe("/sessions/mach-mbp-01/worker-1");
  expect(path.searchParams.getAll("tool")).toEqual(["codex", "claude_code"]);
  expect(path.searchParams.get("session_tool")).toBe("claude_code");
  expect(path.searchParams.get("turn")).toBe("3");
  await user.click(hit);
  const log = await screen.findByRole("region", { name: "Transcript" });
  await waitFor(() =>
    expect(log.querySelector('[aria-current="true"] mark')).toHaveTextContent("Needle"),
  );
  expect(within(log).getByText("Before the result")).toBeInTheDocument();
  expect(within(log).getByText("After the result")).toBeInTheDocument();
  await user.click(within(log).getByRole("button", { name: "Previous match" }));
  expect(log.querySelector('[aria-current="true"]')).toHaveTextContent("query needle");
  await user.click(within(log).getByRole("button", { name: "Next match" }));
  expect(log.querySelector('[aria-current="true"]')).toHaveTextContent("Needle found");
  await user.click(screen.getByRole("link", { name: "Back to Sessions" }));
  expect(await screen.findByRole("searchbox", { name: search })).toHaveValue("needle");
  expect(await screen.findByRole("button", { name: /2 matches/i })).toBeInTheDocument();
  expect(fetchMock.mock.calls.some(([url]) => String(url).includes("/traces/search"))).toBe(false);
});

// Covers: R-VIEW-14 R-VIEW-15 R-NAV-4
it("keeps metadata-only sessions discoverable with analysis when the transcript is missing", async () => {
  const session = hubFixture.sessions.find((s) => !s.has_traces)!;
  const user = open("/sessions?q=" + session.session_id);
  const link = await screen.findByRole("link", { name: session.session_id });
  expect(screen.getByText(/metadata match/i)).toBeInTheDocument();
  await user.click(link);
  expect(await screen.findByText(/no transcript available/i)).toBeInTheDocument();
  expect(screen.getByRole("heading", { name: "Activity timeline" })).toBeInTheDocument();
  expect(screen.getByText("Session lifetime")).toBeInTheDocument();
});

// Covers: R-VIEW-10 R-VIEW-14 R-VIEW-16 R-VIEW-17 R-STYLE-3
it("scopes deletion to the opened tool, refreshes search and retains lifetime usage", async () => {
  const root = hubFixture.sessions[0];
  const copy = { ...root, tool: "codex" };
  hubFixture.sessions.push(copy);
  hubFixture.transcripts[`${root.machine_id}::codex::${root.session_id}`] = [
    { turn_index: 0, role: "user", timestamp: null, content: "unique phrase" },
  ];
  hubFixture.skippedChunks = 2;
  const user = open("/sessions?q=unique");
  await user.click(await screen.findByRole("link", { name: root.session_id }));
  expect(await screen.findByText(/incomplete transcript/i)).toBeInTheDocument();
  expect(screen.getByText("Session lifetime")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Delete transcript" }));
  const dialog = screen.getByRole("dialog");
  expect(dialog).toHaveTextContent(root.session_id);
  expect(dialog).toHaveTextContent(root.machine_hostname);
  expect(dialog).toHaveTextContent(/codex/i);
  expect(fetchMock.mock.calls.some(([, init]) => init?.method === "DELETE")).toBe(false);
  await user.click(within(dialog).getByRole("button", { name: "Delete transcript" }));
  expect(await screen.findByText(/no transcript available/i)).toBeInTheDocument();
  expect(screen.getByText("Session lifetime")).toBeInTheDocument();
  const deletes = fetchMock.mock.calls.filter(([, init]) => init?.method === "DELETE");
  expect(deletes).toHaveLength(1);
  expect(JSON.parse(String(deletes[0][1]?.body))).toEqual({
    machine_id: root.machine_id,
    session_id: root.session_id,
    tool: "codex",
  });
  expect(root.has_traces).toBe(true);
  expect(copy.has_traces).toBe(false);
  await user.click(screen.getByRole("link", { name: "Back to Sessions" }));
  expect(await screen.findByText(/no matching sessions/i)).toBeInTheDocument();
});

// Covers: R-NAV-4 R-VIEW-14 R-VIEW-16
it("retries a failed list with the keyword intact and keeps analytics on a stale snippet", async () => {
  const item = hubFixture.sessions[0];
  let fail = true;
  fetchMock.mockImplementation(async (input, init) => {
    if (fail && String(input).includes("/sessions?")) {
      fail = false;
      return new Response(null, { status: 503 });
    }
    if (String(input).includes("/traces/sessions/")) return new Response(null, { status: 404 });
    return hubFetchMock(input, init);
  });
  const user = open("/sessions?q=" + item.session_id);
  await user.click(await screen.findByRole("button", { name: "Retry" }));
  expect(screen.getByRole("searchbox", { name: search })).toHaveValue(item.session_id);
  await user.click(await screen.findByRole("link", { name: item.session_id }));
  expect(await screen.findByText(/no transcript available/i)).toBeInTheDocument();
  expect(screen.getByRole("heading", { name: "Activity timeline" })).toBeInTheDocument();
  await user.click(screen.getByText(/3 subagents/i));
  expect(screen.getByText("Codebase Explorer (read-only)")).toBeVisible();
});

// Covers: R-VIEW-9 R-VIEW-10 R-DRILL-3 R-STYLE-3
it("keeps the exact spike, measure, filters and contribution distinct from all-time usage", async () => {
  const child = withChild();
  const path =
    "/?range=30d&interval=hour&measure=tokens&bucket_start_us=0&frozen_since_us=0&frozen_until_us=3600000000&tool=claude_code";
  const user = open(path);
  expect(screen.getByText("62.5%")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: /subagents/i }));
  const link = screen.getByRole("link", { name: child.session_id });
  await user.click(link);
  expect(await screen.findByText("Selected interval")).toBeInTheDocument();
  expect(screen.getByText("Session lifetime")).toBeInTheDocument();
  const back = screen.getByRole("link", { name: "Back to Overview" });
  expect(back).toHaveAttribute("href", path);
  await user.click(back);
  expect(screen.getByText("62.5%")).toBeInTheDocument();
});

// Covers: R-VIEW-5 R-VIEW-9 R-VIEW-14 R-STYLE-3
it("keeps missing child prices distinct from the group and preserves large exact totals", async () => {
  const child = withChild();
  child.unpriced_events = child.event_count;
  child.cost_nanodollars = 0;
  const group = hubFixture.sessions[0];
  group.cost_nanodollars = 18_446_744_073_705_000_000n;
  group.unpriced_events = 1;
  const user = open("/?measure=cost");
  expect(screen.getByText("$18,446,744,073.71 (partial)")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: /subagents/i }));
  const contributions = screen.getByRole("list", { name: "Contributing sessions" });
  expect(within(contributions).getByText("Unavailable")).toBeVisible();
  expect(within(contributions).queryByText("$0.00")).toBeNull();
  await user.click(within(contributions).getByRole("link", { name: child.session_id }));
  const row = await screen.findByRole("row", { name: /selected range/i });
  expect(row).toHaveTextContent("Missing rates");
  expect(row).toHaveTextContent("Unavailable");
});

// Covers: R-VIEW-5 R-VIEW-14 R-NAV-4
it("separates a reported zero from a missing charge and retries only the failed transcript", async () => {
  const s = hubFixture.sessions[1];
  let fail = true;
  fetchMock.mockImplementation(async (input, init) => {
    if (fail && String(input).includes("/traces/sessions/")) {
      fail = false;
      return new Response(null, { status: 503 });
    }
    return hubFetchMock(input, init);
  });
  const user = open(`/sessions/${s.machine_id}/${s.session_id}?session_tool=${s.tool}`);
  const retry = await screen.findByRole("button", { name: "Retry" });
  const timeline = screen.getByRole("region", { name: "Activity timeline" });
  const [first, second] = within(timeline).getAllByRole("listitem");
  await user.click(first.querySelector("summary")!);
  expect(first).toHaveTextContent("Actual spend$0.00");
  expect(first).not.toHaveTextContent("Estimated API spend");
  await user.click(second.querySelector("summary")!);
  expect(second).toHaveTextContent("Actual spendUnavailable");
  expect(second).toHaveTextContent("Estimated API spend$");
  await user.click(retry);
  await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  expect(fetchMock.mock.calls.filter(([url]) => String(url).includes("/traces/sessions/"))).toHaveLength(
    2,
  );
  expect(fetchMock.mock.calls.filter(([url]) => String(url).includes("/v1/sessions/"))).toHaveLength(1);
});

// Covers: R-VIEW-15 R-VIEW-16 R-NAV-3
it("focuses the exact hit in long tool output and allows reading outside the initial window", async () => {
  const child = withChild();
  const key = `${child.machine_id}::${child.tool}::${child.session_id}`;
  hubFixture.transcripts[key] = Array.from({ length: 80 }, (_, i) => ({
    role: "tool_result",
    turn_index: i,
    timestamp: null,
    content: i === 53 ? "tool output\n".repeat(200) + "needle" : `context ${i}`,
  }));
  const scrolled: Element[] = [];
  const scroll = HTMLElement.prototype.scrollIntoView;
  HTMLElement.prototype.scrollIntoView = function () {
    scrolled.push(this);
  };
  try {
    const user = open(
      `/sessions/${child.machine_id}/${child.session_id}?session_tool=${child.tool}&q=needle&turn=53`,
    );
    const match = await screen.findByText("needle", { selector: "mark" });
    expect(scrolled).toContain(match);
    expect(match.closest("li")).toHaveFocus();
    expect(screen.getByText("context 52")).toBeVisible();
    expect(screen.queryByText("context 79")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Show later turns" }));
    expect(screen.getByText("context 79")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "Show earlier turns" }));
    expect(screen.getByText("context 20")).toBeVisible();
  } finally {
    HTMLElement.prototype.scrollIntoView = scroll;
  }
});

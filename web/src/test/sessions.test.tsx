import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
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

function open(
  path: string,
  client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: 60000 } } }),
) {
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

// Covers: R-NAV-3 R-VIEW-15
it("keeps rapid edits intact and clears the search from session links", async () => {
  const requests = vi.spyOn(hubFixture, "getSessions");
  const user = open("/sessions?range=all");
  const input = screen.getByRole<HTMLInputElement>("searchbox", { name: search });
  act(() => {
    for (const char of "ListAgents") {
      fireEvent.change(input, { target: { value: input.value + char } });
    }
  });
  expect(input).toHaveValue("ListAgents");
  await waitFor(() => expect(requests.mock.lastCall?.[0].get("q")).toBe("ListAgents"));
  await user.click(screen.getByRole("button", { name: "Clear search" }));
  expect(input).toHaveValue("");
  const link = await screen.findByRole("link", { name: hubFixture.sessions[0].session_id });
  expect(link.getAttribute("href")).not.toContain("q=");
  fireEvent.change(input, { target: { value: "cancelled" } });
  fireEvent.click(screen.getByRole("button", { name: "Clear search" }));
  expect(requests.mock.calls.some(([params]) => params.get("q") === "cancelled")).toBe(false);
  await user.click(input);
  await user.paste("pasted text");
  expect(input).toHaveValue("pasted text");
  await waitFor(() => expect(requests.mock.lastCall?.[0].get("q")).toBe("pasted text"));
});

// Covers: R-VIEW-9 R-VIEW-15
it("keeps large results navigable without mounting every session up front", async () => {
  const sessions = Array.from({ length: 104 }, (_, i) => ({
    ...hubFixture.sessions[0],
    session_id: "batch-" + (i + 1),
    contributions: [],
  }));
  vi.spyOn(hubFixture, "getSessions").mockReturnValue(sessions);
  const user = open("/sessions");
  expect(await screen.findByText("104 sessions")).toBeVisible();
  expect(screen.getByText("batch-100")).toBeVisible();
  expect(screen.queryByText("batch-101")).toBeNull();
  await user.click(screen.getByRole("button", { name: /Show more sessions/ }));
  expect(screen.getByText("batch-101")).toHaveFocus();
  expect(screen.getByText("batch-104")).toBeVisible();
  expect(screen.queryByText(/Show more sessions/)).toBeNull();
  expect(
    fetchMock.mock.calls.filter(([url]) => String(url).includes("/api/v1/sessions")),
  ).toHaveLength(1);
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
  expect(first).toHaveTextContent("Reported charges$0.00");
  expect(first).not.toHaveTextContent("Estimated API spend");
  await user.click(second.querySelector("summary")!);
  expect(second).not.toHaveTextContent("Reported charges");
  expect(second).not.toHaveTextContent("Estimated API spend");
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

// Covers: R-VIEW-10 R-NAV-3 R-DRILL-3
it("refreshes the exact interval after a pricing change, even when the link supplied a snapshot", async () => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const root = hubFixture.sessions[0];
  const path =
    "/?range=all&interval=auto&measure=cost&bucket_start_us=0&frozen_since_us=0&frozen_until_us=3600000000&frozen_interval=month&tool=claude_code&tool=codex";
  root.cost_nanodollars = 2_000_000_000;
  const user = open(path, client);
  await user.click(screen.getByRole("link", { name: root.session_id }));
  const interval = await screen.findByRole("row", { name: /selected interval/i });
  expect(interval).toHaveTextContent("$2.00");
  root.cost_nanodollars = 4_500_000_000;
  await act(async () => {
    await client.invalidateQueries();
  });
  await waitFor(() =>
    expect(screen.getByRole("row", { name: /session lifetime/i })).toHaveTextContent("$4.50"),
  );
  expect(interval).toHaveTextContent("$4.50");
  expect(interval).toHaveTextContent("Includes subagents");
  const requests = fetchMock.mock.calls
    .map(([url]) => new URL(String(url), "http://hub.test"))
    .filter(({ pathname }) => pathname === "/api/v1/sessions");
  const params = requests.at(-1)!.searchParams;
  expect(params.get("bucket_start_us")).toBe("0");
  expect(params.get("since_us")).toBe("0");
  expect(params.get("until_us")).toBe("3600000000");
  expect(params.get("interval")).toBe("month");
  expect(params.get("measure")).toBe("cost");
  expect(params.has("range")).toBe(false);
  expect(params.getAll("tool")).toEqual(["claude_code", "codex"]);
  expect(screen.getByRole("link", { name: "Back to Overview" })).toHaveAttribute("href", path);
});

// Covers: R-VIEW-10 R-VIEW-14 R-NAV-4
it("uses the current child contribution and keeps lifetime usage on failed or empty interval refreshes", async () => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const child = withChild();
  const root = hubFixture.sessions[0];
  const currentChild = { ...child, total_tokens: 19, cost_nanodollars: 125_000_000 };
  const sessions = vi
    .spyOn(hubFixture, "getSessions")
    .mockReturnValue([{ ...root, contributions: [currentChild] }]);
  const user = open("/?bucket_start_us=0&frozen_since_us=0&frozen_until_us=3600000000", client);
  await user.click(screen.getByRole("button", { name: /subagents/i }));
  await user.click(screen.getByRole("link", { name: child.session_id }));
  const interval = await screen.findByRole("row", { name: /selected interval/i });
  expect(within(interval).getByRole("cell", { name: "19" })).toBeVisible();
  expect(interval).toHaveTextContent("$0.13");
  expect(interval).not.toHaveTextContent("Includes subagents");
  expect(screen.getByRole("row", { name: /session lifetime/i })).toHaveTextContent("640");
  fetchMock.mockImplementation((input, init) =>
    String(input).startsWith("/api/v1/sessions?")
      ? Promise.resolve(new Response(null, { status: 503 }))
      : hubFetchMock(input, init),
  );
  await act(async () => {
    await client.invalidateQueries();
  });
  expect(await screen.findByRole("alert")).toHaveTextContent(/couldn’t restore the selection/i);
  expect(screen.queryByText("Selected interval")).toBeNull();
  fetchMock.mockImplementation(hubFetchMock);
  sessions.mockReturnValue([]);
  await user.click(screen.getByRole("button", { name: "Retry" }));
  expect(await screen.findByText(/no usage in this interval/i)).toBeVisible();
  expect(screen.queryByText("Selected interval")).toBeNull();
  expect(screen.getByRole("row", { name: /session lifetime/i })).toHaveTextContent("640");
});

// Covers: R-VIEW-15 R-VIEW-16 R-DRILL-5
it("highlights a tool name found in the index when the arguments do not contain it", async () => {
  const root = hubFixture.sessions[0];
  const key = [root.machine_id, root.tool, root.session_id].join("::");
  hubFixture.transcripts[key] = [
    { turn_index: 0, role: "user", timestamp: null, content: "Check the module" },
    {
      turn_index: 1,
      role: "tool_call",
      tool_name: "Read",
      timestamp: null,
      content: '{"file_path":"demo.rs"}',
    },
  ];
  vi.spyOn(hubFixture, "getSessions").mockReturnValue([
    {
      ...root,
      matches: [
        {
          session_id: root.session_id,
          turn_index: 1,
          role: "tool_call",
          snippet: 'Read {"file_path":"demo.rs"}',
        },
      ],
    },
  ]);
  const user = open("/sessions?q=read");
  await user.click(await screen.findByRole("button", { name: /1 match/i }));
  await user.click(screen.getByRole("link", { name: /demo\.rs/i }));
  const log = await screen.findByRole("region", { name: "Transcript" });
  const tool = await within(log).findByText("Read");
  expect(tool.tagName).toBe("MARK");
  expect(tool.closest("li")).toHaveAttribute("aria-current", "true");
  expect(tool.closest("li")).toHaveTextContent('{"file_path":"demo.rs"}');
});

// Covers: R-VIEW-10 R-NAV-3
it("restores a bookmarked interval at Overview with the original filters and default token measure", async () => {
  const root = hubFixture.sessions[0];
  const query = "bucket_start_us=0&frozen_since_us=0&frozen_until_us=3600000000&tool=claude_code";
  open(
    "/sessions/" +
      root.machine_id +
      "/" +
      root.session_id +
      "?" +
      query +
      "&session_tool=" +
      root.tool,
  );
  await screen.findByText("Selected interval");
  expect(screen.getByRole("link", { name: "Back to Overview" })).toHaveAttribute(
    "href",
    "/?" + query,
  );
  const selection = fetchMock.mock.calls.find(([url]) =>
    String(url).startsWith("/api/v1/sessions?"),
  );
  expect(new URL(String(selection?.[0]), "http://hub.test").searchParams.get("measure")).toBe(
    "tokens",
  );
});

// Covers: R-VIEW-9 R-VIEW-15
it("shows a saved title and still opens the original session ID", async () => {
  const session = { ...hubFixture.sessions[0], title: "Review checkout" };
  vi.spyOn(hubFixture, "getSessions").mockReturnValue([session]);
  open("/sessions");
  const link = await screen.findByRole("link", { name: session.title });
  const row = within(link.closest("tr")!);
  expect(await row.findAllByRole("img", { name: "Claude Code logo" })).toHaveLength(2);
  expect(link).toHaveAttribute("title", session.session_id);
  expect(link.getAttribute("href")).toContain(session.session_id);
});

// Covers: R-TITLE-9
it.each(["Fix the query", undefined])("keeps the original ID accessible for title %s", async (title) => {
  const session = hubFixture.sessions[0];
  session.title = title;
  const user = open("/sessions");
  const link = await screen.findByRole("link", { name: title ?? session.session_id });
  expect(link.getAttribute("href")).toContain(session.session_id);
  await user.click(link);
  const heading = await screen.findByRole("heading", { level: 1 });
  if (title) expect(heading).toHaveTextContent(title);
  expect(within(heading.closest("header")!).getByText(session.session_id, { exact: false })).toBeVisible();
});

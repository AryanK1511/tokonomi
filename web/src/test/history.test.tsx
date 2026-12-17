import { act, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { MachineProgress, ProgressResponse } from "@/api/hub/progress";
import { hubFetchMock } from "./hub-fetch";
import { hubFixture as hub } from "./hub-fixture";
import { renderAppAt } from "./render-app";

const requests = vi.fn(hubFetchMock);
const progress: { getProgress(): ProgressResponse } = hub;
const partial = /(?:totals?|usage).*(?:partial|incomplete|still importing)|(?:importing|partial|incomplete).*(?:usage|totals?)/i;

beforeEach(() => {
  hub.reset();
  localStorage.clear();
  requests.mockClear();
  vi.stubGlobal("fetch", requests);
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function report(index: number, processed: number, total: number, traces: number): MachineProgress {
  const { machine_id, status } = hub.machines[index];
  const usage = { processed, total };
  const capture = { processed: traces, total };
  return {
    machine_id, status, usage, capture, updated_at_us: Date.now() * 1000,
    tools: { codex: { usage, capture, indexing: "running" } },
  };
}

function overview(tokens: number) {
  const data = hub.getOverview("30d", ["codex"]);
  data.total_tokens = {
    input_tokens: tokens, output_tokens: 0, thinking_tokens: 0,
    cache_read_tokens: 0, cache_write_5m_tokens: 0, cache_write_1h_tokens: 0,
  };
  data.by_tool[0].tokens = data.total_tokens;
  data.burn_series = [{
    ...data.burn_series[0], total_tokens: tokens, by_tool_tokens: { codex: tokens },
  }];
  return data;
}

// Covers: R-VIEW-13 R-API-18
it("releases the Hub stream while hidden and catches up when Machines is visible again", async () => {
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  const setHidden = (value: boolean) => {
    hidden.mockReturnValue(value);
    act(() => { document.dispatchEvent(new Event("visibilitychange")); });
  };
  const streams = vi.fn(function () {
    return Object.assign(new EventTarget(), { close: vi.fn(), onopen: vi.fn() });
  });
  vi.stubGlobal("EventSource", streams);
  const { unmount } = renderAppAt("/machines");
  const indicator = await screen.findByTestId("sse-indicator");
  await screen.findByText("mbp-m4-max.local");
  expect(streams).not.toHaveBeenCalled();

  setHidden(false);
  expect(streams).toHaveBeenCalledWith("/api/v1/stream");
  const first = streams.mock.results[0].value;
  act(() => { first.onopen(); });
  expect(indicator).toHaveTextContent("Hub connected");
  setHidden(true);
  expect(first.close).toHaveBeenCalledOnce();
  hub.machines[0].hostname = "changed-while-hidden";
  setHidden(false);
  expect(indicator).toHaveTextContent("Connecting");
  expect(streams).toHaveBeenCalledTimes(2);
  const second = streams.mock.results[1].value;
  act(() => { second.onopen(); });
  expect(indicator).toHaveTextContent("Hub connected");
  await screen.findByText("changed-while-hidden");

  hub.machines[0].hostname = "changed-while-visible";
  act(() => { second.dispatchEvent(new MessageEvent("machine_heartbeat", { data: "{}" })); });
  await screen.findByText("changed-while-visible");
  unmount();
  expect(second.close).toHaveBeenCalledOnce();
  setHidden(true);
  setHidden(false);
  expect(streams).toHaveBeenCalledTimes(2);
});

// Covers: R-VIEW-18
it("updates partial totals, chart and tool cards and finishes usage before remote traces", async () => {
  const stream = Object.assign(new EventTarget(), { close: vi.fn() });
  vi.stubGlobal("EventSource", vi.fn(function () {
    return stream;
  }));
  const notify = (type: string) => act(() => {
    stream.dispatchEvent(new MessageEvent(type, { data: JSON.stringify({ type }) }));
  });
  const snapshots = [overview(101), overview(202), overview(303)];
  const data = vi.spyOn(hub, "getOverview").mockReturnValue(snapshots[0]);
  const counts = vi.spyOn(progress, "getProgress").mockReturnValue({ machines: [report(1, 1, 3, 0)] });
  renderAppAt("/?range=30d&tool=codex&machine_id=mach-linux-02");
  async function checkTotals(value: string) {
    await waitFor(() => {
      expect(screen.getByText("Tokens", { selector: "dt" }).nextElementSibling).toHaveTextContent(value);
      expect(screen.getByRole("button", { name: new RegExp("Show sessions for .*" + value + " tokens") })).toBeVisible();
      expect(within(screen.getByRole("region", { name: "Usage by tool" })).getByTitle(value)).toBeVisible();
    });
  }
  await checkTotals("101");
  expect(await screen.findByText(partial)).toBeVisible();
  const bar = screen.getByRole("progressbar", { name: "Usage sources checked" });
  expect(bar).toHaveAttribute("value", "1");
  expect(bar).toHaveAttribute("max", "3");
  data.mockReturnValue(snapshots[1]);
  counts.mockReturnValue({ machines: [report(1, 2, 3, 0)] });
  notify("usage_updated");
  await checkTotals("202");
  await waitFor(() => expect(bar).toHaveAttribute("value", "2"));
  expect(screen.getByText(partial)).toBeVisible();
  data.mockReturnValue(snapshots[2]);
  counts.mockReturnValue({ machines: [report(1, 3, 3, 1)] });
  notify("machine_heartbeat");
  await checkTotals("303");
  await waitFor(() => expect(screen.queryByText(partial)).toBeNull());
  expect(screen.queryByRole("progressbar")).toBeNull();
  for (const [input] of requests.mock.calls) {
    const { pathname, searchParams } = new URL(String(input), "http://hub.test");
    if (pathname !== "/api/v1/overview") continue;
    expect(searchParams.get("range")).toBe("30d");
    expect(searchParams.getAll("tool")).toEqual(["codex"]);
    expect(searchParams.get("machine_id")).toBe("mach-linux-02");
  }
});

// Covers: R-VIEW-18
it.each([
  ["/?machine_id=mach-linux-02&tool=codex", 0],
  ["/?tool=claude_code", 1],
  ["/?tool=codex", 2],
] as const)("ignores unrelated or offline imports for %s", async (route, index) => {
  const reports = vi.spyOn(progress, "getProgress").mockReturnValue({ machines: [report(index, 1, 7, 1)] });
  renderAppAt(route);
  await screen.findByText("Tokens", { selector: "dt" });
  await waitFor(() => expect(reports).toHaveBeenCalled());
  expect(screen.queryByText(partial)).toBeNull();
});

// Covers: R-VIEW-18
it("warns about a failed usage source even after all files were checked", async () => {
  const codex = hub.integrations.find((tool) => tool.id === "codex")!;
  Object.assign(codex.machines[0], { status: "error", error: "source_unavailable" });
  vi.spyOn(progress, "getProgress").mockReturnValue({ machines: [report(0, 4, 4, 4)] });
  renderAppAt("/?tool=codex");
  await screen.findByText("Tokens", { selector: "dt" });
  expect(await screen.findByText(/failed|unavailable|skipped|couldn.t (read|import)|incomplete|scan error/i)).toBeVisible();
});

// Covers: R-VIEW-19
it("shows separate usage and trace counts per machine and dates stale reports", async () => {
  const offline = report(2, 12, 91, 9);
  offline.updated_at_us = (Date.now() - 8 * 3600_000) * 1000;
  const failed = report(0, 23, 23, 3);
  failed.tools = { opencode: { usage: failed.usage, capture: { processed: 0, total: 0 }, indexing: "disabled" },
    codex: { usage: { processed: 0, total: 0 }, capture: failed.capture, indexing: "running" } };
  vi.spyOn(progress, "getProgress").mockReturnValue({
    machines: [failed, report(1, 22, 35, 11), offline],
  });
  renderAppAt("/machines");
  const row = (name: RegExp) => screen.getByRole("row", { name });
  await waitFor(() => expect(row(/mbp-m4-max/)).toHaveTextContent(/usage\s*:? ?23\s*(?:of|\/)\s*23/i));
  expect(row(/mbp-m4-max/)).toHaveTextContent(/error|failed/i);
  expect(row(/mbp-m4-max/)).toHaveTextContent(/(?:traces?|capture)\s*:? ?3\s*(?:of|\/)\s*23/i);
  expect(row(/workstation-nixos/)).toHaveTextContent(/usage\s*:? ?22\s*(?:of|\/)\s*35/i);
  expect(row(/workstation-nixos/)).toHaveTextContent(/(?:traces?|capture)\s*:? ?11\s*(?:of|\/)\s*35/i);
  expect(row(/dev-hetzner/)).toHaveTextContent(/offline/i);
  expect(row(/dev-hetzner/)).toHaveTextContent(/12\s*(?:of|\/)\s*91/);
  expect(row(/dev-hetzner/)).toHaveTextContent(/8\s*h(?:ours?)? ago/i);
});

// Covers: R-VIEW-13, R-VIEW-19, R-PROG-4
it("shows live sync states only for online remote machines, including mixed tool failures", async () => {
  const machines = [0, 1, 2].map((index) => report(index, 1, 1, 1));
  for (const machine of machines) {
    Object.assign(machine.tools.codex, { usage_sync: "idle", trace_sync: "running" });
  }
  const remote = machines[1];
  remote.tools.claude_code = { ...remote.tools.codex, usage_sync: "disabled", trace_sync: "error" };
  vi.spyOn(progress, "getProgress").mockReturnValue({ machines });
  renderAppAt("/machines");
  const row = await screen.findByRole("row", { name: /workstation-nixos/ });
  expect(await within(row).findByText("Usage sync idle")).toBeVisible();
  expect(row).toHaveTextContent("Uploading transcripts · Trace sync error");
  expect(screen.getAllByText(/Uploading transcripts/)).toHaveLength(1);
  expect(screen.getByRole("row", { name: /dev-hetzner/ })).toHaveTextContent("Last reported · Trace sync running");
  expect(screen.getByRole("row", { name: /mbp-m4-max/ })).not.toHaveTextContent("Usage sync idle");
});

// Covers: R-VIEW-13, R-PROG-4
it("distinguishes a usage upload from disabled Trace sync", async () => {
  const remote = report(1, 0, 0, 0);
  Object.assign(remote.tools.codex, { usage_sync: "running", trace_sync: "disabled" });
  vi.spyOn(progress, "getProgress").mockReturnValue({ machines: [remote] });
  renderAppAt("/machines");
  expect(await screen.findByText("Uploading usage")).toBeVisible();
  expect(screen.getByText("Trace sync disabled")).toBeVisible();
});

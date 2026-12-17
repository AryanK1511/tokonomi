import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { hubFetchMock } from "./hub-fetch";
import { hubFixture as hub } from "./hub-fixture";
import { renderAppAt } from "./render-app";

const requests = vi.fn(hubFetchMock);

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

function showPricing(status: "complete" | "partial" | "unavailable") {
  const data = hub.getOverview("30d", ["claude_code"]);
  const mixed = status === "partial";
  const input = mixed ? 500_000 : 0;
  const reads = status === "complete" ? 0 : 8123;
  const writes = status === "unavailable" ? 0 : 731;
  const cost = mixed ? 2_000_000_000 : 0;
  const tokens = {
    input_tokens: input, output_tokens: 0, thinking_tokens: 0,
    cache_read_tokens: reads, cache_write_5m_tokens: writes, cache_write_1h_tokens: 0,
  };
  const event = { tokens, event_count: 1, unpriced_events: reads ? 1 : 0, cost_nanodollars: cost };
  const report = {
    ...data, total_tokens: tokens, cost_nanodollars: cost,
    unpriced_events: event.unpriced_events, unpriced_models: reads ? ["claude-test"] : [],
    by_tool: [{ ...data.by_tool[0], ...event }],
    burn_series: [{
      ...data.burn_series[0], total_tokens: input + reads + writes, total_nanodollars: cost,
      by_tool_tokens: { claude_code: input + reads + writes }, by_tool_nanodollars: { claude_code: cost },
      event_count: 1, unpriced_events: event.unpriced_events,
    }],
    pricing: {
      status,
      last_checked_at_us: Date.parse("2026-04-22T12:00:00Z") * 1000,
      missing_tokens: { cache_read_tokens: reads },
      components: { ...tokens, input_tokens: cost, cache_read_tokens: null, cache_write_5m_tokens: 0 },
      rates: [{
        source: "litellm", model: "claude-test", estimated: true, tier: "base",
        observed_at_us: Date.parse("2026-03-15T12:00:00Z") * 1000,
        micro_per_mtok: {
          input_tokens: 4_000_000, output_tokens: 20_000_000, thinking_tokens: 20_000_000,
          cache_read_tokens: null, cache_write_5m_tokens: 0, cache_write_1h_tokens: null,
        },
      }],
    },
  };
  vi.spyOn(hub, "getOverview").mockReturnValue(report);
  renderAppAt("/?range=30d&tool=claude_code");
}

async function valueMetric() {
  const term = await screen.findByText("API-equivalent value", { selector: "dt" });
  return term.parentElement!;
}

// Covers: R-VIEW-20 R-VIEW-21
it("retains a partially priced response and explains the missing cache rate in the selected scope", async () => {
  const user = userEvent.setup();
  showPricing("partial");
  const value = await valueMetric();
  expect(value).toHaveTextContent("$2.00");
  expect(value).toHaveTextContent(/partial/i);
  await user.click(within(value).getByRole("button"));
  const details = await screen.findByRole("region", { name: /pricing|cost|value|rates/i });
  // Keep absolutely positioned per-million labels inside the table's scroll container.
  expect(within(details).getByRole("table").parentElement).toHaveClass("relative", "overflow-x-auto");
  await user.tab();
  expect(within(details).getByRole("group", { name: "Model rates by token category" })).toHaveFocus();
  expect(details).toHaveTextContent(/claude-test/i);
  expect(details).toHaveTextContent(/cache (reads?|hits?)|cached input/i);
  expect(details).toHaveTextContent(/8,?123/);
  expect(details).toHaveTextContent(/missing|unpriced|unavailable/i);
  expect(details).toHaveTextContent(/LiteLLM/i);
  expect(details).toHaveTextContent(/\$4(?:\.00)?\b/);
  expect(details).toHaveTextContent(/million|1M/i);
  expect(details).toHaveTextContent(/Mar(ch)? 15|03-15/);
  expect(details).toHaveTextContent(/Apr(il)? 22|04-22/);
  expect(details).toHaveTextContent(/estimat/i);
  for (const [url] of requests.mock.calls) {
    const parsed = new URL(String(url), "http://hub.test");
    if (parsed.pathname !== "/api/v1/overview") continue;
    expect(parsed.searchParams.get("range")).toBe("30d");
    expect(parsed.searchParams.getAll("tool")).toEqual(["claude_code"]);
  }
});

// Covers: R-VIEW-20
it("expands all six non-overlapping token categories, including separate write durations", async () => {
  const user = userEvent.setup();
  showPricing("partial");
  const tokens = await screen.findByText("Tokens", { selector: "dt" });
  await user.click(within(tokens.parentElement!).getByRole("button"));
  const details = await screen.findByRole("region", { name: /token/i });
  for (const label of [/uncached input/i, /output/i, /thinking|reasoning/i, /cache read|cached input/i,
    /5\s*(?:m|min)|five.minute/i, /1\s*(?:h|hour)|one.hour/i]) {
    expect(details).toHaveTextContent(label);
  }
  expect(details).toHaveTextContent(/8,?123/);
  expect(details).toHaveTextContent("731");
});

// Covers: R-VIEW-21
it.each([["unavailable", "Unavailable"], ["complete", "$0.00"]] as const)(
  "distinguishes %s from a partial value when the numeric subtotal is zero",
  async (status, expected) => {
    showPricing(status);
    const value = await valueMetric();
    expect(value).toHaveTextContent(expected);
    expect(value).not.toHaveTextContent(/partial/i);
  },
);

// Covers: R-VIEW-22
it("identifies the tool with unresolved history on the affected machine only", async () => {
  Object.assign(hub.machines[1], { unresolved_repairs: ["codex"] });
  renderAppAt("/machines");
  const affected = await screen.findByRole("row", { name: /workstation-nixos/ });
  expect(affected).toHaveTextContent(/repair|unresolved|history incomplete/i);
  expect(affected).toHaveTextContent(/Codex/i);
  expect(screen.getByRole("row", { name: /mbp-m4-max/ })).not.toHaveTextContent(/repair|unresolved/i);
});

// Covers: R-VIEW-22
it("keeps a copied transcript readable and names the machine receiving its credit", async () => {
  const s = hub.sessions[0];
  const owner = hub.machines.find((m) => m.machine_id !== s.machine_id)!;
  const detail = hub.getSessionDetail(s.machine_id, s.session_id, s.tool)!;
  for (const step of detail.steps) {
    Object.assign(step, { credited_machine_id: owner.machine_id, credited_session_id: "original" });
  }
  vi.spyOn(hub, "getSessionDetail").mockReturnValue(detail);
  hub.transcripts[[s.machine_id, s.tool, s.session_id].join("::")] = [
    { turn_index: 0, role: "user", timestamp: null, content: "Retained copy example" },
  ];
  renderAppAt(`/sessions/${s.machine_id}/${s.session_id}?session_tool=${s.tool}`);
  expect(await screen.findByText(/Retained copy example/)).toBeVisible();
  const attribution = await screen.findAllByText(/credited to|counted (on|under)|attributed to/i);
  expect(attribution.some((element) => element.parentElement?.textContent?.includes(owner.hostname))).toBe(true);
});

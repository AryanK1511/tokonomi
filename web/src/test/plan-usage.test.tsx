import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { hubFetchMock } from "./hub-fetch";
import { hubFixture } from "./hub-fixture";
import { renderAppAt } from "./render-app";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it("separates expired, missing and zero readings and switches history windows", async () => {
  hubFixture.reset();
  vi.stubGlobal("fetch", hubFetchMock);
  const now = Math.floor(Date.now() / 1000);
  vi.spyOn(hubFixture, "getPlanUsage").mockReturnValue({ claude_setup: "manual", claude_seen: now, claude_supplied: true, cycles: [
    { profile: 0, tool: "codex", minutes: 300, observed: now, resets: now + 900, used_bps: 0, peak_bps: 400 },
    { profile: 0, tool: "claude_code", minutes: 10080, observed: now - 100, resets: now - 50, used_bps: 8500, peak_bps: 9200 },
  ] });
  renderAppAt("/");
  const panel = within(await screen.findByRole("region", { name: "Plan usage" }));
  expect(panel.getByText("0% used")).toBeTruthy();
  expect(panel.getByText("Awaiting update")).toBeTruthy();
  expect(panel.getAllByText("No reading")).toHaveLength(2);
  const user = userEvent.setup();
  await user.click(panel.getByText("View history"));
  expect(panel.getByText("4%")).toBeTruthy();
  await user.click(panel.getByRole("button", { name: "7 days" }));
  expect(panel.getByText("92%")).toBeTruthy();
  expect(panel.queryByText("4%")).toBeNull();
});

it("keeps account profiles separate when reviewing peaks", async () => {
  hubFixture.reset();
  vi.stubGlobal("fetch", hubFetchMock);
  const now = Math.floor(Date.now() / 1000);
  const row = { tool: "claude_code", minutes: 300, observed: now, resets: now + 800 };
  vi.spyOn(hubFixture, "getPlanUsage").mockReturnValue({
    claude_setup: "manual", claude_seen: now, claude_supplied: true, cycles: [
      { ...row, profile: 1, used_bps: 2500, peak_bps: 4000 },
      { ...row, profile: 2, used_bps: 8000, peak_bps: 9100 },
    ],
  });
  renderAppAt("/");
  const panel = within(await screen.findByRole("region", { name: "Plan usage" }));
  const user = userEvent.setup();
  await user.click(panel.getByText("View history"));
  expect(panel.getByText("40%")).toBeTruthy();
  await user.selectOptions(panel.getByLabelText("Claude Code profile"), "2");
  expect(panel.getByText("80% used")).toBeTruthy();
  expect(panel.getByText("91%")).toBeTruthy();
  expect(panel.queryByText("40%")).toBeNull();
});

it("only offers local enablement when the Hub has verified there is no conflicting line", async () => {
  hubFixture.reset();
  vi.stubGlobal("fetch", hubFetchMock);
  const report = { cycles: [], claude_seen: null, claude_supplied: false };
  const probe = vi.spyOn(hubFixture, "getPlanUsage").mockReturnValue({
    ...report, claude_setup: "available",
  });
  renderAppAt("/");
  const user = userEvent.setup();
  await user.click(await screen.findByText("Set up Claude Code plan tracking"));
  probe.mockReturnValue({ ...report, claude_setup: "existing" });
  await user.click(screen.getByRole("button", { name: "Enable on this Hub" }));
  expect(await screen.findByText(/Existing status line detected/)).toBeTruthy();
  expect(screen.queryByText("Enable on this Hub")).toBeNull();
});

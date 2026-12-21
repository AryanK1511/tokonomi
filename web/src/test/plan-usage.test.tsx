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
  vi.spyOn(hubFixture, "getPlanUsage").mockReturnValue([
    { tool: "codex", minutes: 300, observed: now, resets: now + 900, used_bps: 0, peak_bps: 400 },
    { tool: "claude_code", minutes: 10080, observed: now - 100, resets: now - 50, used_bps: 8500, peak_bps: 9200 },
  ]);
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

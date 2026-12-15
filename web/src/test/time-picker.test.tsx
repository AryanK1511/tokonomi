import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { TimePicker } from "@/components/activity/TimePicker";
import { resolveTime } from "@/lib/time";

const zone = "America/Toronto";
const selection =
  "range=7d&interval=hour&tool=codex&tool=claude_code&q=timer&bucket_start_us=3&frozen_since_us=1&frozen_until_us=4";
function mount(query = "") {
  const params = new URLSearchParams(query);
  const onChange = vi.fn<(next: URLSearchParams) => void>();
  render(<TimePicker params={params} zone={zone} onChange={onChange} />);
  return {
    params,
    onChange,
    user: userEvent.setup(),
    trigger: screen.getByRole("button", { name: /time range/i }),
  };
}

describe("activity time picker", () => {
  // Covers: R-TIME-3 R-TIME-5
  it("shows all rolling and calendar ranges, the current zone and an accessible default", async () => {
    const { user, trigger } = mount();
    expect(trigger).toHaveTextContent("Last 30 days");
    expect(screen.getByRole("combobox", { name: /interval/i })).toHaveDisplayValue("Auto");
    await user.click(trigger);
    const dialog = within(screen.getByRole("dialog", { name: /time range/i }));
    expect(dialog.getByText(zone)).toBeVisible();
    for (const name of [
      "Last 15 minutes",
      "Last hour",
      "Last 24 hours",
      "Last 7 days",
      "Last 30 days",
      "Last 90 days",
      "Today",
      "Yesterday",
      "This week",
      "This month",
      "This year",
      "Previous month",
      "All time",
    ]) {
      expect(dialog.getByRole("button", { name })).toBeVisible();
    }
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(trigger).toHaveFocus();
  });

  // Covers: R-TIME-6 R-NAV-3
  it("changes interval alone, discarding the selected point while keeping filters and range", async () => {
    const { user, params, onChange } = mount(selection);
    const select = screen.getByRole("combobox", { name: /interval/i });
    for (const interval of ["auto", "minute", "hour", "day", "week", "month"]) {
      await user.selectOptions(select, interval);
      const [next] = onChange.mock.lastCall!;
      expect(next.get("range")).toBe("7d");
      expect(next.get("interval")).toBe(interval);
      expect(next.getAll("tool")).toEqual(["codex", "claude_code"]);
      expect(next.get("q")).toBe("timer");
      expect(next.toString()).not.toMatch(/bucket|frozen/);
    }
    expect(params.toString()).toBe(selection);
  });

  // Covers: R-TIME-3 R-NAV-3
  it("replaces absolute bounds with a rolling preset without losing the interval", async () => {
    const { user, trigger, onChange } = mount(
      "since_us=1710000000000000&until_us=1710000010000000&interval=minute&project=A",
    );
    await user.click(trigger);
    await user.click(screen.getByRole("tab", { name: "Presets" }));
    await user.click(screen.getByRole("button", { name: "Last 15 minutes" }));
    const [next] = onChange.mock.lastCall!;
    expect(Object.fromEntries(next)).toEqual({ range: "15m", interval: "minute", project: "A" });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  // Covers: R-TIME-4 R-NAV-3
  it("validates custom duration and preserves repeated filters when applying a valid edit", async () => {
    const { user, trigger, params, onChange } = mount(selection);
    await user.click(trigger);
    await user.click(screen.getByRole("tab", { name: "Relative" }));
    const duration = screen.getByRole("spinbutton", { name: /duration/i });
    await user.clear(duration);
    await user.type(duration, "0");
    await user.click(screen.getByRole("button", { name: "Apply" }));
    expect(screen.getByRole("alert")).toHaveTextContent(/positive|greater than zero/i);
    expect(duration).toHaveAttribute("aria-invalid", "true");
    expect(params.toString()).toBe(selection);
    expect(onChange).not.toHaveBeenCalled();
    await user.clear(duration);
    await user.type(duration, "43");
    await user.selectOptions(screen.getByRole("combobox", { name: /unit/i }), "m");
    await user.click(screen.getByRole("button", { name: "Apply" }));
    const [next] = onChange.mock.lastCall!;
    expect(next.get("range")).toBe("43m");
    expect(next.getAll("tool")).toEqual(["codex", "claude_code"]);
    expect(next.get("interval")).toBe("hour");
    expect(next.toString()).not.toMatch(/bucket|frozen|since_us|until_us/);
  });

  // Covers: R-TIME-4 R-TIME-5
  it("rejects nonexistent and reversed local times, then saves the chosen repeated-hour offsets", async () => {
    const { user, trigger, onChange } = mount("range=30d&machine_id=home");
    await user.click(trigger);
    await user.click(screen.getByRole("tab", { name: "Absolute" }));
    const set = (name: "Start" | "End", value: string) =>
      fireEvent.change(screen.getByLabelText(name), { target: { value } });
    const apply = () => user.click(screen.getByRole("button", { name: "Apply" }));
    set("Start", "2026-03-08T02:30");
    set("End", "2026-03-08T03:30");
    await apply();
    expect(screen.getByRole("alert")).toHaveTextContent(/does not exist|skipped/i);
    set("Start", "2026-03-08T04:30");
    await apply();
    expect(screen.getByRole("alert")).toHaveTextContent(/after|later/i);
    expect(onChange).not.toHaveBeenCalled();
    set("Start", "2026-11-01T01:30");
    set("End", "2026-11-01T01:45");
    const endOffset = screen.getByRole("combobox", { name: "End offset" });
    const offsets = within(endOffset).getAllByRole("option");
    expect(offsets[0]).toHaveTextContent(/GMT-0?4/);
    expect(offsets[1]).toHaveTextContent(/GMT-0?5/);
    await user.selectOptions(endOffset, offsets[1]);
    await apply();
    const [next] = onChange.mock.lastCall!;
    expect(next.has("range")).toBe(false);
    expect(next.get("machine_id")).toBe("home");
    expect(resolveTime(next, zone, 0)).toMatchObject({
      since_us: Date.parse("2026-11-01T05:30:00Z") * 1000,
      until_us: Date.parse("2026-11-01T06:45:00Z") * 1000,
    });
  });
});

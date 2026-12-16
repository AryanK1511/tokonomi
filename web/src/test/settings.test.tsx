import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { hubFetchMock } from "./hub-fetch";
import { hubFixture as hub } from "./hub-fixture";
import { renderAppAt } from "./render-app";

const requests = vi.fn(hubFetchMock);
const edit = (name: string, value: string) =>
  fireEvent.change(screen.getByLabelText(name), { target: { value } });
const save = () => screen.getByRole("button", { name: "Save config.json" });

function mockConfigRefresh() {
  const stream = Object.assign(new EventTarget(), { close: vi.fn() });
  vi.stubGlobal(
    "EventSource",
    vi.fn(function () {
      return stream;
    }),
  );
  return async () => {
    hub.config.model_aliases = { external: "model" };
    hub.simulateExternalConfigEdit();
    act(() => {
      stream.dispatchEvent(
        new MessageEvent("config_changed", {
          data: JSON.stringify({ type: "config_changed", revision: hub.currentRevision() }),
        }),
      );
    });
    await waitFor(() =>
      expect(requests.mock.calls.filter(([url]) => String(url) === "/api/v1/config")).toHaveLength(
        2,
      ),
    );
  };
}

describe("Settings", () => {
  beforeEach(() => {
    hub.reset();
    requests.mockReset().mockImplementation(hubFetchMock);
    vi.stubGlobal("fetch", requests);
  });
  afterEach(() => vi.unstubAllGlobals());

  // Covers: R-VIEW-7 R-LFT-6
  it("blocks invalid watcher drafts across sections without deleting a field", async () => {
    const user = userEvent.setup();
    hub.config.watcher = { debounce_ms: 300, rescan_interval_secs: 60, wake_jump_threshold_secs: 5 };
    renderAppAt("/settings");
    await screen.findByLabelText("Debounce (ms)");
    for (const [label, value] of [
      ["Debounce (ms)", "300-5"],
      ["Full rescan interval (seconds)", ""],
      ["Wake threshold (seconds)", "-1"],
    ]) {
      edit(label, value);
      expect(screen.getByLabelText(label)).toHaveAccessibleDescription(/whole number/);
      expect(save()).toBeDisabled();
    }
    expect(screen.getByRole("button", { name: "Raw JSON" })).toBeDisabled();
    await user.click(screen.getByRole("link", { name: "Privacy & Storage" }));
    expect(screen.getByRole("alert")).toHaveTextContent(/file watcher/);
    edit("Trace retention (days)", "1.5");
    expect(screen.getByLabelText("Trace retention (days)")).toBeInvalid();
    edit("Trace retention (days)", "7");
    await user.click(save());
    expect(requests.mock.calls.some(([, init]) => init?.method === "PUT")).toBe(false);
    await user.click(screen.getByRole("link", { name: "General" }));
    edit("Debounce (ms)", "0");
    edit("Full rescan interval (seconds)", "90");
    edit("Wake threshold (seconds)", "18446744073709551616");
    expect(save()).toBeDisabled();
    edit("Wake threshold (seconds)", "18446744073709551615");
    await user.click(save());
    await screen.findByText("Saved");
    expect(hub.config.watcher).toEqual({
      debounce_ms: 0, rescan_interval_secs: 90, wake_jump_threshold_secs: 18446744073709551615n,
    });
  });

  // Covers: R-VIEW-7
  it("distinguishes malformed retention input from clearing the optional limit", async () => {
    const user = userEvent.setup();
    hub.config.capture = { trace_retention_days: 14 };
    renderAppAt("/settings?section=privacy");
    const days = await screen.findByLabelText("Trace retention (days)");
    Object.defineProperty(days, "validity", { value: { badInput: true } });
    fireEvent.input(days, { target: { value: "" } });
    expect(days).toHaveAccessibleDescription(/at least one day/);
    expect(save()).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "Discard changes" }));
    expect(days).toHaveValue(14);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  // Covers: R-VIEW-7 R-CFG-16
  it("sends raw editor text unchanged so Hub errors refer to the visible document", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings");
    await user.click(await screen.findByRole("button", { name: "Raw JSON" }));
    const text = '{ "hub": {\n    "server": {"url":"invalid"} } }\n';
    edit("Raw config.json editor", text);
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent("hub.server.url");
    expect(requests.mock.calls.find(([, init]) => init?.method === "PUT")?.[1]?.body).toBe(text);
    expect(screen.getByLabelText("Raw config.json editor")).toHaveValue(text);
  });

  // Covers: R-VIEW-7
  it("names the model IDs and distinguishes both tiers of rate inputs", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings?section=pricing");
    await user.click(await screen.findByRole("button", { name: "Add alias" }));
    for (const name of ["Recorded model ID", "Price as model ID"]) {
      expect(screen.getByRole("textbox", { name })).toBeRequired();
    }
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    await user.click(screen.getByRole("button", { name: "Override rates" }));
    expect(screen.getByRole("textbox", { name: "Recorded model ID" })).toBeRequired();
    await user.click(screen.getByLabelText("Use a second rate above 200k tokens"));
    for (const label of [
      "Input",
      "Output",
      "Thinking",
      "Cache read",
      "Cache write · 5m",
      "Cache write · 1h",
    ]) {
      for (const name of [label, label + " above 200k tokens"]) {
        expect(screen.getByRole("textbox", { name })).toBeRequired();
      }
    }
    const tier = "Input above 200k tokens";
    edit(tier, "-1");
    expect(screen.getByLabelText(tier)).toHaveAccessibleDescription(/six decimal places/);
    edit(tier, "0");
    expect(screen.getByLabelText(tier)).toBeValid();
    edit(tier, "");
    expect(screen.getByLabelText(tier)).toHaveAccessibleDescription(/six decimal places/);
  });

  // Covers: R-VIEW-7
  it("edits host settings in a single revision and preserves sources and fleet settings", async () => {
    const user = userEvent.setup();
    hub.config.sources = { codex: { enabled: false, sessions_dirs: ["/local"] } };
    const before = structuredClone(hub.config);
    const etag = hub.currentEtag();
    renderAppAt("/settings");
    await screen.findByLabelText("Database path");
    expect(screen.getByText(/take effect on restart/)).toBeVisible();
    expect(screen.getByLabelText("Debounce (ms)")).toHaveValue(300);
    edit("Database path", "/new/store.sqlite");
    edit("Debounce (ms)", "600");
    edit("Full rescan interval (seconds)", "120");
    edit("Wake threshold (seconds)", "45");
    edit("Reporting time zone", "America/Toronto");
    await user.click(screen.getByRole("switch", { name: "Collect local logs on this Hub" }));
    await user.click(screen.getByRole("link", { name: "Privacy & Storage" }));
    expect(screen.getByText(/synced transcripts can contain secrets/i)).toBeVisible();
    edit("Trace retention (days)", "30");
    for (const name of [
      "Capture local traces",
      "Sync usage",
      "Sync traces",
    ]) {
      const toggle = screen.getByRole("switch", { name });
      expect(toggle).toBeChecked();
      await user.click(toggle);
    }
    for (const [name, value] of [
      ["Exclude local projects", "private"],
      ["Exclude local traces only", "work"],
    ]) {
      edit(name, value);
      fireEvent.keyDown(screen.getByLabelText(name), { key: "Enter" });
    }
    expect(hub.config).toEqual(before);
    await user.click(save());
    await waitFor(() => expect(hub.config.hub.local_collection).toBe(false));
    expect(hub.config).toEqual({
      ...before,
      db_path: "/new/store.sqlite",
      reporting_time_zone: "America/Toronto",
      hub: { ...before.hub, local_collection: false },
      watcher: { debounce_ms: 600, rescan_interval_secs: 120, wake_jump_threshold_secs: 45 },
      capture: {
        traces: false,
        exclude_projects: ["private"],
        exclude_trace_projects: ["work"],
        trace_retention_days: 30,
      },
      sync: { usage: false, traces: false },
    });
    const writes = requests.mock.calls.filter(([, init]) => init?.method === "PUT");
    expect(writes).toHaveLength(1);
    expect(new Headers(writes[0][1]?.headers).get("If-Match")).toBe(etag);
  });

  // Covers: R-VIEW-7
  it("keeps local edits after a conflict and reloads external changes on request", async () => {
    const user = userEvent.setup();
    hub.config.sync = { usage: true, traces: false };
    hub.config.capture = { trace_retention_days: 7 };
    renderAppAt("/settings?section=privacy");
    await screen.findByLabelText("Trace retention (days)");
    edit("Trace retention (days)", "14");
    hub.config.capture.trace_retention_days = 21;
    hub.simulateExternalConfigEdit();
    await user.click(save());
    expect(await screen.findByRole("alert")).toHaveTextContent("409 Conflict");
    expect(screen.getByLabelText("Trace retention (days)")).toHaveValue(14);
    expect(hub.config.capture.trace_retention_days).toBe(21);
    await user.click(screen.getByRole("button", { name: "Reload Remote" }));
    await waitFor(() => expect(screen.getByLabelText("Trace retention (days)")).toHaveValue(21));
    edit("Trace retention (days)", "");
    await user.click(save());
    await waitFor(() =>
      expect(hub.config.capture).toEqual({
        trace_retention_days: null,
      }),
    );
    expect(hub.config.sync).toEqual({ usage: true, traces: false });
  });

  // Covers: R-VIEW-7
  it("keeps malformed model aliases editable until corrected", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings");
    await user.click(await screen.findByRole("button", { name: "Raw JSON" }));
    const invalid = '{"model_aliases":{"snapshot":{}}}';
    edit("Raw config.json editor", invalid);
    await user.click(screen.getByRole("button", { name: "Back to settings" }));
    expect(screen.getByRole("alert")).toHaveTextContent(/model aliases/i);
    expect(screen.getByLabelText("Raw config.json editor")).toHaveValue(invalid);
    await user.click(save());
    expect(requests.mock.calls.some(([, init]) => init?.method === "PUT")).toBe(false);
    edit("Raw config.json editor", '{"model_aliases":{"snapshot":"model"}}');
    await user.click(screen.getByRole("button", { name: "Back to settings" }));
    await user.click(screen.getByRole("link", { name: "Pricing" }));
    expect(screen.getByText(/snapshot · Prices as model/)).toBeVisible();
  });

  // Covers: R-VIEW-7 R-LFT-8
  it("reads the Hub's preserved privacy policy after a sparse save without SSE", async () => {
    const user = userEvent.setup();
    const capture = { traces: false, exclude_projects: ["private"] };
    hub.config.capture = capture;
    hub.config.sync = { traces: false };
    renderAppAt("/settings?section=privacy");
    await user.click(await screen.findByRole("button", { name: "Raw JSON" }));
    edit("Raw config.json editor", "{}");
    await user.click(save());
    await screen.findByText("Saved");
    const put = requests.mock.calls.find(([, init]) => init?.method === "PUT");
    expect(put?.[1]?.body).toBe("{}");
    expect(hub.config.capture).toEqual(capture);
    expect(screen.getByRole("switch", { name: "Capture local traces" })).not.toBeChecked();
    expect(screen.getByRole("switch", { name: "Sync traces" })).not.toBeChecked();
    expect(screen.getByText("private")).toBeVisible();
    const etag = hub.currentEtag();
    edit("Trace retention (days)", "7");
    await user.click(save());
    await waitFor(() =>
      expect(hub.config.capture).toEqual({ ...capture, trace_retention_days: 7 }),
    );
    const writes = requests.mock.calls.filter(([, init]) => init?.method === "PUT");
    expect(new Headers(writes[1][1]?.headers).get("If-Match")).toBe(etag);
  });

  // Covers: R-VIEW-7 R-LFT-8
  it("offers retry without displaying an old policy if reloading after save fails", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings?section=privacy");
    await user.click(await screen.findByRole("switch", { name: "Capture local traces" }));
    let failed = false;
    requests.mockImplementation((url, init) => {
      if (String(url) === "/api/v1/config" && !init?.method && !failed) {
        failed = true;
        return Promise.resolve(new Response(null, { status: 503 }));
      }
      return hubFetchMock(url, init);
    });
    await user.click(save());
    const retry = await screen.findByRole("button", { name: /retry/i });
    expect(hub.config.capture?.traces).toBe(false);
    expect(screen.queryByRole("switch", { name: "Capture local traces" })).toBeNull();
    await user.click(retry);
    expect(await screen.findByRole("switch", { name: "Capture local traces" })).not.toBeChecked();
    expect(requests.mock.calls.filter(([, init]) => init?.method === "PUT")).toHaveLength(1);
  });

  // Covers: R-VIEW-7 R-CFG-15
  it.each([
    ["pricing", "Add alias"],
    ["pricing", "Override rates"],
  ])("keeps the opening revision across a live refresh of %s · %s", async (section, action) => {
    const user = userEvent.setup();
    const refresh = mockConfigRefresh();
    const etag = hub.currentEtag();
    renderAppAt("/settings?section=" + section);
    await user.click(await screen.findByRole("button", { name: action }));
    if (action === "Add alias") {
      edit("Recorded model ID", "version");
      edit("Price as model ID", "base");
    }
    if (action === "Override rates") {
      edit("Recorded model ID", "new_model");
      for (const field of [
        "Input",
        "Output",
        "Thinking",
        "Cache read",
        "Cache write · 5m",
        "Cache write · 1h",
      ])
        edit(field, "1");
    }
    await refresh();
    const external = structuredClone(hub.config);
    await user.click(screen.getByRole("button", { name: "Apply to draft" }));
    await user.click(save());
    const write = requests.mock.calls.find(([, init]) => init?.method === "PUT");
    expect(new Headers(write?.[1]?.headers).get("If-Match")).toBe(etag);
    expect(hub.config).toEqual(external);
    expect(await screen.findByRole("alert")).toHaveTextContent(/409 Conflict/);
    expect(screen.getByRole("button", { name: "Discard changes" })).toBeEnabled();
  });

  // Covers: R-VIEW-7
  it("adopts refreshed settings when cancelling a clean modal and preserves existing edits", async () => {
    const user = userEvent.setup();
    const refresh = mockConfigRefresh();
    renderAppAt("/settings?section=pricing");
    await user.click(await screen.findByRole("button", { name: "Add alias" }));
    await refresh();
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(await screen.findByText(/external · Prices as model/)).toBeVisible();
    expect(save()).toBeDisabled();
    expect(screen.queryByRole("alert")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Remove" }));
    await user.click(screen.getByRole("button", { name: "Add alias" }));
    await user.keyboard("{Escape}");
    expect(save()).toBeEnabled();
    expect(screen.queryByText(/external · Prices as model/)).toBeNull();
  });

  // Covers: R-VIEW-17
  it("names the machine before deleting only its transcripts and keeping usage", async () => {
    const user = userEvent.setup();
    const target = hub.sessions.find((s) => s.has_traces)!;
    const machine = hub.machines.find((m) => m.machine_id === target.machine_id)!;
    const totals = hub.sessions.map((s) => s.total_tokens);
    const before = hub.sessions.filter(
      (s) => s.has_traces && s.machine_id !== target.machine_id,
    ).length;
    renderAppAt("/settings?section=privacy");
    await screen.findByLabelText("Trace retention (days)");
    edit("Delete transcripts by", "machine");
    await screen.findByRole("option", { name: machine.hostname });
    edit("Machine", machine.machine_id);
    const review = screen.getByRole("button", { name: "Review deletion" });
    await user.click(review);
    const confirm = within(await screen.findByRole("dialog"));
    expect(confirm.getByText(new RegExp(machine.hostname))).toBeVisible();
    expect(confirm.getByText(/usage.*sessions.*kept/i)).toBeVisible();
    await user.click(confirm.getByRole("button", { name: "Cancel" }));
    expect(requests.mock.calls.some(([, init]) => init?.method === "DELETE")).toBe(false);
    await user.click(review);
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "Delete transcripts" }),
    );
    await waitFor(() => expect(target.has_traces).toBe(false));
    expect(hub.sessions.filter((s) => s.has_traces)).toHaveLength(before);
    expect(hub.sessions.map((s) => s.total_tokens)).toEqual(totals);
    expect(
      JSON.parse(
        String(requests.mock.calls.find(([, init]) => init?.method === "DELETE")?.[1]?.body),
      ),
    ).toEqual({ machine_id: machine.machine_id });
  });

  // Covers: R-VIEW-7
  it("rejects zero retention and preserves inherited settings when editing a machine", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings?section=privacy");
    await screen.findByLabelText("Trace retention (days)");
    edit("Trace retention (days)", "0");
    expect(save()).toBeDisabled();
    expect(screen.getByRole("alert")).toHaveTextContent("at least one day");
    edit("Trace retention (days)", "7");
    const id = "mach-hetzner-03";
    const original = structuredClone(hub.config.hub);
    await user.click(screen.getByText("Hostname and exclusions"));
    const label = "Exclude traces only for " + id;
    edit(label, "private");
    fireEvent.keyDown(screen.getByLabelText(label), { key: "Enter" });
    await user.click(save());
    await waitFor(() =>
      expect(hub.config.hub.machines[id].logging).toEqual({
        ...original.machines[id].logging,
        exclude_trace_projects: ["/srv/prod-deploy", "private"],
      }),
    );
    expect(hub.config.hub.logging).toEqual(original.logging);
    expect(hub.config.capture).toEqual({ trace_retention_days: 7 });
  });
});

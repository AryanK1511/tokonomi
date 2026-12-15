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
    vi.fn(() => stream),
  );
  return async () => {
    hub.config.usage_mappings = [{ tool: "codex", api: true }];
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
    edit("Trace retention (days)", "30");
    for (const name of [
      "Capture local traces",
      "Redact secrets in local traces",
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
      ["Extra local redaction patterns", "SECRET_[0-9]+"],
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
        redaction: { enabled: false, extra_patterns: ["SECRET_[0-9]+"] },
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
    hub.config.capture = { trace_retention_days: 7, redaction: { enabled: false } };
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
        redaction: { enabled: false },
      }),
    );
    expect(hub.config.sync).toEqual({ usage: true, traces: false });
  });

  // Covers: R-VIEW-7 R-PAY-4
  it("keeps malformed usage mappings editable instead of opening the subscriptions form", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings");
    await user.click(await screen.findByRole("button", { name: "Raw JSON" }));
    const invalid = '{"usage_mappings":{}}';
    edit("Raw config.json editor", invalid);
    await user.click(screen.getByRole("button", { name: "Back to settings" }));
    expect(screen.getByRole("alert")).toHaveTextContent(/usage_mappings/);
    expect(screen.getByLabelText("Raw config.json editor")).toHaveValue(invalid);
    await user.click(save());
    expect(requests.mock.calls.some(([, init]) => init?.method === "PUT")).toBe(false);
    edit("Raw config.json editor", '{"usage_mappings":[{"provider":"example","api":true}]}');
    await user.click(screen.getByRole("button", { name: "Back to settings" }));
    await user.click(screen.getByRole("link", { name: "Subscriptions" }));
    expect(screen.getByRole("button", { name: "Edit mapping 1" })).toBeVisible();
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

  // Covers: R-VIEW-7 R-VIEW-18 R-CFG-15
  it.each([
    ["subscriptions", "Add mapping"],
    ["subscriptions", "Edit openai"],
    ["pricing", "Add alias"],
    ["pricing", "Override rates"],
  ])("keeps the opening revision across a live refresh of %s · %s", async (section, action) => {
    const user = userEvent.setup();
    const refresh = mockConfigRefresh();
    const etag = hub.currentEtag();
    renderAppAt("/settings?section=" + section);
    await user.click(await screen.findByRole("button", { name: action }));
    if (action === "Add mapping") edit("Tool", "opencode");
    if (action === "Edit openai") edit("Price (USD)", "42");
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
    renderAppAt("/settings?section=subscriptions");
    await user.click(await screen.findByRole("button", { name: "Add mapping" }));
    await refresh();
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(await screen.findByRole("button", { name: "Edit mapping 1" })).toBeVisible();
    expect(save()).toBeDisabled();
    expect(screen.queryByRole("alert")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Remove mapping 1" }));
    await user.click(screen.getByRole("button", { name: "Add mapping" }));
    await user.keyboard("{Escape}");
    expect(save()).toBeEnabled();
    expect(screen.queryByRole("button", { name: "Edit mapping 1" })).toBeNull();
  });

  // Covers: R-VIEW-7 R-VIEW-18 R-STYLE-3
  it("saves a shared annual subscription and its mapping with an unsaved preference", async () => {
    const user = userEvent.setup();
    const app = renderAppAt("/settings");
    await screen.findByLabelText("Database path");
    edit("Database path", "/path/db");
    await user.click(screen.getByRole("link", { name: "Subscriptions" }));
    await user.click(screen.getByRole("button", { name: "Add subscription" }));
    edit("Subscription ID", "shared");
    edit("Provider", "openai");
    edit("Plan", "plus");
    edit("Period", "annual");
    edit("Price (USD)", "18446744073.709551615");
    const include = screen.getByRole("switch", { name: "Include in ROI" });
    expect(include).toBeChecked();
    await user.click(include);
    await user.click(screen.getByRole("button", { name: "Apply to draft" }));
    await user.click(screen.getByRole("button", { name: "Add mapping" }));
    edit("Assign usage to", "shared");
    await user.click(screen.getByRole("button", { name: "Apply to draft" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(/at least one/i);
    edit("Tool", "codex");
    edit("Provider", "openai");
    edit("Machine ID", "mach-linux-02");
    await user.click(screen.getByRole("button", { name: "Apply to draft" }));
    expect(hub.config.subscriptions).toHaveLength(3);
    await user.click(save());
    await waitFor(() => expect(hub.config.db_path).toEqual("/path/db"));
    expect(hub.config.subscriptions.at(-1)).toEqual({
      id: "shared",
      provider: "openai",
      plan: "plus",
      period: "annual",
      price_usd: "18446744073.709551615",
      include_in_roi: false,
    });
    expect(hub.config.usage_mappings).toEqual([
      { tool: "codex", provider: "openai", machine_id: "mach-linux-02", subscription_id: "shared" },
    ]);
    expect(hub.getConfig().raw_json).toContain('"price_usd": 18446744073.709551615');
    app.unmount();
    renderAppAt("/settings?section=subscriptions");
    await user.click(await screen.findByRole("button", { name: "Edit shared" }));
    expect(screen.getByRole("switch", { name: "Include in ROI" })).not.toBeChecked();
    expect(screen.getByLabelText("Price (USD)")).toHaveValue("18446744073.709551615");
  });

  // Covers: R-VIEW-18 R-VIEW-7
  it("keeps default inclusion, zero prices, and API mappings distinct", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings?section=subscriptions");
    await user.click(await screen.findByRole("button", { name: "Edit openai" }));
    expect(screen.getByRole("switch", { name: "Include in ROI" })).toBeChecked();
    edit("Price (USD)", "1e-9");
    await user.click(screen.getByRole("button", { name: "Apply to draft" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(/decimal/);
    edit("Price (USD)", "0");
    await user.click(screen.getByRole("button", { name: "Apply to draft" }));
    await user.click(screen.getByRole("button", { name: "Add mapping" }));
    edit("Provider", "openai");
    edit("Assign usage to", "api");
    await user.click(screen.getByRole("button", { name: "Apply to draft" }));
    await user.click(save());
    await waitFor(() =>
      expect(hub.config.usage_mappings).toEqual([{ provider: "openai", api: true }]),
    );
    expect(hub.config.subscriptions[1].price_usd).toBe("0");
    expect(hub.config.subscriptions[1].include_in_roi).toBe(true);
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
    await user.click(screen.getByText("Hostname, exclusions and redaction"));
    await user.click(screen.getByRole("switch", { name: "Redact secrets for " + id }));
    const label = "Exclude traces only for " + id;
    edit(label, "private");
    fireEvent.keyDown(screen.getByLabelText(label), { key: "Enter" });
    await user.click(save());
    await waitFor(() =>
      expect(hub.config.hub.machines[id].logging).toEqual({
        ...original.machines[id].logging,
        exclude_trace_projects: ["/srv/prod-deploy", "private"],
        redaction: { enabled: false },
      }),
    );
    expect(hub.config.hub.logging).toEqual(original.logging);
    expect(hub.config.capture).toEqual({ trace_retention_days: 7 });
  });
});

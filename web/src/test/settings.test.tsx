import { fireEvent, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { hubFetchMock } from "./hub-fetch";
import { hubFixture as hub } from "./hub-fixture";
import { renderAppAt } from "./render-app";

const requests = vi.fn(hubFetchMock);
const edit = (name: string, value: string) =>
  fireEvent.change(screen.getByLabelText(name), { target: { value } });
const save = () => screen.getByRole("button", { name: "Save config.json" });

describe("Settings", () => {
  beforeEach(() => {
    hub.reset();
    requests.mockClear();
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
    edit("Trace retention (days)", "30");
    for (const name of [
      "Collect local logs on this Hub",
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
    renderAppAt("/settings");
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

  // Covers: R-VIEW-7
  it("stages billing edits alongside unsaved local preferences", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings");
    await screen.findByLabelText("Database path");
    edit("Database path", "/path/db");
    await user.click(screen.getByRole("button", { name: "Edit Office account" }));
    edit("Account name", "Work plan");
    await user.click(screen.getByRole("button", { name: "Apply to draft" }));
    await screen.findByRole("button", { name: "Edit Work plan" });
    expect(hub.config.billing?.accounts[1].name).toEqual("Office account");
    await user.click(save());
    await waitFor(() => expect(hub.config.billing?.accounts[1].name).toEqual("Work plan"));
    expect(hub.config.db_path).toEqual("/path/db");
  });
  // Covers: R-VIEW-7
  it("rejects zero retention and preserves inherited settings when editing a machine", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings");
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

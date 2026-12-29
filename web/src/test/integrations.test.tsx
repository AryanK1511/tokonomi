import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { catalogFrom, safeIcon } from "@/components/integrations/Catalog";
import { hubFetchMock } from "./hub-fetch";
import { hubFixture as hub } from "./hub-fixture";
import { renderAppAt } from "./render-app";

const png =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
const button = (name: string | RegExp) => screen.getByRole("button", { name });
const input = (name: string | RegExp, value: string) =>
  fireEvent.change(screen.getByLabelText(name), { target: { value } });
const requests = vi.fn(hubFetchMock);

describe("Integrations", () => {
  beforeEach(() => {
    hub.reset();
    window.localStorage.clear();
    requests.mockClear();
    vi.stubGlobal("fetch", requests);
  });
  afterEach(() => vi.unstubAllGlobals());

  // Covers: R-VIEW-1
  it.each(["usage", "indexing"])("scopes pending %s to the active integration", async (stage) => {
    const row = hub.integrations[0].machines[0];
    Object.assign(row, { status: "missing", last_success_us: null, error: null });
    const progress = vi.spyOn(hub, "getProgress").mockReturnValue({
      machines: [{ machine_id: row.machine_id, status: "online", updated_at_us: null,
        usage: { processed: 1, total: 3 }, capture: { processed: 0, total: 0 }, tools: {
          claude_code: {
            usage: { processed: stage === "usage" ? 1 : 3, total: 3 },
            capture: { processed: 0, total: 0 },
            indexing: stage === "indexing" ? "running" : "idle",
          },
        } }],
    });
    try {
      renderAppAt("/settings?section=integrations");
      const tool = within(await screen.findByRole("article", { name: "Claude Code" }));
      expect(await tool.findByText("Scanning…")).toBeVisible();
      const gemini = within(screen.getByRole("article", { name: "Gemini CLI" }));
      expect(gemini.getByText("Not detected")).toBeVisible();
      expect(tool.getByRole("img", { name: "Claude Code logo" })).toBeVisible();
    } finally {
      progress.mockRestore();
    }
  });

  // Covers: R-VIEW-1 R-VIEW-3
  it("searches one catalog, renders per-machine evidence and never loads unsafe artwork", async () => {
    const user = userEvent.setup();
    const remote = hub.integrations.find((item) => item.id === "studio")!;
    remote.icon = "https://invalid.example/logo.png";
    hub.integrations[0].icon = png;
    renderAppAt("/settings?section=integrations");
    const studio = within(await screen.findByRole("article", { name: "Remote Studio" }));
    expect(studio.getByRole("img", { name: "Remote Studio monogram" })).toBeVisible();
    expect(screen.getByRole("img", { name: "Claude Code logo" })).toHaveAttribute("src", png);
    expect(studio.getByText("Outside Hub allowlist")).toBeInTheDocument();
    expect(studio.queryByRole("button")).toBeNull();
    expect(await studio.findByText("workstation-nixos")).toBeInTheDocument();
    expect(studio.getByText("Detected")).toBeVisible();
    expect(studio.getByText(/Last success/)).toBeVisible();
    expect(screen.getByText("Muse Code")).toBeVisible();
    expect(screen.getByText("Source unavailable")).toBeVisible();
    expect(screen.getByText("Disabled")).toBeVisible();
    expect(screen.getAllByText(/Usage.*Transcripts/).length).toBeGreaterThan(0);
    expect(screen.queryByText(/login|account|sign in/i)).toBeNull();
    await user.type(screen.getByRole("searchbox", { name: "Search integrations" }), "opencode");
    expect(screen.getByText("OpenCode")).toBeVisible();
    expect(screen.queryByText("Muse Code")).toBeNull();
    expect(requests.mock.calls.every(([u]) => String(u).startsWith("/api/v1/"))).toBe(true);
    expect(safeIcon("data:image/svg+xml,<svg/>")).toBeNull();
    expect(safeIcon("data:image/png;base64,not-an-image")).toBeNull();
  });

  // Covers: R-VIEW-3 R-INIT-3 R-CAT-1
  it("prefills local manifest paths and prefers an explicit folder list", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings?section=integrations");
    await user.click(await screen.findByRole("button", { name: "Configure OpenAI Codex" }));
    await user.click(await screen.findByLabelText("Use registered source locations"));
    expect(screen.getByLabelText(/Source directories/)).toHaveValue(
      "/home/dev/.codex/sessions\n/home/dev/.codex/archived_sessions",
    );
    input(/Source directories/, "/custom/sessions");
    await user.click(button("Save source"));
    await screen.findByText("OpenAI Codex saved");
    await user.click(button("Configure OpenAI Codex"));
    expect(await screen.findByLabelText(/Source directories/)).toHaveValue("/custom/sessions");
    expect(screen.getByLabelText("Use registered source locations")).not.toBeChecked();
  });

  // Covers: R-VIEW-3 R-VIEW-7
  it("saves local folders and enablement using the source revision without changing other tools", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings?section=integrations");
    const other = hub.getIntegration("codex");
    const etag = hub.currentEtag();
    await user.click(await screen.findByRole("button", { name: "Configure Claude Code" }));
    await user.click(
      await screen.findByRole("checkbox", { name: "Use registered source locations" }),
    );
    input(/Source directories/, "/work/logs\n/other/logs");
    await user.click(screen.getByRole("switch", { name: "Enabled on this machine" }));
    await user.click(button("Save source"));
    await screen.findByText("Claude Code saved");
    const write = requests.mock.calls.find(([, init]) => init?.method === "PUT");
    expect(new Headers(write?.[1]?.headers).get("If-Match")).toBe(etag);
    expect(hub.getIntegration("claude_code")).toMatchObject({
      enabled: false,
      dirs: ["/work/logs", "/other/logs"],
    });
    expect(hub.getIntegration("codex")).toMatchObject({
      ...other,
      revision: hub.currentRevision(),
    });
  });

  // Covers: R-VIEW-3 R-VIEW-4
  it("creates and edits a portable source, retaining the last definition on a rejected mapping", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings?section=integrations");
    await screen.findByText("Remote Studio");
    await user.click(button("Add custom tool"));
    input("Tool ID", "fourth");
    input("Display name", "Fourth Tool");
    input(/Source directories/, "/synthetic/logs");
    input("input_tokens", "/usage/prompt");
    input("Color", "#ff0099");
    const file = new File(
      [Uint8Array.from(atob(png.split(",")[1]), (c) => c.charCodeAt(0))],
      "logo.png",
      { type: "image/png" },
    );
    await user.upload(screen.getByLabelText(/Logo · PNG/), file);
    await screen.findByRole("img", { name: "Fourth Tool logo" });
    await user.click(button("Create tool"));
    await screen.findByText("Fourth Tool saved");
    const saved = hub.getIntegration("fourth");
    expect(saved?.manifest).toMatchObject({
      id: "fourth",
      name: "Fourth Tool",
      color: "#ff0099",
      icon: png,
      fields: { input_tokens: "/usage/prompt" },
    });
    expect(saved?.dirs).toEqual(["/synthetic/logs"]);
    expect(JSON.stringify(saved?.manifest)).not.toContain("/synthetic");
    expect(hub.config.hub.logging.tools).not.toContain("fourth");

    await user.click(button("Configure Fourth Tool"));
    await screen.findByDisplayValue("Fourth Tool");
    input("model", "/invalid~2pointer");
    await user.click(button("Save source"));
    expect(await screen.findByRole("alert")).toHaveTextContent("invalid definition");
    expect(hub.getIntegration("fourth")).toEqual(saved);
    input("model", "/model/id");
    input("Display name", "Fourth Studio");
    await user.click(button("Save source"));
    await screen.findByText("Fourth Studio saved");
    expect(hub.getIntegration("fourth")?.manifest?.fields.model).toBe("/model/id");
    const calls = requests.mock.calls.filter(([, init]) => init?.method === "PUT");
    expect(JSON.parse(String(calls.at(-1)?.[1]?.body)).manifest_revision).toBe(
      saved?.manifest_revision,
    );
  });

  // Covers: R-VIEW-4
  it("keeps a newly copied local definition when its ID collides with a draft", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings?section=integrations");
    await screen.findByText("Remote Studio");
    await user.click(button("Add custom tool"));
    input("Tool ID", "copied");
    input("Display name", "Draft");
    input(/Source directories/, "/synthetic/local");

    // Only a manifest arrived on disk. The revision of config.json is unchanged.
    const id = "copied";
    const source = hub.integrations.find((item) => item.id === "studio")!;
    hub.integrations = [...hub.integrations, { ...source, id, editable: true }];
    hub.settings.set(id, {
      id,
      enabled: false,
      dirs: null,
      default_dirs: [],
      manifest: {
        id,
        name: "Another machine",
        color: "#654321",
        fields: {
          timestamp: "/at",
          model: "/model",
          input_tokens: "/in",
          output_tokens: "/out",
          response_id: "/response",
          session_id: "/session",
        },
      },
      revision: hub.currentRevision(),
      manifest_revision: "copied-on-disk",
    });
    const copied = hub.getIntegration(id);
    await user.click(button("Create tool"));
    expect(await screen.findByRole("alert")).toHaveTextContent(/changed on disk/);
    expect(screen.getByDisplayValue("Draft")).toBeVisible();
    expect(hub.getIntegration(id)).toEqual(copied);
  });

  // Covers: R-VIEW-3 R-VIEW-7
  it("keeps a conflicting source draft and never widens an empty or explicit upload policy", async () => {
    const user = userEvent.setup();
    hub.config.hub.logging.tools = [];
    renderAppAt("/settings?section=integrations");
    await user.click(await screen.findByRole("button", { name: "Configure Muse Code" }));
    const enabled = await screen.findByRole("switch", { name: "Enabled on this machine" });
    await user.click(enabled);
    hub.simulateExternalConfigEdit();
    await user.click(button("Save source"));
    expect(await screen.findByRole("alert")).toHaveTextContent(/changed on disk/);
    expect(enabled).not.toBeChecked();
    expect(hub.getIntegration("muse_code")?.enabled).toBe(true);
    await user.click(button("Cancel"));
    await user.click(screen.getByRole("link", { name: "Privacy & Storage" }));
    const checkbox = await screen.findByRole("checkbox", { name: "Allow Muse Code on Hub" });
    expect(checkbox).not.toBeChecked();
    await user.click(checkbox);
    await user.click(button("Save config.json"));
    await waitFor(() => expect(hub.config.hub.logging.tools).toEqual(["muse_code"]));
    expect(hub.config.hub.machines["mach-hetzner-03"].logging?.tools).toEqual([
      "claude_code",
      "codex",
    ]);
  });

  // Covers: R-VIEW-4
  it("sets up the local definition for a fleet ID without changing its remote identity or policy", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings?section=integrations");
    await screen.findByText("Remote Studio");
    const policy = structuredClone(hub.config.hub.logging);
    await user.click(button("Add custom tool"));
    input("Tool ID", "studio");
    expect(screen.getByText(/already has fleet or historical data/)).toBeVisible();
    input("Display name", "Studio at home");
    input(/Source directories/, "/synthetic/logs");
    await user.click(button("Create tool"));
    await screen.findByText("Studio at home saved");
    const catalog = catalogFrom(hub.getIntegrations());
    expect(catalog.meta("studio").label).toBe("Studio at home");
    expect(catalog.meta("studio", "mach-linux-02").label).toBe("Remote Studio");
    expect(hub.config.hub.logging).toEqual(policy);
    expect(hub.getIntegration("studio")?.dirs).toEqual(["/synthetic/logs"]);
    expect(JSON.stringify(hub.getIntegrations())).not.toContain("/synthetic");
  });

  // Covers: R-VIEW-7
  it("preserves the draft and its model aliases after a rejected save", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings");
    await screen.findByLabelText("hub.server.url");
    const before = structuredClone(hub.config);
    input("hub.server.url", "invalid");
    await user.click(screen.getByRole("link", { name: "Pricing" }));
    await user.click(button("Add alias"));
    input("Recorded model ID", "snapshot");
    input("Price as model ID", "model");
    await user.click(button("Apply to draft"));
    await user.click(screen.getByRole("link", { name: "General" }));
    await user.click(button("Save config.json"));
    expect(await screen.findByRole("alert")).toHaveTextContent("scheme must be http or https");
    expect(screen.getByLabelText("hub.server.url")).toHaveValue("invalid");
    expect(hub.config).toEqual(before);
    input("hub.server.url", "https://example.test");
    await user.click(button("Raw JSON"));
    await user.click(button("Format JSON"));
    expect(
      (screen.getByLabelText("Raw config.json editor") as HTMLTextAreaElement).value,
    ).toContain('"snapshot": "model"');
    await user.click(button("Save config.json"));
    await waitFor(() => expect(hub.config.hub.server.url).toBe("https://example.test"));
    expect(hub.getConfig().raw_json).toContain('"snapshot": "model"');
  });

  // Covers: R-VIEW-7
  it("keeps aliases and exact rate cards in the draft until save and rejects alias chains", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings?section=pricing");
    await user.click(await screen.findByRole("button", { name: "Add alias" }));
    input("Recorded model ID", "snapshot");
    input("Price as model ID", "model");
    await user.click(button("Apply to draft"));
    await user.click(button("Add alias"));
    input("Recorded model ID", "snapshot-2");
    input("Price as model ID", "snapshot");
    await user.click(button("Apply to draft"));
    expect(await screen.findByRole("alert")).toHaveTextContent(/cannot point to other aliases/);
    await user.click(button("Cancel"));
    await user.click(button("Override rates"));
    input("Recorded model ID", "model");
    for (const name of [
      "Input",
      "Output",
      "Thinking",
      "Cache read",
      "Cache write · 5m",
      "Cache write · 1h",
    ])
      input(name, "0");
    input("Input", "1.2500001");
    await user.click(button("Apply to draft"));
    expect(await screen.findByRole("alert")).toHaveTextContent(/six decimal/);
    input("Input", "1.250001");
    input("Output", "18446744073709.551615");
    await user.click(button("Apply to draft"));
    expect(hub.config.model_aliases).toBeUndefined();
    expect(hub.config.pricing_overrides).toBeUndefined();
    const originalSources = structuredClone(hub.config.sources);
    await user.click(button("Save config.json"));
    await waitFor(() => expect(hub.config.model_aliases).toEqual({ snapshot: "model" }));
    expect(hub.config.pricing_overrides?.model.base.input_micro_per_mtok).toBe(1250001);
    expect(hub.config.pricing_overrides?.model.base.output_micro_per_mtok).toBe(
      18446744073709551615n,
    );
    expect(hub.config.sources).toEqual(originalSources);
  });
});

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { attributionBars, chartAmount, toolSeries } from "@/components/charts/tool-series";
import { catalogFrom, safeIcon } from "@/components/integrations/Catalog";
import { decimalAmount, formatMoney, parseAmount } from "@/lib/amounts";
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

  it("separates connected, detected, unavailable and remote-only sources, including an unfamiliar tool", async () => {
    const user = userEvent.setup();
    const remote = hub.integrations.find((item) => item.id === "studio")!;
    remote.icon = "https://invalid.example/logo.png";
    hub.integrations[0].icon = png;
    renderAppAt("/");
    await user.click(screen.getByRole("link", { name: "Integrations" }));
    const connected = within(await screen.findByRole("region", { name: "Connected" }));
    const studio = within(connected.getByRole("article", { name: "Remote Studio" }));
    expect(studio.getByRole("img", { name: "Remote Studio monogram" })).toBeVisible();
    expect(connected.getByRole("img", { name: "Claude Code logo" })).toHaveAttribute("src", png);
    expect(studio.getByText("Outside Hub allowlist")).toBeInTheDocument();
    expect(studio.queryByRole("button")).toBeNull();
    expect(await studio.findByText("workstation-nixos")).toBeInTheDocument();
    const detected = within(screen.getByRole("region", { name: "Detected" }));
    expect(detected.getByText("Muse Code")).toBeVisible();
    expect(detected.getByText("Source unavailable")).toBeVisible();
    expect(
      within(screen.getByRole("region", { name: "Catalog" })).getByText("Disabled"),
    ).toBeVisible();
    await user.type(screen.getByRole("searchbox", { name: "Search integrations" }), "cursor");
    expect(screen.getByText("Cursor")).toBeVisible();
    expect(screen.queryByText("Muse Code")).toBeNull();
    expect(requests.mock.calls.every(([u]) => String(u).startsWith("/api/v1/"))).toBe(true);
    expect(safeIcon("data:image/svg+xml,<svg/>")).toBeNull();
    expect(safeIcon("data:image/png;base64,not-an-image")).toBeNull();
  });

  it("shows a remote provider without offering an unsupported connection or upload policy", async () => {
    const remote = hub.integrations.find((item) => item.id === "studio")!;
    hub.integrations.push({
      ...remote,
      id: "remote_provider",
      name: "Remote Provider",
      capabilities: ["account"],
    });
    renderAppAt("/integrations");
    const card = within(await screen.findByRole("article", { name: "Remote Provider" }));
    expect(card.getByText("Managed remotely")).toBeVisible();
    expect(card.queryByRole("button")).toBeNull();
    expect(card.queryByRole("link")).toBeNull();
    expect(catalogFrom(hub.getIntegrations()).providers.map((row) => row.id)).not.toContain(
      "remote_provider",
    );
  });

  it("creates and edits a portable source, retaining the last definition on a rejected mapping", async () => {
    const user = userEvent.setup();
    renderAppAt("/integrations");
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

  it("keeps a newly copied local definition when its ID collides with a draft", async () => {
    const user = userEvent.setup();
    renderAppAt("/integrations");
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

  it("keeps a conflicting source draft and never widens an empty or explicit upload policy", async () => {
    const user = userEvent.setup();
    hub.config.hub.logging.tools = [];
    renderAppAt("/integrations");
    await user.click(await screen.findByRole("button", { name: "Configure Muse Code" }));
    const enabled = await screen.findByRole("switch", { name: "Enabled on this machine" });
    await user.click(enabled);
    hub.simulateExternalConfigEdit();
    await user.click(button("Save source"));
    expect(await screen.findByRole("alert")).toHaveTextContent(/changed on disk/);
    expect(enabled).not.toBeChecked();
    expect(hub.getIntegration("muse_code")?.enabled).toBe(true);
    await user.click(button("Cancel"));
    await user.click(screen.getByRole("link", { name: "Settings" }));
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

  it("renders large session totals without rounding at the JSON boundary", async () => {
    const session = hub.sessions[0];
    session.cost_nanodollars = 10_000_000_004_999_999n;
    session.total_tokens = 10_000_000_004_999_999n;
    renderAppAt("/sessions");
    const row = (await screen.findByRole("link", { name: session.session_id })).closest("tr")!;
    expect(within(row).getByText("$10,000,000.00")).toBeVisible();
    expect(within(row).getByText("10000000.00B")).toBeVisible();
  });

  it("keeps provider and billing account independent when a session has missing rates", async () => {
    const session = hub.sessions.find((s) => s.tool === "codex")!;
    session.unpriced_events = session.event_count;
    session.cost_nanodollars = 0;
    renderAppAt("/sessions");
    const link = await screen.findByRole("link", { name: session.session_id });
    expect(within(link.closest("tr")!).getByText("Unavailable")).toBeInTheDocument();
    await userEvent.click(link);
    await screen.findByText("Step Execution Waterfall");
    expect(screen.getByText("Provider gateway · Billing account personal")).toBeInTheDocument();
    expect(
      screen.getAllByText("Provider unknown · Billing account personal").length,
    ).toBeGreaterThan(0);
    expect(screen.queryByText("$0.00")).not.toBeInTheDocument();
  });

  it("retains a one-nanodollar difference across two large amounts on the overview", async () => {
    const summary = hub.getOverview();
    summary.unpriced_events = 0;
    summary.total_api_cost_nanodollars = 10_000_000_004_999_999n;
    summary.total_plan_price_nanodollars = 10_000_000_004_999_998n;
    const overview = vi.spyOn(hub, "getOverview").mockReturnValue(summary);
    try {
      renderAppAt("/");
      expect(await screen.findByText("$10,000,000.00")).toBeVisible();
      expect(screen.getByText("(+$0.000000001)")).toBeVisible();
    } finally {
      overview.mockRestore();
    }
  });

  it("sends repeatable tool selections and switches between provider and account attribution", async () => {
    const user = userEvent.setup();
    renderAppAt("/");
    await screen.findByText("Overall Subscription ROI");
    await user.click(button(/Filter tools/));
    const search = screen.getByRole("textbox", { name: "Search tools" });
    await user.type(search, "studio");
    await user.click(button("Remote Studio"));
    await user.clear(search);
    await user.click(button("OpenAI Codex"));
    await user.keyboard("{Escape}");
    await waitFor(() =>
      expect(requests).toHaveBeenCalledWith(
        "/api/v1/overview?range=30d&tool=studio&tool=codex",
        expect.anything(),
      ),
    );
    await user.click(button("7d"));
    await waitFor(() =>
      expect(requests).toHaveBeenCalledWith(
        "/api/v1/overview?range=7d&tool=studio&tool=codex",
        expect.anything(),
      ),
    );
    await user.click(screen.getByRole("link", { name: "Attribution" }));
    await user.click(screen.getByRole("tab", { name: "Provider" }));
    expect(await screen.findByText("OpenRouter")).toBeVisible();
    await user.click(screen.getByRole("tab", { name: "Billing account" }));
    expect(await screen.findByText("Personal plan")).toBeVisible();
  });

  it("keeps payer views and provider balances separate, and authorizes only through the local CLI", async () => {
    const user = userEvent.setup();
    renderAppAt("/integrations?tab=accounts");
    await screen.findByText("Monthly spending");
    const card = within(await screen.findByRole("article", { name: "Personal plan" }));
    for (const text of ["$10.00", "$120.00", "$35.25", "3.52×", "74.5 USD", "Resets monthly"]) {
      expect(card.getByText(text)).toBeVisible();
    }
    expect(card.getByText("Resets").querySelector("time")).toHaveAttribute(
      "datetime",
      "2026-02-01T00:00:00Z",
    );
    await user.click(card.getByText("Manage local connection"));
    expect(card.getByText("tokonomi account disconnect personal")).toBeVisible();
    expect(screen.queryByLabelText(/key|password/i)).toBeNull();
    await user.click(button("Employer"));
    expect(screen.getByText(/21,000 measured tokens assigned to employer/)).toBeVisible();
    input("Billing month", "2026-01");
    await waitFor(() =>
      expect(requests).toHaveBeenCalledWith("/api/v1/billing?month=2026-01", expect.anything()),
    );
  });

  it("sets up the local definition for a fleet ID without changing its remote identity or policy", async () => {
    const user = userEvent.setup();
    renderAppAt("/integrations");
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

  it("allows manual tracking without scope and keeps unknown charges distinct from zero", async () => {
    const user = userEvent.setup();
    renderAppAt("/integrations");
    await user.click(
      await screen.findByRole("button", { name: "Manage accounts for GitHub Copilot" }),
    );
    await screen.findByRole("dialog");
    input("Account ID", "manual");
    input("Account name", "Manual plan");
    input("Payer", "employer");
    await user.click(button("Save account"));
    const manual = within(await screen.findByRole("article", { name: "Manual plan" }));
    expect(manual.getAllByText("Unavailable")).toHaveLength(4);
    expect(manual.getByText(/add the GitHub username/)).toBeVisible();
    expect(manual.queryByText(/account connect/)).toBeNull();
    expect(hub.config.billing?.accounts.at(-1)).toMatchObject({
      scope_id: null,
      provider: "github",
      charges: [],
    });
    await user.click(manual.getByRole("button", { name: "Edit Manual plan" }));
    await user.click(button("Remove account"));
    expect(hub.config.billing?.accounts.at(-1)?.id).toBe("manual");
    await user.click(button("Confirm removal"));
    await waitFor(() => expect(screen.queryByRole("article", { name: "Manual plan" })).toBeNull());
    expect(hub.config.billing?.accounts.map((a) => a.id)).not.toContain("manual");
  });

  it("preserves the draft after a rejected save and keeps a nanodollar override exact", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings");
    await screen.findByLabelText("hub.server.url");
    const before = structuredClone(hub.config);
    input("hub.server.url", "invalid");
    fireEvent.change(screen.getAllByLabelText(/Custom USD/)[0], {
      target: { value: "0.000000001" },
    });
    await user.click(button("Save config.json"));
    expect(await screen.findByRole("alert")).toHaveTextContent("scheme must be http or https");
    expect(screen.getByLabelText("hub.server.url")).toHaveValue("invalid");
    expect(hub.config).toEqual(before);
    input("hub.server.url", "https://example.test");
    await user.click(screen.getByRole("tab", { name: "Raw JSON" }));
    await user.click(button("Format JSON"));
    expect(
      (screen.getByLabelText("Raw config.json editor") as HTMLTextAreaElement).value,
    ).toContain('"custom_monthly_usd": 0.000000001');
    await user.click(button("Save config.json"));
    await waitFor(() => expect(hub.config.hub.server.url).toBe("https://example.test"));
    expect(hub.getConfig().raw_json).toContain('"custom_monthly_usd": 0.000000001');
  });

  it("keeps aliases and exact rate cards in the draft until save and rejects alias chains", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings");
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
    const oldBilling = structuredClone(hub.config.billing);
    await user.click(button("Save config.json"));
    await waitFor(() => expect(hub.config.model_aliases).toEqual({ snapshot: "model" }));
    expect(hub.config.pricing_overrides?.model.base.input_micro_per_mtok).toBe(1250001);
    expect(hub.config.pricing_overrides?.model.base.output_micro_per_mtok).toBe(
      18446744073709551615n,
    );
    expect(hub.config.billing).toEqual(oldBilling);
  });

  it("hashes response IDs in the editor and sends only the matching digest with the report", async () => {
    const user = userEvent.setup();
    const { webcrypto } = await vi.importActual<{ webcrypto: Crypto }>("node:crypto");
    vi.stubGlobal("crypto", webcrypto);
    renderAppAt("/integrations?tab=accounts");
    await user.click(await screen.findByRole("button", { name: "Edit Personal plan" }));
    await user.click(button("Add to Provider reports"));
    input("Reported tokens", "9007199254740993");
    input("Report scope", "local");
    input("Provider response ID", "response-abc");
    await user.click(button("Save account"));
    await screen.findByText("Personal plan saved");
    const saves = requests.mock.calls.filter(([, init]) => init?.method === "PUT");
    expect(saves).toHaveLength(1);
    expect(String(saves[0][1]?.body)).not.toContain("response-abc");
    expect(hub.config.billing?.reports).toMatchObject([
      {
        provider: "openrouter",
        account: "personal",
        tokens: 9007199254740993n,
        response_hash: "995d8255890ae73a4ecd000e53f7cd71c9144887af40dfcf62b626850f7c52bd",
      },
    ]);
    await user.click(button("Edit Personal plan"));
    expect(screen.getByLabelText("Report scope")).toHaveValue("hash");
    expect(screen.queryByLabelText("Provider response ID")).toBeNull();
  });

  it("creates an employer subscription with an exact annual price, charge and multi-field assignment", async () => {
    const user = userEvent.setup();
    renderAppAt("/integrations");
    await user.click(
      await screen.findByRole("button", { name: "Manage accounts for GitHub Copilot" }),
    );
    await screen.findByRole("dialog");
    input("Account ID", "enterprise");
    input("Account name", "Research");
    input("Payer", "employer");
    input("GitHub username", "fixture");
    await user.click(button("Add to Usage assignments"));
    await user.click(button("Add to Recurring prices"));
    input("Starts (UTC)", "2026-10");
    input("Period in months", "12");
    input("Period price (USD)", "9007199.254740993");
    await user.click(button("Add to Payments and usage costs"));
    input("Charge ID", "invoice");
    input("Amount (USD)", "0.000000001");
    await user.click(button("Save account"));
    expect(await screen.findByRole("alert")).toHaveTextContent(/every assignment/);
    expect(hub.config.billing?.accounts).toHaveLength(2);
    input("Tool", "studio");
    input("Machine", "mach-linux-02");
    await user.click(button("Save account"));
    expect(await screen.findByText("Research saved")).toBeVisible();
    const billing = hub.config.billing;
    expect(billing?.accounts.at(-1)).toMatchObject({
      id: "enterprise",
      payer: "employer",
      provider: "github",
      scope_id: "fixture",
      prices: [{ months: 12, month: "2026-10", nanodollars: "9007199254740993" }],
      charges: [{ id: "invoice", nanodollars: "1" }],
    });
    expect(billing?.assignments.at(-1)).toMatchObject({
      account: "enterprise",
      tool: "studio",
      machine_id: "mach-linux-02",
    });
    expect(hub.config.hub.logging.tools).not.toContain("studio");
  });
});

describe("Catalog charts and money", () => {
  it("sums the original integers in Other and rounds its tooltip only after addition", () => {
    const rows = Array.from({ length: 15 }, (_, i) => ({
      label: "group " + i,
      by_tool_nanodollars: { custom_monthly_usd: i === 13 ? 10_000_000_004_999_998n : 1 },
    }));
    const bars = attributionBars(rows, false);
    expect(bars.at(-1)?.by_tool_nanodollars.custom_monthly_usd).toBe(10_000_000_004_999_999n);
    const [series] = toolSeries(bars, catalogFrom(), false);
    expect(series.tooltip.valueFormatter(series.data[13], 13)).toBe("$10,000,000.00");
  });

  it("includes every group in the collapsed chart and restores individual labels on expansion", () => {
    const rows = Array.from({ length: 18 }, (_, i) => ({
      label: "Group " + i,
      by_tool_nanodollars: { studio: i + 1, constructor: 3, tail: i === 17 ? 1 : 0 },
    }));
    const bars = attributionBars(rows, false);
    expect(bars).toHaveLength(14);
    expect(bars.slice(0, 13)).toEqual(rows.slice(0, 13));
    expect(bars.at(-1)).toEqual({
      label: "Other (5)",
      by_tool_nanodollars: { studio: 80, constructor: 15, tail: 1 },
    });
    expect(attributionBars(rows, true)).toEqual(rows);
    for (const state of [true, false]) {
      const data = toolSeries(attributionBars(rows, state), catalogFrom(), true);
      const totals = Object.fromEntries(
        data.map((s) => [s.id, s.data.reduce((n, v) => n + Math.round(v * 1e9), 0)]),
      );
      expect(totals).toEqual({ studio: 171, constructor: 54, tail: 1 });
    }
    expect(chartAmount(1e-9)).toBe("$0.000000001");
  });
  it.each([true, false])(
    "retains every contributing tool, disambiguates colors and preserves sub-cent amounts · dark %s",
    (dark) => {
      const data = structuredClone(hub.getIntegrations());
      const tool = data.integrations[0];
      data.integrations.push({ ...tool, id: "custom", color: tool.color });
      const rows = [
        { by_tool_nanodollars: { custom: 1, claude_code: 7, studio: 0, uninstalled: 300 } },
        { by_tool_nanodollars: { custom: 2, claude_code: 0, studio: 0, uninstalled: 4 } },
      ];
      const series = toolSeries(rows, catalogFrom(data), dark);
      expect(series.map((s) => s.id).sort()).toEqual(["claude_code", "custom", "uninstalled"]);
      expect(series[0].itemStyle.color).toBe("#D97757");
      expect(new Set(series.map((s) => s.itemStyle.color)).size).toBe(3);
      expect(new Set(series.map((s) => s.name)).size).toBe(3);
      expect(
        rows.map((_, i) => series.reduce((n, s) => n + Math.round(s.data[i] * 1e9), 0)),
      ).toEqual([308, 6]);
    },
  );
  it.each([true, false])(
    "keeps the full series navigable when many colors and labels collide · dark %s",
    (dark) => {
      const data = structuredClone(hub.getIntegrations());
      data.integrations = Array.from({ length: 25 }, (_, i) => ({
        ...data.integrations[0],
        color: dark ? "#111318" : "#FFFFFF",
        id: "tool_" + i,
      }));
      const by_tool_nanodollars = Object.fromEntries(
        data.integrations.map((item, i) => [item.id, i + 1]),
      );
      const series = toolSeries([{ by_tool_nanodollars }], catalogFrom(data), dark);
      expect(series).toHaveLength(25);
      expect(new Set(series.map((s) => s.itemStyle.color)).size).toBe(25);
      expect(new Set(series.map((s) => s.name)).size).toBe(25);
      expect(series.reduce((sum, s) => sum + Math.round(s.data[0] * 1e9), 0)).toBe(325);
    },
  );

  it("distinguishes an absent payment, a free account and the smallest exact payment", () => {
    expect(formatMoney(null)).toBe("Unavailable");
    expect(formatMoney("0")).toBe("$0.00");
    expect(formatMoney("1")).toBe("$0.000000001");
    expect(formatMoney("9999999999")).toBe("$10.00");
    expect(parseAmount(decimalAmount("18446744073709551615"))).toBe("18446744073709551615");
    for (const invalid of ["-1", "1e5", "1.", "0.0000000001", "18446744073.709551616"])
      expect(parseAmount(invalid)).toBeNull();
  });
});

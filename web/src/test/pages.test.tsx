import { QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createAppQueryClient, HubRoutes } from "@/App";
import { ThemeProvider } from "@/lib/theme";
import { hubFetchMock } from "./hub-fetch";
import { hubFixture } from "./hub-fixture";

function renderAppAt(initialRoute: string) {
  const queryClient = createAppQueryClient();
  return render(
    <ThemeProvider>
      <QueryClientProvider client={queryClient}>
        <MemoryRouter initialEntries={[initialRoute]}>
          <HubRoutes />
        </MemoryRouter>
      </QueryClientProvider>
    </ThemeProvider>,
  );
}

describe("Tokonomi Hub Web UI pages", () => {
  beforeEach(() => {
    hubFixture.reset();
    window.localStorage.clear();
    vi.stubGlobal("fetch", hubFetchMock);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("renders Overview KPIs, subscription ROI cards, unpriced model warning, and SSE badge", async () => {
    renderAppAt("/");

    expect(await screen.findByText("Overall Subscription ROI")).toBeInTheDocument();
    expect(screen.getByText(/12 codex-auto-review events estimated using gpt-5.6-luna/i)).toBeInTheDocument();
    expect(screen.getByText(/Unpriced models detected/i)).toBeInTheDocument();
    expect(screen.getByText(/claude-experimental-preview-202612/i)).toBeInTheDocument();
    expect(screen.getByTestId("sse-indicator")).toHaveTextContent(/Live SSE|Connecting|Stream Offline/);
    expect(screen.getByText("mbp-m4-max.local")).toBeInTheDocument();

    const user = userEvent.setup();
    const themeBtn = screen.getByRole("button", { name: /Switch to light theme/i });
    await user.click(themeBtn);
    expect(document.documentElement.classList.contains("dark")).toBe(false);
  });

  it("switches Attribution breakdowns across Machine, Project, Tool, Model, Subagent, and Day", async () => {
    const user = userEvent.setup();
    renderAppAt("/attribution");

    expect(await screen.findByText("dev/tokonomi")).toBeInTheDocument();

    await user.click(screen.getByRole("tab", { name: "Model" }));
    expect(await screen.findByText("claude-opus-4-5")).toBeInTheDocument();

    await user.click(screen.getByRole("tab", { name: "Subagent" }));
    expect(await screen.findByText("Subagent Workers")).toBeInTheDocument();

    await user.click(screen.getByRole("tab", { name: "Machine" }));
    expect(await screen.findByText("workstation-nixos")).toBeInTheDocument();
  });

  it("filters Sessions and drills down into Session Detail waterfall and subagent tree", async () => {
    const user = userEvent.setup();
    renderAppAt("/sessions");

    expect(await screen.findByText("sess-cl-9f2a41")).toBeInTheDocument();
    expect(screen.getByText("sess-cx-7c1b80")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Codex" }));
    await waitFor(() => {
      expect(screen.queryByText("sess-cl-9f2a41")).not.toBeInTheDocument();
    });
    expect(screen.getByText("sess-cx-7c1b80")).toBeInTheDocument();

    await user.click(screen.getByText("sess-cx-7c1b80"));
    expect(await screen.findByText("Parent & Subagent Tree")).toBeInTheDocument();
    expect(screen.getByText("Step Execution Waterfall")).toBeInTheDocument();
    expect(screen.getByText("Codebase Explorer (read-only)")).toBeInTheDocument();
  });

  it.each(["codex", "legacy", "search"])("scopes shared session IDs via %s links", async (route) => {
    const user = userEvent.setup();
    const fetch = vi.fn(hubFetchMock);
    vi.stubGlobal("fetch", fetch);
    const claude = hubFixture.sessions[0];
    const codex = { ...claude, tool: "codex" as const };
    hubFixture.sessions.push(codex);
    const { machine_id, session_id } = claude;
    hubFixture.transcripts[`${machine_id}::codex::${session_id}`] = [
      { ...hubFixture.transcripts[`${machine_id}::claude_code::${session_id}`][0], content: "Codex only" },
    ];
    const path = `${machine_id}/${session_id}`;
    const tool = route === "legacy" ? "claude_code" : "codex";
    if (route === "legacy") {
      renderAppAt(`/traces?machine=${machine_id}&session=${session_id}`);
    } else if (route === "search") {
      renderAppAt("/traces");
      await screen.findByRole("button", { name: "Delete Trace" });
      expect(fetch).toHaveBeenCalledWith(`/api/v1/traces/sessions/${path}?tool=claude_code`, expect.anything());
      await user.click(screen.getByText("Codex only"));
    } else {
      renderAppAt("/sessions");
      const links = await screen.findAllByRole("link", { name: session_id });
      await user.click(links.find((link) => link.getAttribute("href")?.endsWith("?tool=codex"))!);
      await user.click(await screen.findByText("Inspect Transcript"));
      expect(fetch).toHaveBeenCalledWith(`/api/v1/sessions/${path}?tool=codex`, expect.anything());
    }
    await user.click(await screen.findByRole("button", { name: "Delete Trace" }));
    const suffix = route === "legacy" ? "" : "?tool=codex";
    expect(fetch).toHaveBeenCalledWith(`/api/v1/traces/sessions/${path}${suffix}`, expect.anything());
    expect(screen.getByText(`Target: ${machine_id} / ${tool} / ${session_id}`)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Confirm Delete Trace" }));
    const deletes = fetch.mock.calls.filter(([, init]) => init?.method === "DELETE");
    expect(deletes).toHaveLength(1);
    expect(deletes[0][0]).toBe("/api/v1/traces");
    expect(JSON.parse(String(deletes[0][1]?.body))).toEqual({ machine_id, session_id, tool });
    expect(claude.has_traces).toBe(tool !== "claude_code");
    expect(codex.has_traces).toBe(tool !== "codex");
  });

  it("searches Traces with highlighted snippets and deletes trace preserving usage stats", async () => {
    const user = userEvent.setup();
    renderAppAt("/traces");

    const searchInput = await screen.findByLabelText("Search traces");
    await user.type(searchInput, "resolve_asset");

    await waitFor(() => {
      const marks = document.querySelectorAll("mark.trace-hit");
      expect(marks.length).toBeGreaterThan(0);
    });

    await waitFor(() => {
      expect(screen.getByText("#2").closest('[aria-current="true"]')).toBeTruthy();
    });

    await user.click(screen.getByRole("button", { name: /Delete Trace/i }));
    expect(
      await screen.findByText(/Usage statistics, token totals, API-equivalent costs/i),
    ).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /Confirm Delete Trace/i }));
    expect(
      await screen.findByText(/Usage events & subscription ROI were preserved/i),
    ).toBeInTheDocument();
  });

  it("mints a 15-min one-time join command and revokes a machine on Machines page", async () => {
    const user = userEvent.setup();
    renderAppAt("/machines");

    expect(await screen.findByText("mbp-m4-max.local")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /Add Machine/i }));
    const cmd = await screen.findByTestId("join-command-text");
    expect(cmd.textContent).toMatch(/^tokonomi agent enroll https:\/\/.+ tkj_/);
    expect(screen.getAllByText(/expires in 15 minutes/i).length).toBeGreaterThan(0);

    await user.click(screen.getByRole("button", { name: "Done" }));

    const revokeButtons = screen.getAllByRole("button", { name: /^Revoke$/i });
    await user.click(revokeButtons[0]);
    await user.click(screen.getByRole("button", { name: /Confirm Revoke/i }));

    await waitFor(() => {
      expect(screen.getAllByText("Revoked").length).toBeGreaterThan(0);
    });
  });

  it("handles Settings ETag 409 Conflict, broken external JSON banner, and Raw JSON tab", async () => {
    const user = userEvent.setup();
    renderAppAt("/settings");

    const urlInput = await screen.findByLabelText("hub.server.url");
    expect(urlInput).toHaveValue("https://hub.tokonomi.ts.net");

    hubFixture.simulateExternalConfigEdit();
    await user.type(urlInput, "/x");
    await user.click(screen.getByRole("button", { name: /Save config\.json/i }));

    expect(await screen.findByTestId("config-conflict-banner")).toBeInTheDocument();

    // Overwrite remote using latest ETag clears the conflict banner.
    await user.click(screen.getByRole("button", { name: /Overwrite Remote/i }));
    await waitFor(() => {
      expect(screen.queryByTestId("config-conflict-banner")).not.toBeInTheDocument();
    });

    cleanup();
    hubFixture.simulateBrokenExternalJson();
    renderAppAt("/settings");
    expect(await screen.findByTestId("broken-json-banner")).toBeInTheDocument();

    // Jump straight into Raw JSON tab.
    await user.click(screen.getByRole("button", { name: /Inspect Raw JSON/i }));
    const rawArea = await screen.findByLabelText("Raw config.json editor");
    expect(JSON.parse((rawArea as HTMLTextAreaElement).value)).toEqual(
      hubFixture.getConfig().config,
    );
  });
});

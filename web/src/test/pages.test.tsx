import { QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { createAppQueryClient, HubRoutes } from "@/App";
import { ThemeProvider } from "@/lib/theme";
import { hubFixture } from "./hub-fixture";

vi.mock("@/api/client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/api/client")>();
  const { hubFixture: f } = await import("./hub-fixture");
  const found = <T,>(v: T | null, msg: string): T => {
    if (!v) throw new actual.HttpError(404, msg);
    return v;
  };
  return {
    ...actual,
    hubApi: {
      getOverview: async (range = "30d") => f.getOverview(range),
      getAttribution: async (groupBy: Parameters<typeof f.getAttribution>[0], range = "30d") =>
        f.getAttribution(groupBy, range),
      getSessions: async (filters?: Parameters<typeof f.getSessions>[0]) => {
        const sessions = f.getSessions(filters);
        return { sessions, total: sessions.length };
      },
      getSessionDetail: async (m: string, s: string) =>
        found(f.getSessionDetail(m, s), "Session not found"),
      searchTraces: async (q: string, filters?: Parameters<typeof f.searchTraces>[1]) =>
        f.searchTraces(q, filters),
      getTraceSession: async (m: string, s: string) =>
        found(f.getTraceSession(m, s), "Trace transcript not found"),
      deleteTraces: async (req: Parameters<typeof f.deleteTraces>[0]) => f.deleteTraces(req),
      getMachines: async () => [...f.machines],
      createJoinToken: async (req: Parameters<typeof f.createJoinToken>[0]) =>
        f.createJoinToken(req),
      revokeMachine: async (id: string) => f.revokeMachine(id),
      getConfig: async () => f.getConfig(),
      saveConfig: async (config: Parameters<typeof f.updateConfig>[0], ifMatch: string) => {
        const result = f.updateConfig(config, ifMatch);
        if (!result.ok) {
          throw new actual.ConfigConflictError("hub.json was modified externally", result.latest);
        }
        return result.response;
      },
    },
  };
});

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

  it("searches Traces with highlighted snippets and deletes trace preserving usage stats", async () => {
    const user = userEvent.setup();
    renderAppAt("/traces");

    const searchInput = await screen.findByLabelText("Search traces");
    await user.type(searchInput, "resolve_asset");

    await waitFor(() => {
      const marks = document.querySelectorAll("mark.trace-hit");
      expect(marks.length).toBeGreaterThan(0);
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
    expect((rawArea as HTMLTextAreaElement).value).toContain("trailing comma");
  });
});

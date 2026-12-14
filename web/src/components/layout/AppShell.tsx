import {
  Activity,
  BarChart3,
  Cpu,
  FileSearch,
  GitBranch,
  Moon,
  Blocks,
  Radio,
  Settings,
  Sun,
} from "lucide-react";
import type { ReactNode } from "react";
import { NavLink } from "react-router-dom";
import type { HubStreamState } from "@/api/hub/stream";
import { formatRelativeTime } from "@/lib/format";
import { useTheme } from "@/lib/theme";
import { cn } from "@/lib/utils";

const NAV_ITEMS = [
  { to: "/", label: "Overview", icon: Activity, end: true },
  { to: "/attribution", label: "Attribution", icon: BarChart3, end: false },
  { to: "/sessions", label: "Sessions", icon: GitBranch, end: false },
  { to: "/traces", label: "Traces", icon: FileSearch, end: false },
  { to: "/machines", label: "Machines", icon: Cpu, end: false },
  { to: "/integrations", label: "Integrations", icon: Blocks, end: false },
  { to: "/settings", label: "Settings", icon: Settings, end: false },
] as const;

export function AppShell({
  stream,
  children,
}: {
  stream: HubStreamState;
  children: ReactNode;
}) {
  const { theme, toggleTheme } = useTheme();

  const streamMeta = {
    connected: {
      dot: "bg-emerald-500 animate-pulse",
      label: "Live SSE",
      text: "text-emerald-400",
    },
    connecting: {
      dot: "bg-amber-500 animate-pulse",
      label: "Connecting",
      text: "text-amber-400",
    },
    offline: {
      dot: "bg-rose-500",
      label: "Stream Offline",
      text: "text-rose-400",
    },
  }[stream.status];

  return (
    <div className="min-h-screen md:flex bg-[var(--bg-canvas)] text-[var(--text-primary)]">
      <aside className="grid grid-cols-[1fr_auto] border-b md:sticky md:top-0 md:flex md:h-screen md:w-52 md:shrink-0 md:flex-col md:border-r md:border-b-0 lg:w-56 border-[var(--border-hairline)] bg-[var(--bg-panel)]">
        <div className="flex h-13 items-center gap-2.5 border-b border-[var(--border-hairline)] px-4">
          <div className="flex h-6 w-6 items-center justify-center rounded-md border border-[var(--border-strong)] bg-[var(--bg-canvas)]">
            <span className="font-mono text-xs font-bold tracking-tight">T</span>
          </div>
          <div className="leading-none">
            <div className="text-xs font-semibold tracking-tight">Tokonomi</div>
            <div className="mt-0.5 font-mono text-[10px] text-[var(--text-muted)]">
              hub · observability
            </div>
          </div>
        </div>

        <nav aria-label="Main navigation" className="col-span-2 row-start-2 grid flex-1 grid-cols-4 gap-0.5 px-2 py-2 md:block md:space-y-0.5 md:p-2.5">
          {NAV_ITEMS.map(({ to, label, icon: Icon, end }) => (
            <NavLink
              key={to}
              to={to}
              end={end}
              className={({ isActive }) =>
                cn(
                  "flex flex-col items-center gap-1 rounded-md px-1 py-1.5 text-[11px] font-medium transition-colors md:flex-row md:gap-2.5 md:px-2.5 md:text-xs",
                  isActive
                    ? "bg-[var(--bg-elevated)] text-[var(--text-primary)] shadow-[inset_0_0_0_1px_var(--border-hairline)]"
                    : "text-[var(--text-secondary)] hover:bg-[var(--bg-elevated)]/60 hover:text-[var(--text-primary)]",
                )
              }
            >
              <Icon className="h-3.5 w-3.5 shrink-0 opacity-80" />
              <span>{label}</span>
            </NavLink>
          ))}
        </nav>

        <div className="flex items-center gap-2 border-b border-[var(--border-hairline)] pr-3 md:block md:space-y-2 md:border-t md:border-b-0 md:p-3">
          <div
            className="flex items-center justify-between rounded-md border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-2.5 py-1.5"
            data-testid="sse-indicator"
          >
            <div className="flex items-center gap-2">
              <span className={cn("h-1.5 w-1.5 rounded-full", streamMeta.dot)} />
              <span className={cn("text-[11px] font-medium", streamMeta.text)}>
                {streamMeta.label}
              </span>
            </div>
            <Radio className="h-3 w-3 text-[var(--text-muted)]" />
          </div>

          {stream.lastEventAt && (
            <div className="hidden px-1 font-mono md:block text-[10px] text-[var(--text-muted)] tabular-nums">
              Sync {formatRelativeTime(stream.lastEventAt)}
            </div>
          )}

          <div className="flex items-center gap-1.5 md:pt-1">
            <button
              type="button"
              onClick={toggleTheme}
              aria-label={`Switch to ${theme === "dark" ? "light" : "dark"} theme`}
              className="flex h-7 w-7 items-center justify-center rounded-md border border-[var(--border-hairline)] bg-[var(--bg-elevated)] text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer"
            >
              {theme === "dark" ? (
                <Sun className="h-3.5 w-3.5" />
              ) : (
                <Moon className="h-3.5 w-3.5" />
              )}
            </button>
          </div>
        </div>
      </aside>

      <main className="min-w-0 flex-1">
        <div className="mx-auto max-w-[1400px] px-3 py-4 sm:px-6 sm:py-6">{children}</div>
      </main>
    </div>
  );
}

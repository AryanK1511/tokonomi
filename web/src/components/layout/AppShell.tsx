import {
  Activity,
  BarChart3,
  Cpu,
  FileSearch,
  GitBranch,
  Moon,
  Radio,
  Settings,
  Sparkles,
  Sun,
} from "lucide-react";
import type { ReactNode } from "react";
import { NavLink } from "react-router-dom";
import type { HubStreamState } from "@/api/stream";
import { formatRelativeTime } from "@/lib/format";
import { useTheme } from "@/lib/theme";
import { cn } from "@/lib/utils";

const NAV_ITEMS = [
  { to: "/", label: "Overview", icon: Activity, end: true },
  { to: "/attribution", label: "Attribution", icon: BarChart3, end: false },
  { to: "/sessions", label: "Sessions", icon: GitBranch, end: false },
  { to: "/traces", label: "Traces", icon: FileSearch, end: false },
  { to: "/machines", label: "Machines", icon: Cpu, end: false },
  { to: "/settings", label: "Settings", icon: Settings, end: false },
] as const;

export function AppShell({
  stream,
  demoMode,
  onToggleDemoMode,
  children,
}: {
  stream: HubStreamState;
  demoMode: boolean;
  onToggleDemoMode: () => void;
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
    demo: {
      dot: "bg-indigo-400 animate-pulse",
      label: "Demo Stream",
      text: "text-indigo-400",
    },
  }[stream.status];

  return (
    <div className="flex min-h-screen bg-[var(--bg-canvas)] text-[var(--text-primary)]">
      <aside className="sticky top-0 flex h-screen w-56 shrink-0 flex-col border-r border-[var(--border-hairline)] bg-[var(--bg-panel)]">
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

        <nav aria-label="Main navigation" className="flex-1 space-y-0.5 p-2.5">
          {NAV_ITEMS.map(({ to, label, icon: Icon, end }) => (
            <NavLink
              key={to}
              to={to}
              end={end}
              className={({ isActive }) =>
                cn(
                  "flex items-center gap-2.5 rounded-md px-2.5 py-1.5 text-xs font-medium transition-colors",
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

        <div className="space-y-2 border-t border-[var(--border-hairline)] p-3">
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
            <div className="px-1 font-mono text-[10px] text-[var(--text-muted)] tabular-nums">
              Sync {formatRelativeTime(stream.lastEventAt)}
            </div>
          )}

          <div className="flex items-center gap-1.5 pt-1">
            <button
              type="button"
              onClick={onToggleDemoMode}
              className={cn(
                "flex flex-1 items-center justify-center gap-1.5 rounded-md border px-2 py-1.5 text-[11px] font-medium transition-colors cursor-pointer",
                demoMode
                  ? "border-indigo-500/35 bg-indigo-500/12 text-indigo-400"
                  : "border-[var(--border-hairline)] bg-[var(--bg-elevated)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]",
              )}
              title="Toggle built-in demo dataset"
            >
              <Sparkles className="h-3 w-3" />
              {demoMode ? "Demo On" : "Live Hub"}
            </button>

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
        <div className="mx-auto max-w-[1400px] px-6 py-6">{children}</div>
      </main>
    </div>
  );
}

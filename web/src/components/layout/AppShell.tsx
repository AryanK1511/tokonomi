import { useEffect, useState, type ReactNode } from "react";
import {
  Activity,
  BarChart3,
  Cpu,
  FolderGit2,
  Moon,
  PanelLeft,
  Settings2,
  SquareTerminal,
  Sun,
} from "lucide-react";
import { Link, NavLink, useLocation, useSearchParams } from "react-router-dom";
import type { HubStreamState } from "@/api/hub/stream";
import { dimensions } from "@/api/hub/types";
import { ActivityHeader } from "@/components/activity/ActivityHeader";
import { ActivityClock } from "@/lib/activity";
import { useTheme } from "@/lib/theme";
import "./layout.css";

const destinations = [
  ["/", "Overview", Activity],
  ["/analytics", "Analytics", BarChart3],
  ["/sessions", "Sessions", SquareTerminal],
  ["/projects", "Projects", FolderGit2],
  ["/machines", "Machines", Cpu],
  ["/settings", "Settings", Settings2],
] as const;

const statusText = { connected: "Hub connected", connecting: "Connecting", offline: "Hub offline" };
const sidebarKey = "tokonomi-sidebar-collapsed";

function Navigation({ stream }: { stream: HubStreamState }) {
  const { theme, toggleTheme } = useTheme();
  const [collapsed, setCollapsed] = useState(() => {
    try {
      return window.localStorage.getItem(sidebarKey) === "true";
    } catch {
      return false;
    }
  });
  useEffect(() => {
    document.documentElement.classList.toggle("narrow-rail", collapsed);
    try {
      window.localStorage.setItem(sidebarKey, String(collapsed));
    } catch {
      // Private browsing can make storage unavailable.
    }
  }, [collapsed]);
  const [params] = useSearchParams();
  const next = new URLSearchParams();
  for (const key of ["range", "interval", "since_us", "until_us", "month", ...dimensions]) {
    for (const value of params.getAll(key)) next.append(key, value);
  }
  const search = next.toString();
  return (
    <aside className="rail">
      <div className="brand-row">
        <Link to={{ pathname: "/", search }} aria-label="Tokonomi home" className="brand">
          <img width="40" height="40" src="/favicon.svg" alt="" />
          <span>Tokonomi</span>
        </Link>
        <button
          type="button"
          className="rail-toggle"
          aria-label="Toggle sidebar"
          aria-expanded={!collapsed}
          onClick={() => setCollapsed(!collapsed)}
        >
          <PanelLeft size={15} />
        </button>
      </div>
      <nav aria-label="Primary">
        {destinations.map(([pathname, label, Icon]) => (
          <NavLink key={label} to={{ pathname, search }} aria-label={label} title={label}>
            <Icon size={16} strokeWidth={1.6} aria-hidden />
            <span>{label}</span>
          </NavLink>
        ))}
      </nav>
      <div className="rail-footer">
        <span className="status" title={statusText[stream.status]} data-testid="sse-indicator">
          <span className={"dot " + stream.status} aria-hidden />
          <span>{statusText[stream.status]}</span>
        </span>
        <button
          type="button"
          onClick={toggleTheme}
          title={theme === "dark" ? "Light theme" : "Dark theme"}
          aria-label={theme === "dark" ? "Switch to light theme" : "Switch to dark theme"}
        >
          {theme === "dark" ? <Sun size={16} /> : <Moon size={16} />}
        </button>
      </div>
    </aside>
  );
}

export function AppShell({ stream, children }: { stream: HubStreamState; children: ReactNode }) {
  const { pathname } = useLocation();
  const [now, setNow] = useState(Date.now);
  const page = destinations.find(([path]) => path === pathname)?.[1];
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(id);
  }, []);
  useEffect(() => {
    document.title = (page ?? "Session") + " · Tokonomi";
    document.documentElement.scrollTop = 0;
  }, [page, pathname]);

  return (
    <ActivityClock.Provider value={now}>
      <a className="skip-link" href="#main">
        Skip to content
      </a>
      <Navigation stream={stream} />
      <main id="main">
        <div className="workspace">
          {page && page !== "Settings" && <ActivityHeader title={page} />}
          {children}
        </div>
      </main>
    </ActivityClock.Provider>
  );
}

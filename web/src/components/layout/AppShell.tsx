import { useEffect, useRef, useState, type ReactNode } from "react";
import {
  Activity,
  BarChart3,
  CircleHelp,
  Gauge,
  CircleUserRound,
  Cpu,
  FolderGit2,
  Menu,
  PanelLeft,
  X,
  Settings2,
  SquareTerminal,
} from "lucide-react";
import { Link, NavLink, useLocation, useSearchParams } from "react-router-dom";
import { useAccountQuery } from "@/api/hub/auth";
import type { HubStreamState } from "@/api/hub/stream";
import { dimensions } from "@/api/hub/types";
import { ActivityHeader } from "@/components/activity/ActivityHeader";
import { ActivityClock } from "@/lib/activity";
import { Modal } from "@/components/ui/primitives";
import "./layout.css";

const destinations = [
  ["/", "Overview", Activity],
  ["/analytics", "Analytics", BarChart3],
  ["/subscriptions", "Subscriptions", Gauge],
  ["/sessions", "Sessions", SquareTerminal],
  ["/projects", "Projects", FolderGit2],
  ["/machines", "Machines", Cpu],
  ["/settings", "Settings", Settings2],
] as const;

const statusText = { connected: "Hub connected", connecting: "Connecting", offline: "Hub offline" };
const sidebarKey = "tokonomi-sidebar-collapsed";

function Navigation({ stream }: { stream: HubStreamState }) {
  const account = useAccountQuery();
  const name = account.data?.name || "Account";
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
  const [menuOpen, setMenuOpen] = useState(false);
  const [helpOpen, setHelpOpen] = useState(false);
  const menu = useRef<HTMLButtonElement>(null);
  const nav = useRef<HTMLElement>(null);
  useEffect(() => {
    if (menuOpen) nav.current?.querySelector("a")?.focus();
  }, [menuOpen]);
  const [params] = useSearchParams();
  const next = new URLSearchParams();
  for (const key of ["range", "interval", "since_us", "until_us", "month", ...dimensions]) {
    for (const value of params.getAll(key)) next.append(key, value);
  }
  const search = next.toString();
  next.set("section", "account");
  return (
    <aside
      className="rail"
      onKeyDown={(event) => {
        if (menuOpen && event.key === "Escape") {
          setMenuOpen(false);
          menu.current?.focus();
        }
      }}
    >
      <div className="brand-row">
        <Link
          to={{ pathname: "/", search }}
          aria-label="Tokonomi home"
          className="brand"
          onClick={() => setMenuOpen(false)}
        >
          <img width="40" height="40" src="/favicon.svg" alt="" />
          <span>Tokonomi</span>
        </Link>
        <button
          type="button"
          className="rail-toggle"
          aria-controls="primary-nav"
          aria-label="Toggle sidebar"
          aria-expanded={!collapsed}
          onClick={() => setCollapsed(!collapsed)}
        >
          <PanelLeft size={15} />
        </button>
      </div>
      <nav ref={nav} id="primary-nav" aria-label="Primary" data-open={menuOpen}>
        {destinations.map(([pathname, label, Icon]) => (
          <NavLink
            onClick={(event) => {
              if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
              if (menuOpen) {
                setMenuOpen(false);
                document.getElementById("main")?.focus({ preventScroll: true });
              }
            }}
            key={label}
            to={{ pathname, search }}
            aria-label={label}
            title={label}
          >
            <Icon size={16} strokeWidth={1.6} aria-hidden />
            <span>{label}</span>
          </NavLink>
        ))}
      </nav>
      <button
        type="button"
        className="rail-help"
        aria-label="Dashboard help"
        title="Dashboard help"
        onClick={() => setHelpOpen(true)}
      >
        <CircleHelp size={16} strokeWidth={1.6} aria-hidden />
        <span>Help</span>
      </button>
      <div className="rail-footer">
        <Link
          to={{ pathname: "/settings", search: next.toString() }}
          aria-label={account.data ? `Account for ${name}` : "Account settings"}
          title={name}
          onClick={() => setMenuOpen(false)}
        >
          <CircleUserRound size={19} strokeWidth={1.6} aria-hidden />
          <span dir="auto">{name}</span>
        </Link>
      </div>
      <button
        ref={menu}
        className="menu-toggle"
        type="button"
        aria-controls="primary-nav"
        aria-expanded={menuOpen}
        aria-label={menuOpen ? "Close navigation" : "Open navigation"}
        onClick={() => setMenuOpen(!menuOpen)}
      >
        {menuOpen ? <X size={20} /> : <Menu size={20} />}
      </button>
      <Modal
        open={helpOpen}
        onOpenChange={setHelpOpen}
        title="Dashboard help"
        description="Follow usage from a chart interval to the sessions behind it."
      >
        <div className="help-topics">
          <p>{statusText[stream.status]}</p>
          <section>
            <h3>Investigate a spike</h3>
            <p>
              Choose a time range and filters in Overview. Use the arrow keys to move between bars.
              Click a bar or press Enter to see contributing sessions. Drag across bars to zoom.
            </p>
          </section>
          <section>
            <h3>Compare costs</h3>
            <p>
              API-equivalent value estimates token usage at model rates. A partial estimate leaves
              out usage with missing rates. Reported charges include only amounts recorded by tools.
            </p>
          </section>
          <section>
            <h3>Find a conversation</h3>
            <p>
              Search Sessions for a term, expand the matches and open a turn. If a transcript is
              missing, check capture in Privacy &amp; Storage and scan status in Machines.
            </p>
          </section>
        </div>
      </Modal>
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
      <main id="main" tabIndex={-1}>
        <div className="workspace">
          <div
            role="status"
            data-testid="sse-indicator"
            className={stream.status === "offline" ? "connection-warning" : "sr-only"}
          >
            {statusText[stream.status]}
          </div>
          {page && page !== "Settings" && page !== "Subscriptions" && <ActivityHeader title={page} />}
          {children}
        </div>
      </main>
    </ActivityClock.Provider>
  );
}

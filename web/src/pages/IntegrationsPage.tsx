import { useState } from "react";
import { Link, useSearchParams } from "react-router-dom";
import {
  ArrowUpRight,
  Check,
  ChevronDown,
  CirclePlus,
  Plus,
  RefreshCw,
  Search,
  Settings2,
} from "lucide-react";
import {
  useIntegrationsQuery,
  type Integration,
  type IntegrationError,
  type IntegrationStatus,
  type MachineIntegration,
} from "@/api/hub/integrations";
import { useMachinesQuery } from "@/api/hub/machines";
import { Accounts } from "@/components/integrations/Accounts";
import { IntegrationIcon, matchesSearch, useCatalog } from "@/components/integrations/Catalog";
import { SourceEditor } from "@/components/integrations/SourceEditor";
import {
  Button,
  HubUnavailableBanner,
  Input,
  PageHeader,
  Panel,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
} from "@/components/ui/primitives";
import { formatRelativeTime } from "@/lib/format";
import { cn } from "@/lib/utils";

const labels: Record<IntegrationStatus, string> = {
  connected: "Connected",
  disabled: "Disabled",
  missing: "Not detected",
  detected: "Detected",
  error: "Needs attention",
};
const errors: Record<IntegrationError, string> = {
  source_unavailable: "Source unavailable",
  unsupported_format: "Unsupported format",
  invalid_definition: "Invalid tool definition",
  account_unavailable: "Account refresh failed",
};

function MachineState({
  row,
  host,
  account,
}: {
  row: MachineIntegration;
  host: string;
  account: boolean;
}) {
  const last =
    row.last_success_us != null ? new Date(row.last_success_us / 1000).toISOString() : null;
  const status = account && row.status === "disabled" ? "Disconnected" : labels[row.status];
  return (
    <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-[11px] text-[var(--text-secondary)]">
      <span
        className={cn(
          "inline-flex items-center gap-1.5 font-medium",
          row.status === "connected" && "text-[var(--status-ok)]",
          row.status === "error" && "text-[var(--status-err)]",
        )}
      >
        <span className="size-1.5 rounded-full bg-current" />
        {status}
      </span>
      <span className="max-w-48 truncate" title={row.machine_id}>
        {host}
      </span>
      {row.name && <span>{row.name}</span>}
      {!account && !row.allowed && row.status !== "disabled" && (
        <span className="text-[var(--status-warn)]">Outside Hub allowlist</span>
      )}
      {row.error && <span className="text-[var(--status-err)]">{errors[row.error]}</span>}
      <span className="text-[var(--text-muted)]" title={last ?? undefined}>
        {last
          ? "Last success " + formatRelativeTime(last)
          : account
            ? "No successful refresh yet"
            : "No successful scan yet"}
      </span>
    </div>
  );
}

function Source({
  item,
  machines,
  setup,
  compact,
}: {
  item: Integration;
  machines: Map<string, string>;
  setup: (item: Integration) => void;
  compact: boolean;
}) {
  const { local } = useCatalog();
  const isAccount = item.capabilities.includes("account");
  const active = item.machines.filter((m) => m.status !== "missing");
  const primary = active.find((m) => m.machine_id === local) ?? active[0];
  const others = item.machines.filter((m) => m !== primary);
  const host = (id: string) => (id === local ? "This machine" : (machines.get(id) ?? id));
  return (
    <article
      aria-label={item.name}
      className={cn(
        "flex min-w-0 gap-3 p-4",
        compact
          ? "flex-col rounded-lg border bg-[var(--bg-panel)]"
          : "flex-wrap items-start sm:flex-nowrap",
      )}
    >
      <div className="flex min-w-0 flex-1 items-start gap-3">
        <IntegrationIcon id={item.id} className="size-9 rounded-lg" />
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex flex-wrap items-center gap-1.5">
            <h3 className="break-words text-[13px] font-semibold [overflow-wrap:anywhere]">
              {item.name}
            </h3>
            {!item.built_in && (
              <span className="rounded border px-1.5 text-[10px] text-[var(--text-muted)]">
                {item.editable ? "Custom" : "Fleet"}
              </span>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-1.5 text-[11px] text-[var(--text-secondary)]">
            {item.capabilities.map((cap) => (
              <span key={cap} className="rounded bg-[var(--bg-elevated)] px-1.5 py-0.5 capitalize">
                {cap}
              </span>
            ))}
            {compact && !primary && !isAccount && <span>Not detected</span>}
          </div>
          {item.access && (
            <p className="text-[11px] leading-relaxed text-[var(--text-secondary)]">
              {item.access}
            </p>
          )}
          {primary && (
            <MachineState row={primary} account={isAccount} host={host(primary.machine_id)} />
          )}
          {primary && others.length > 0 && (
            <details className="pt-0.5">
              <summary className="cursor-pointer text-[11px] text-[var(--text-secondary)]">
                Across {item.machines.length} machines
              </summary>
              {others.map((row) => (
                <MachineState
                  key={row.machine_id}
                  row={row}
                  host={host(row.machine_id)}
                  account={isAccount}
                />
              ))}
            </details>
          )}
        </div>
      </div>
      <div className={cn("flex shrink-0 gap-2", compact && "items-center justify-between")}>
        {compact && (
          <span className="max-w-32 truncate font-mono text-[10px] text-[var(--text-muted)]">
            {item.id}
          </span>
        )}
        {item.editable || (isAccount && item.access) ? (
          <Button
            size="sm"
            aria-label={(isAccount ? "Manage accounts for " : "Configure ") + item.name}
            onClick={() => setup(item)}
          >
            {isAccount ? <CirclePlus size={13} /> : <Settings2 size={13} />}
            {isAccount ? (primary ? "Accounts" : "Add account") : "Configure"}
          </Button>
        ) : isAccount ? (
          <span className="text-[11px] text-[var(--text-muted)]">Managed remotely</span>
        ) : (
          <Link
            className="inline-flex items-center gap-1 text-xs text-[var(--text-secondary)] hover:underline"
            to="/settings"
          >
            Hub policy <ArrowUpRight size={13} />
          </Link>
        )}
      </div>
    </article>
  );
}

export function IntegrationsPage() {
  const query = useIntegrationsQuery();
  const machines = useMachinesQuery();
  const [params, setParams] = useSearchParams();
  const [editing, setEditing] = useState<string | null>(null);
  const [message, setMessage] = useState("");
  const [search, setSearch] = useState("");
  const [type, setType] = useState("all");
  const accounts = params.get("tab") === "accounts";
  const items = query.data?.integrations ?? [];
  const names = new Map((machines.data ?? []).map((m) => [m.machine_id, m.hostname]));
  const groups: Record<"Connected" | "Detected" | "Catalog", Integration[]> = {
    Connected: [],
    Detected: [],
    Catalog: [],
  };

  for (const item of items) {
    if (
      !matchesSearch(item, search) ||
      (type === "tools" && !item.capabilities.includes("usage")) ||
      (type === "accounts" && !item.capabilities.includes("account"))
    )
      continue;
    const statuses = item.machines.map((m) => m.status);
    if (statuses.includes("connected")) groups.Connected.push(item);
    else if (statuses.includes("detected") || statuses.includes("error"))
      groups.Detected.push(item);
    else groups.Catalog.push(item);
  }

  function setup(item: Integration) {
    setMessage("");
    if (item.capabilities.includes("account")) {
      setParams(
        item.machines.some((m) => m.status === "connected")
          ? { tab: "accounts" }
          : { tab: "accounts", provider: item.id },
      );
    } else setEditing(item.id);
  }

  return (
    <div className="space-y-5">
      <PageHeader
        title="Integrations"
        subtitle="Manage local usage sources, account connections and billing across your machines."
        actions={
          !accounts && (
            <>
              <Button
                size="icon"
                aria-label="Refresh integrations"
                onClick={() => {
                  void query.refetch();
                  void machines.refetch();
                }}
              >
                <RefreshCw size={14} className={query.isFetching ? "animate-spin" : ""} />
              </Button>
              <Button
                variant="default"
                onClick={() => {
                  setMessage("");
                  setEditing("");
                }}
              >
                <Plus size={15} />
                Add custom tool
              </Button>
            </>
          )
        }
      />
      <Tabs value={accounts ? "accounts" : "sources"} onValueChange={(tab) => setParams({ tab })}>
        <TabsList>
          <TabsTrigger value="sources">Sources</TabsTrigger>
          <TabsTrigger value="accounts">Billing accounts</TabsTrigger>
        </TabsList>
        <TabsContent value="sources" className="mt-4 space-y-5">
          {message && (
            <p role="status" className="flex items-center gap-1.5 text-xs text-[var(--status-ok)]">
              <Check size={14} />
              {message}
            </p>
          )}
          {query.error && (
            <HubUnavailableBanner error={query.error} onRetry={() => void query.refetch()} />
          )}
          {query.data?.rejected.map((id) => (
            <p key={id} role="alert" className="text-xs text-[var(--status-err)]">
              Invalid local definition · {id}
            </p>
          ))}
          <div className="flex flex-wrap items-center gap-2">
            <div className="relative min-w-44 flex-1">
              <Search size={14} className="absolute left-3 top-2.5 text-[var(--text-muted)]" />
              <Input
                type="search"
                aria-label="Search integrations"
                placeholder="Search by name, ID or capability…"
                value={search}
                className="h-9 pl-9"
                onChange={(e) => setSearch(e.target.value)}
              />
            </div>
            <div className="relative min-w-36">
              <select
                className="form-select h-9 appearance-none pr-8"
                value={type}
                aria-label="Integration type"
                onChange={(e) => setType(e.target.value)}
              >
                <option value="all">All integrations</option>
                <option value="tools">Usage sources</option>
                <option value="accounts">Accounts</option>
              </select>
              <ChevronDown size={13} className="pointer-events-none absolute top-3 right-3" />
            </div>
          </div>
          {query.isLoading && (
            <p role="status" className="text-xs">
              Loading integrations…
            </p>
          )}
          {query.data && Object.values(groups).every((g) => !g.length) && (
            <Panel className="p-6 text-center text-xs text-[var(--text-secondary)]">
              No matching integrations
            </Panel>
          )}
          {Object.entries(groups).map(([group, entries]) => {
            if (!entries.length) return null;
            const compact = group === "Catalog";
            const cards = entries.map((item) => (
              <Source key={item.id} item={item} setup={setup} compact={compact} machines={names} />
            ));
            return (
              <section key={group} aria-label={group}>
                <div className="mb-2 flex flex-wrap items-baseline gap-2">
                  <h2 className="text-sm font-semibold">{group}</h2>
                  <span className="font-mono text-xs tabular-nums text-[var(--text-muted)]">
                    {entries.length}
                  </span>
                  <span className="text-[11px] text-[var(--text-secondary)]">
                    {group === "Detected"
                      ? "Waiting for usage or setup"
                      : compact
                        ? "Other available and disabled integrations"
                        : ""}
                  </span>
                </div>
                {compact ? (
                  <div className="grid grid-cols-1 gap-2.5 lg:grid-cols-2 xl:grid-cols-3">
                    {cards}
                  </div>
                ) : (
                  <Panel className="divide-y divide-[var(--border-hairline)]">{cards}</Panel>
                )}
              </section>
            );
          })}
        </TabsContent>
        <TabsContent value="accounts" className="mt-4">
          <Accounts
            initialProvider={params.get("provider")}
            clearProvider={() => setParams({ tab: "accounts" }, { replace: true })}
          />
        </TabsContent>
      </Tabs>
      {editing !== null && (
        <SourceEditor
          id={editing || undefined}
          revision={query.data?.revision ?? null}
          close={() => setEditing(null)}
          saved={(notice) => {
            setEditing(null);
            setMessage(notice);
            setSearch("");
            setType("all");
          }}
        />
      )}
    </div>
  );
}

import { ClaudeSetup } from "@/components/integrations/ClaudeSetup";
import { LoadingRows } from "@/components/ui/Loading";
import { Plus, Search, Settings2 } from "lucide-react";
import { useState } from "react";
import {
  useIntegrationsQuery,
  type MachineIntegration,
  type IntegrationStatus,
  type IntegrationError,
} from "@/api/hub/integrations";
import { useProgressQuery } from "@/api/hub/progress";
import { useMachinesQuery } from "@/api/hub/machines";
import { IntegrationIcon, matchesSearch, useCatalog } from "@/components/integrations/Catalog";
import { SourceEditor } from "@/components/integrations/SourceEditor";
import { Button, Input } from "@/components/ui/primitives";
import { formatRelativeTime } from "@/lib/format";

const statuses: Record<IntegrationStatus, string> = {
  disabled: "Disabled",
  missing: "Not detected",
  detected: "Detected",
  error: "Needs attention",
};
const errors: Record<IntegrationError, string> = {
  unresolved_repair: "History repair pending",
  source_unavailable: "Source unavailable",
  unsupported_format: "Unsupported format",
  invalid_definition: "Invalid tool definition",
};

function MachineState({
  row,
  host,
  local,
  scanning,
}: {
  row: MachineIntegration;
  host: string;
  local: boolean;
  scanning: boolean;
}) {
  const last =
    row.last_success_us == null ? null : new Date(row.last_success_us / 1000).toISOString();
  const pending = scanning && row.status === "missing" && !last && !row.error;
  return (
    <div className="min-w-0 text-xs leading-5">
      <div className="flex flex-wrap items-center gap-x-2">
        <span className="max-w-full break-words font-medium" title={row.machine_id}>
          {host}
        </span>
        {row.name && <span className="break-words">{row.name}</span>}
        <span
          className={
            row.status === "detected" ? "text-[var(--status-ok)]" : "text-[var(--text-secondary)]"
          }
        >
          {pending ? "Scanning…" : statuses[row.status]}
        </span>
        {row.error && <span className="text-[var(--status-err)]">{errors[row.error]}</span>}
      </div>
      <div className="flex flex-wrap gap-x-2 text-[var(--text-secondary)]">
        {local ? (
          row.allowed && <span>Enabled</span>
        ) : (
          <span className={!row.allowed ? "text-[var(--status-warn)]" : undefined}>
            {row.allowed ? "Uploads allowed" : "Outside Hub allowlist"}
          </span>
        )}
        <span title={last ?? undefined}>
          {pending ? "Waiting for first scan results" : last ? "Last success " + formatRelativeTime(last) : "No successful scan yet"}
        </span>
      </div>
    </div>
  );
}

export function IntegrationsPage({ locked = false }: { locked?: boolean }) {
  const [search, setSearch] = useState("");
  const [editor, setEditor] = useState<{ id?: string; revision: string | null } | null>(null);
  const [saved, setSaved] = useState("");
  const query = useIntegrationsQuery();
  const { data: machines } = useMachinesQuery();
  const { data: progress } = useProgressQuery();
  const stages = new Map(
    progress?.machines.filter((m) => m.status === "online").map((m) => [m.machine_id, m.tools]),
  );
  function scanning(machine: string, id: string) {
    const tool = stages.get(machine)?.[id];
    return !!tool && (
      tool.indexing === "running" ||
      tool.usage.processed < tool.usage.total ||
      tool.capture.processed < tool.capture.total
    );
  }
  const { tools, local } = useCatalog();
  const hosts = new Map(machines?.map((m) => [m.machine_id, m.hostname]));
  const visible = tools.filter(
    (item) =>
      matchesSearch(item, search) ||
      item.machines.some((m) =>
        (hosts.get(m.machine_id) ?? m.machine_id)
          .toLowerCase()
          .includes(search.trim().toLowerCase()),
      ),
  );
  function edit(id?: string) {
    setSaved("");
    setEditor({ id, revision: query.data?.revision ?? null });
  }
  if (query.isError)
    return (
      <div role="alert" className="flex items-center gap-3 text-sm">
        Could not load integrations.
        <Button onClick={() => void query.refetch()}>Retry</Button>
      </div>
    );
  if (!query.data) return <LoadingRows label="Loading integrations" kind="sessions" />;
  return (
    <section aria-label="Integration catalog" className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <label className="relative min-w-44 flex-1 sm:max-w-sm">
          <Search
            size={14}
            aria-hidden
            className="absolute top-1/2 left-3 -translate-y-1/2 text-[var(--text-secondary)]"
          />
          <Input
            type="search"
            aria-label="Search integrations"
            className="h-9 pl-9"
            placeholder="Find a tool or machine"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
        </label>
        <Button onClick={() => edit()} disabled={locked}>
          <Plus size={15} />
          Add custom tool
        </Button>
      </div>
      {locked && (
        <p role="status" className="text-sm">
          Save or discard your settings changes before editing a source.
        </p>
      )}
      {saved && (
        <p role="status" className="text-sm text-[var(--status-ok)]">
          {saved}
        </p>
      )}
      {query.data.rejected.map((item) => (
        <p key={item} role="alert" className="text-sm text-[var(--status-err)]">
          Invalid definition for {item}
        </p>
      ))}
      <div className="divide-y divide-[var(--border-hairline)] border-y border-[var(--border-hairline)]">
        {visible.map((item) => (
          <article
            aria-label={item.name}
            key={item.id}
            className="grid min-w-0 grid-cols-[minmax(0,1fr)_auto] items-start gap-x-4 gap-y-3 py-5 sm:grid-cols-[minmax(0,1fr)_minmax(0,1.2fr)_7rem]"
          >
            <div className="flex min-w-0 items-center gap-3">
              <IntegrationIcon id={item.id} className="size-9 rounded-lg" />
              <div className="min-w-0">
                <h3 className="break-words text-sm font-semibold">{item.name}</h3>
                <p className="mt-1 text-xs text-[var(--text-secondary)]">
                  {item.capabilities
                    .map((c) => (c === "traces" ? "Transcripts" : "Usage"))
                    .join(" · ")}
                </p>
              </div>
            </div>
            <div className="col-span-2 row-start-2 min-w-0 space-y-2 sm:col-span-1 sm:col-start-2 sm:row-start-1">
              {item.machines.map((row) => (
                <MachineState
                  key={row.machine_id}
                  row={row}
                  scanning={scanning(row.machine_id, item.id)}
                  local={row.machine_id === local}
                  host={
                    row.machine_id === local
                      ? "This machine"
                      : (hosts.get(row.machine_id) ?? row.machine_id)
                  }
                />
              ))}
              {item.id === "claude_code" && <ClaudeSetup />}
              {!item.machines.length && <span className="text-xs">Historical usage only</span>}
            </div>
            {item.editable ? (
              <Button
                className="justify-self-end"
                disabled={locked}
                aria-label={"Configure " + item.name}
                onClick={() => edit(item.id)}
              >
                <Settings2 size={14} />
                Configure
              </Button>
            ) : (
              <span className="justify-self-end text-xs leading-8 text-[var(--text-secondary)]">
                Remote only
              </span>
            )}
          </article>
        ))}
        {!visible.length && (
          <p className="py-6 text-sm">
            {search ? "No matching integrations." : "Add a custom tool to start collecting usage."}
          </p>
        )}
      </div>
      {editor && (
        <SourceEditor
          {...editor}
          close={() => setEditor(null)}
          saved={(message) => {
            setSaved(message);
            setSearch("");
            setEditor(null);
          }}
        />
      )}
    </section>
  );
}

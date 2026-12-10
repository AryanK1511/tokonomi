import { useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import {
  createColumnHelper,
  flexRender,
  getCoreRowModel,
  getSortedRowModel,
  type SortingState,
  useReactTable,
} from "@tanstack/react-table";
import {
  ArrowUpDown,
  ChevronRight,
  FileText,
  GitBranch,
  Search,
} from "lucide-react";
import { Link, useNavigate } from "react-router-dom";
import { hubApi } from "@/api/client";
import type { SessionSummary } from "@/api/types";
import {
  HubUnavailableBanner,
  Input,
  PageHeader,
  Panel,
  ToolBadge,
} from "@/components/ui/primitives";
import {
  ALL_TOOLS,
  formatDuration,
  formatRelativeTime,
  formatTokens,
  formatUsdFromNanodollars,
  shortProjectName,
  TOOL_META,
} from "@/lib/format";
import { cn } from "@/lib/utils";

const columnHelper = createColumnHelper<SessionSummary>();

export function SessionsPage({
  demoMode,
  onEnableDemo,
}: {
  demoMode: boolean;
  onEnableDemo: () => void;
}) {
  const navigate = useNavigate();
  const [toolFilter, setToolFilter] = useState<string>("all");
  const [machineFilter, setMachineFilter] = useState<string>("all");
  const [query, setQuery] = useState("");
  const [sorting, setSorting] = useState<SortingState>([
    { id: "started_at", desc: true },
  ]);

  const machinesQuery = useQuery({
    queryKey: ["machines", demoMode],
    queryFn: () => hubApi.getMachines(),
  });

  const sessionsQuery = useQuery({
    queryKey: ["sessions", toolFilter, machineFilter, query, demoMode],
    queryFn: () =>
      hubApi.getSessions({
        tool: toolFilter,
        machine_id: machineFilter,
        q: query,
      }),
  });

  const columns = useMemo(
    () => [
      columnHelper.accessor("session_id", {
        header: "Session",
        cell: (info) => {
          const s = info.row.original;
          return (
            <div className="flex items-center gap-2">
              <ToolBadge tool={s.tool} compact />
              <div>
                <Link
                  to={`/sessions/${encodeURIComponent(s.machine_id)}/${encodeURIComponent(s.session_id)}`}
                  className="font-mono text-xs font-medium text-[var(--text-primary)] hover:underline"
                >
                  {s.session_id}
                </Link>
                <div className="font-mono text-[11px] text-[var(--text-muted)]">
                  {shortProjectName(s.project)}
                </div>
              </div>
            </div>
          );
        },
      }),
      columnHelper.accessor("machine_hostname", {
        header: "Machine",
        cell: (info) => (
          <span className="font-mono text-xs text-[var(--text-secondary)]">
            {info.getValue()}
          </span>
        ),
      }),
      columnHelper.accessor("model", {
        header: "Model",
        cell: (info) => (
          <span className="font-mono text-xs text-[var(--text-primary)]">
            {info.getValue()}
          </span>
        ),
      }),
      columnHelper.accessor("subagent_count", {
        header: "Subagents",
        cell: (info) => {
          const n = info.getValue();
          return (
            <span className="inline-flex items-center gap-1 font-mono text-xs tabular-nums text-[var(--text-secondary)]">
              <GitBranch className="h-3 w-3 opacity-60" />
              {n}
            </span>
          );
        },
      }),
      columnHelper.accessor("total_tokens", {
        header: "Tokens",
        cell: (info) => (
          <span className="font-mono text-xs tabular-nums">
            {formatTokens(info.getValue())}
          </span>
        ),
      }),
      columnHelper.accessor("cost_nanodollars", {
        header: "API Cost",
        cell: (info) => (
          <span className="font-mono text-xs font-semibold tabular-nums">
            {formatUsdFromNanodollars(info.getValue())}
          </span>
        ),
      }),
      columnHelper.accessor("duration_ms", {
        header: "Duration",
        cell: (info) => (
          <span className="font-mono text-xs text-[var(--text-secondary)] tabular-nums">
            {formatDuration(info.getValue())}
          </span>
        ),
      }),
      columnHelper.accessor("started_at", {
        header: "Started",
        cell: (info) => (
          <div className="flex items-center justify-end gap-2">
            {info.row.original.has_traces && (
              <span
                title="Trace transcript archived"
                className="inline-flex items-center gap-1 rounded border border-[var(--border-hairline)] bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[10px] text-[var(--text-secondary)]"
              >
                <FileText className="h-2.5 w-2.5" />
                trace
              </span>
            )}
            <span className="font-mono text-[11px] text-[var(--text-muted)] tabular-nums">
              {formatRelativeTime(info.getValue())}
            </span>
            <ChevronRight className="h-3.5 w-3.5 text-[var(--text-muted)]" />
          </div>
        ),
      }),
    ],
    [],
  );

  const table = useReactTable({
    data: sessionsQuery.data?.sessions ?? [],
    columns,
    state: { sorting },
    onSortingChange: setSorting,
    getCoreRowModel: getCoreRowModel(),
    getSortedRowModel: getSortedRowModel(),
  });

  if (sessionsQuery.error) {
    return (
      <div>
        <PageHeader
          title="Sessions"
          subtitle="Inspect sessions, nested subagent trees, and per-step token burn waterfalls"
        />
        <HubUnavailableBanner
          error={sessionsQuery.error as Error}
          onEnableDemo={onEnableDemo}
          onRetry={() => void sessionsQuery.refetch()}
        />
      </div>
    );
  }

  return (
    <div className="space-y-5">
      <PageHeader
        title="Sessions"
        subtitle="Filterable session stream across machines with subagent drill-down waterfalls"
      />

      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap items-center gap-2">
          <div className="inline-flex items-center gap-0.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-panel)] p-0.5">
            <button
              type="button"
              onClick={() => setToolFilter("all")}
              className={cn(
                "rounded-md px-2.5 py-1 text-xs font-medium cursor-pointer",
                toolFilter === "all"
                  ? "bg-[var(--bg-elevated)] text-[var(--text-primary)]"
                  : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]",
              )}
            >
              All Tools
            </button>
            {ALL_TOOLS.map((tool) => (
              <button
                key={tool}
                type="button"
                onClick={() => setToolFilter(tool)}
                className={cn(
                  "rounded-md px-2.5 py-1 text-xs font-medium cursor-pointer",
                  toolFilter === tool
                    ? "bg-[var(--bg-elevated)] text-[var(--text-primary)]"
                    : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]",
                )}
              >
                {TOOL_META[tool].shortLabel}
              </button>
            ))}
          </div>

          <select
            aria-label="Filter by machine"
            value={machineFilter}
            onChange={(e) => setMachineFilter(e.target.value)}
            className="h-8 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-panel)] px-2.5 font-mono text-xs text-[var(--text-primary)] focus:outline-none"
          >
            <option value="all">All Machines</option>
            {(machinesQuery.data ?? []).map((m) => (
              <option key={m.machine_id} value={m.machine_id}>
                {m.hostname}
              </option>
            ))}
          </select>
        </div>

        <div className="relative w-64">
          <Search className="pointer-events-none absolute top-2 left-2.5 h-3.5 w-3.5 text-[var(--text-muted)]" />
          <Input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search session, model, project…"
            className="pl-8"
          />
        </div>
      </div>

      <Panel className="overflow-hidden">
        <div className="overflow-x-auto">
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              {table.getHeaderGroups().map((hg) => (
                <tr
                  key={hg.id}
                  className="border-b border-[var(--border-hairline)] bg-[var(--bg-elevated)]/60 text-[11px] font-medium text-[var(--text-secondary)]"
                >
                  {hg.headers.map((header) => (
                    <th key={header.id} className="px-3.5 py-2.5">
                      <button
                        type="button"
                        onClick={header.column.getToggleSortingHandler()}
                        className="inline-flex items-center gap-1 hover:text-[var(--text-primary)] cursor-pointer"
                      >
                        {flexRender(
                          header.column.columnDef.header,
                          header.getContext(),
                        )}
                        <ArrowUpDown className="h-3 w-3 opacity-50" />
                      </button>
                    </th>
                  ))}
                </tr>
              ))}
            </thead>
            <tbody>
              {sessionsQuery.isLoading ? (
                <tr>
                  <td
                    colSpan={columns.length}
                    className="px-4 py-8 text-center text-[var(--text-muted)]"
                  >
                    Loading sessions…
                  </td>
                </tr>
              ) : table.getRowModel().rows.length === 0 ? (
                <tr>
                  <td
                    colSpan={columns.length}
                    className="px-4 py-8 text-center text-[var(--text-muted)]"
                  >
                    No sessions match the active filters.
                  </td>
                </tr>
              ) : (
                table.getRowModel().rows.map((row) => {
                  const s = row.original;
                  return (
                    <tr
                      key={row.id}
                      onClick={() =>
                        navigate(
                          `/sessions/${encodeURIComponent(s.machine_id)}/${encodeURIComponent(s.session_id)}`,
                        )
                      }
                      className="cursor-pointer border-b border-[var(--border-hairline)] last:border-b-0 hover:bg-[var(--bg-elevated)]/55"
                    >
                      {row.getVisibleCells().map((cell) => (
                        <td
                          key={cell.id}
                          className="px-3.5 py-2.5 whitespace-nowrap"
                        >
                          {flexRender(
                            cell.column.columnDef.cell,
                            cell.getContext(),
                          )}
                        </td>
                      ))}
                    </tr>
                  );
                })
              )}
            </tbody>
          </table>
        </div>
      </Panel>
    </div>
  );
}

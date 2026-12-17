import { useId, useState } from "react";
import { ChevronDown, ChevronRight, Folder, FolderOpen, GitBranch } from "lucide-react";
import {
  useAttributionQuery,
  type AttributionGroupBy,
  type AttributionRow,
} from "@/api/hub/attribution";
import { useSessionsQuery } from "@/api/hub/sessions";
import type { ActivityFilters, Measure } from "@/api/hub/types";
import { IntegrationIcon, useCatalog } from "@/components/integrations/Catalog";
import { SessionRows } from "@/components/sessions/SessionRows";
import { Button } from "@/components/ui/primitives";
import { useActivity } from "@/lib/activity";
import { formatApiValue, formatInteger, formatPercentFromBps, groupLabel } from "@/lib/format";
import { projectRows } from "./projectRows";
import "./activity-tables.css";

export const groupNames = {
  project: "Project",
  tool: "Tool",
  model: "Model",
  provider: "Provider",
  machine: "Machine",
  subagent: "Subagent",
  day: "Day",
} satisfies Record<AttributionGroupBy, string>;

function withinGroup(group: AttributionGroupBy, row: AttributionRow, filters: ActivityFilters) {
  switch (group) {
    case "day": {
      if (row.start_us == null || row.end_us == null) return null;
      const bounds = { ...filters, since_us: row.start_us, until_us: row.end_us };
      delete bounds.range;
      return bounds;
    }
    case "subagent":
      return { ...filters, subagents: row.is_subagent ? "only" : "exclude" };
    case "machine":
      return { ...filters, machine_id: row.key };
    default:
      return { ...filters, [group]: row.key };
  }
}

function Matches({ filters, measure }: { filters: ActivityFilters; measure: Measure }) {
  const query = useSessionsQuery({ ...filters, measure });
  if (query.isError)
    return (
      <p role="alert" className="p-4">
        Couldn’t load sessions. <Button onClick={() => query.refetch()}>Retry</Button>
      </p>
    );
  if (!query.data)
    return (
      <p role="status" className="p-4">
        Loading sessions…
      </p>
    );
  if (!query.data.sessions.length) return <p className="p-4">No matching sessions.</p>;
  return <SessionRows sessions={query.data.sessions} measure={measure} showShares />;
}

export function Breakdown({ group, tree = false }: { group: AttributionGroupBy; tree?: boolean }) {
  const { filters } = useActivity();
  const query = useAttributionQuery(group, filters);
  const [open, setOpen] = useState<string>();
  const [collapsed, setCollapsed] = useState(new Set<string>());
  const id = useId();
  const catalog = useCatalog();

  if (query.isError)
    return (
      <p role="alert" className="activity-state">
        Couldn’t load activity. <Button onClick={() => query.refetch()}>Retry</Button>
      </p>
    );
  if (!query.data) return <p role="status" className="activity-state">Loading activity…</p>;
  if (!query.data.rows.length)
    return <p role="status" className="activity-state">No matching activity. Try another time range or clear a filter.</p>;

  const measure = query.data.total_cost_nanodollars > 0 ? "cost" : "tokens";
  const entries = tree
    ? projectRows(query.data.rows, collapsed)
    : query.data.rows.map((row) => ({ kind: "project" as const, row, depth: 0, label: undefined }));
  const shareLabel = measure === "cost" ? "Value share" : "Token share";
  return (
    <div className="activity-table">
      <table
        aria-label={groupNames[group] + " activity"}
        className="activity-breakdown w-full text-right text-[13px]"
      >
        <thead className="text-[var(--text-secondary)]">
          <tr className="[&>th]:px-3 [&>th]:py-2.5 [&>th]:font-medium">
            <th className="text-left">{groupNames[group]}</th>
            <th>Sessions</th>
            <th>Tokens</th>
            <th>API-equivalent value</th>
            <th>{shareLabel}</th>
          </tr>
        </thead>
        {entries.map((entry) => {
          if (entry.kind === "section") {
            return (
              <tbody key={entry.key}>
                <tr>
                  <th colSpan={5} scope="rowgroup" className="px-3 py-3 text-left text-xs font-medium text-[var(--text-secondary)]">
                    {entry.label}
                  </th>
                </tr>
              </tbody>
            );
          }
          const indent = { paddingInlineStart: Math.min(entry.depth, 5) * 18 };
          if (entry.kind === "folder") {
            const closed = collapsed.has(entry.key);
            const Icon = closed ? Folder : FolderOpen;
            const Arrow = closed ? ChevronRight : ChevronDown;
            return (
              <tbody key={entry.key} className="border-y bg-[var(--bg-panel)]">
                <tr>
                  <th colSpan={5} style={indent} className="text-left font-medium">
                    <button
                      type="button"
                      className="flex min-h-12 w-full cursor-pointer items-center gap-2 px-3 text-left"
                      aria-expanded={!closed}
                      onClick={() => {
                        const next = new Set(collapsed);
                        if (closed) next.delete(entry.key);
                        else next.add(entry.key);
                        setCollapsed(next);
                      }}
                    >
                      <Arrow aria-hidden className="size-4 shrink-0" />
                      <Icon aria-hidden className="size-4 shrink-0 text-[var(--accent)]" />
                      <span className="flex-1">{entry.label}</span>
                      <span className="font-mono text-xs tabular-nums">
                        {formatInteger(entry.tokens)} tokens
                      </span>
                    </button>
                  </th>
                </tr>
              </tbody>
            );
          }
          const { row } = entry;
          const expanded = open === row.key;
          const label =
            group === "tool" ? catalog.meta(row.key).label : groupLabel(group, row.key, row.label);
          const showKey = (group === "project" || group === "machine") && row.key !== row.label;
          const scoped = withinGroup(group, row, filters);
          const Chevron = expanded ? ChevronDown : ChevronRight;
          const unpriced = row.unpriced_events > 0 && row.unpriced_events === row.event_count;
          return (
            <tbody key={row.key} className="border-y">
              <tr className="activity-summary font-mono tabular-nums [&>td]:px-3">
                <th scope="row" style={tree ? indent : undefined} className="max-w-80 text-left font-medium">
                  <button
                    type="button"
                    onClick={() => setOpen(expanded ? undefined : row.key)}
                    aria-expanded={expanded}
                    aria-controls={expanded ? id : undefined}
                    className="flex min-h-12 w-full cursor-pointer items-center gap-2 px-3 py-2 text-left"
                  >
                    <Chevron aria-hidden className="size-4 shrink-0 text-[var(--text-secondary)]" />
                    {tree && !entry.label && row.key.includes("/") && (
                      <GitBranch aria-hidden className="size-4 shrink-0 text-[var(--accent)]" />
                    )}
                    {group === "tool" && (
                      <IntegrationIcon id={row.key} className="size-5 rounded" />
                    )}
                    <span className="min-w-0">
                      <span className="block [overflow-wrap:anywhere]" title={tree ? row.key : label}>
                        {entry.label ?? label}
                      </span>
                      {showKey && !entry.label && (
                        <span className="block break-all text-xs font-normal text-[var(--text-secondary)]">
                          {row.key}
                        </span>
                      )}
                    </span>
                  </button>
                </th>
                <td data-label="Sessions">{formatInteger(row.session_count)}</td>
                <td data-label="Tokens">{formatInteger(row.total_tokens)}</td>
                <td data-label="API-equivalent value">
                  {formatApiValue(row.cost_nanodollars, row.unpriced_events, row.event_count)}
                </td>
                <td data-label={shareLabel} className="w-1/5">
                  {measure === "cost" && unpriced ? (
                    "—"
                  ) : (
                    <div className="flex items-center justify-end gap-3">
                      <div aria-hidden className="h-1.5 flex-1 bg-[var(--bg-elevated)]">
                        <div
                          className="h-full bg-[var(--accent)]"
                          style={{ width: row.share_bps / 100 + "%" }}
                        />
                      </div>
                      <span className="w-14">{formatPercentFromBps(row.share_bps)}</span>
                    </div>
                  )}
                </td>
              </tr>
              {expanded && (
                <tr>
                  <td id={id} colSpan={5} className="bg-[var(--bg-panel)] px-2 pb-2 text-left">
                    {scoped ? (
                      <Matches filters={scoped} measure={measure} />
                    ) : (
                      <p className="p-4">Day boundaries unavailable.</p>
                    )}
                  </td>
                </tr>
              )}
            </tbody>
          );
        })}
      </table>
    </div>
  );
}

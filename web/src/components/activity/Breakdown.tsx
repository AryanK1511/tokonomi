import { useId, useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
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

export function Breakdown({ group }: { group: AttributionGroupBy }) {
  const { filters } = useActivity();
  const query = useAttributionQuery(group, filters);
  const [open, setOpen] = useState<string>();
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
  const shareLabel = measure === "cost" ? "Value share" : "Token share";
  return (
    <div className="activity-table">
      {group === "day" && (
        <DayChart rows={query.data.rows} cost={measure === "cost"} open={open}
          select={(key) => setOpen(open === key ? undefined : key)} />
      )}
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
        {query.data.rows.map((row) => {
          const expanded = open === row.key;
          const label =
            group === "tool" ? catalog.meta(row.key).label : groupLabel(group, row.key, row.label);
          const showKey = (group === "project" || group === "machine") && row.key !== row.label;
          const scoped = withinGroup(group, row, filters);
          const Chevron = expanded ? ChevronDown : ChevronRight;
          const unpriced = row.unpriced_events > 0 && row.unpriced_events === row.event_count;
          return (
            <tbody id={group === "day" ? "day-" + row.key : undefined} key={row.key} className="border-y">
              <tr className="activity-summary font-mono tabular-nums [&>td]:px-3">
                <th scope="row" className="max-w-80 text-left font-medium">
                  <button
                    type="button"
                    onClick={() => setOpen(expanded ? undefined : row.key)}
                    aria-expanded={expanded}
                    aria-controls={expanded ? id : undefined}
                    className="flex min-h-12 w-full cursor-pointer items-center gap-2 px-3 py-2 text-left"
                  >
                    <Chevron aria-hidden className="size-4 shrink-0 text-[var(--text-secondary)]" />
                    {group === "tool" && (
                      <IntegrationIcon id={row.key} className="size-5 rounded" />
                    )}
                    <span className="min-w-0">
                      <span className="block [overflow-wrap:anywhere]" title={label}>
                        {label}
                      </span>
                      {showKey && (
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

function DayChart({ rows, cost, open, select }: {
  rows: AttributionRow[];
  cost: boolean;
  open?: string;
  select: (key: string) => void;
}) {
  const days = [...rows].sort((a, b) => a.key.localeCompare(b.key));
  const amount = (day: AttributionRow) => Number(cost ? day.cost_nanodollars : day.total_tokens);
  const peak = days.reduce((a, b) => amount(a) >= amount(b) ? a : b);
  const value = (day: AttributionRow) => cost
    ? formatApiValue(day.cost_nanodollars, day.unpriced_events, day.event_count)
    : formatInteger(day.total_tokens) + " tokens";
  const [hover, setHover] = useState<string>();
  const active = days.find((day) => day.key === (hover ?? open));
  const focus = active ?? peak;
  return (
    <section aria-label="Daily activity chart" className="mb-4 rounded-xl border p-4">
      <div className="flex flex-wrap items-baseline justify-between gap-2 text-sm">
        <h3>{cost ? "API-equivalent value" : "Tokens"} by active day</h3>
        <span className="font-mono text-xs">
          {!active && "Peak · "}{focus.key} · {value(focus)}
        </span>
      </div>
      <div className="mt-4 flex gap-1 overflow-x-auto pb-1">
        {days.map((day, i) => (
          <button key={day.key} type="button"
            aria-label={day.key + " · " + value(day)}
            aria-pressed={day.key === open}
            className="flex h-32 min-w-6 flex-1 cursor-pointer flex-col items-center justify-end gap-1 rounded focus-visible:outline-offset-[-2px]"
            onMouseEnter={() => setHover(day.key)} onMouseLeave={() => setHover(undefined)}
            onFocus={() => setHover(day.key)} onBlur={() => setHover(undefined)}
            onClick={() => {
              select(day.key);
              document.getElementById("day-" + day.key)?.scrollIntoView?.({ block: "nearest" });
            }}>
            <span className="flex h-24 w-full max-w-10 items-end">
              <span className="w-full rounded-t-sm bg-current"
                style={{
                  height: Math.max(2, 100 * amount(day) / Math.max(1, amount(peak))) + "%",
                  color: day === focus ? "#df805c" : "var(--text-secondary)",
                  opacity: day === focus ? 1 : 0.55,
                }} />
            </span>
            <span className="font-mono text-[10px] text-[var(--text-secondary)]">
              {i % 4 === 0 ? day.key.slice(5) : " "}
            </span>
          </button>
        ))}
      </div>
    </section>
  );
}

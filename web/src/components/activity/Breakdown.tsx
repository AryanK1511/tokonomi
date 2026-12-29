import { LoadingRows } from "@/components/ui/Loading";
import { Fragment, useId, useState } from "react";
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
import { ProjectSessions, ProjectSessionsLoading } from "./ProjectSessions";
import { projectRows, type Section, type ProjectView } from "./projectRows";
import { useOverviewQuery } from "@/api/hub/overview";
import { UsageChart, useChartZoom } from "./UsageChart";
import "./overview.css";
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

function Matches({ filters, measure, project }: {
  filters: ActivityFilters;
  measure: Measure;
  project?: { key: string; label: string };
}) {
  const query = useSessionsQuery({ ...filters, measure });
  if (query.isError)
    return (
      <p role="alert" className="p-4">
        Couldn’t load sessions. <Button onClick={() => query.refetch()}>Retry</Button>
      </p>
    );
  if (!query.data)
    return (
      project ? <ProjectSessionsLoading /> : <LoadingRows label="Loading sessions" kind="sessions" count={3} />
    );
  if (!query.data.sessions.length) return <p className="p-4">No matching sessions.</p>;
  if (project)
    return <ProjectSessions project={project.key} label={project.label} measure={measure} sessions={query.data.sessions} />;
  return <SessionRows sessions={query.data.sessions} measure={measure} showShares />;
}

export function Breakdown({ group, projects }: { group: AttributionGroupBy; projects?: ProjectView }) {
  const { filters, params } = useActivity();
  const { previous, zoom } = useChartZoom();
  const undo = group === "day" && previous && params.has("since_us") && (
    <Button size="sm" onClick={() => zoom()}>Undo zoom</Button>
  );
  const query = useAttributionQuery(group, filters);
  const [open, setOpen] = useState<string>();

  const id = useId();
  const catalog = useCatalog();

  if (query.isError)
    return (
      <p role="alert" className="activity-state">
        Couldn’t load {groupNames[group].toLowerCase()} activity for these filters. {undo} <Button onClick={() => query.refetch()}>Retry</Button>
      </p>
    );
  if (!query.data) return <LoadingRows label="Loading activity" />;
  if (!query.data.rows.length)
    return <p role="status" className="activity-state">No matching activity. Try another time range or clear a filter. {undo}</p>;

  const measure = query.data.total_cost_nanodollars > 0 ? "cost" : "tokens";
  const sections: Section[] = projects
    ? projectRows(query.data, projects)
    : [{
        key: group,
        entries: query.data.rows.map((row) => ({
          kind: "project", row, key: row.key, depth: 0,
          label: group === "tool" ? catalog.meta(row.key).label : groupLabel(group, row.key, row.label),
          context: (group === "project" || group === "machine") && row.key !== row.label ? row.key : undefined,
        })),
      }];
  if (!sections.some((s) => s.entries.length))
    return <p role="status" className="activity-state">No projects found. Try a shorter name or clear the search.</p>;

  const shareLabel = measure === "cost" ? "Value share" : "Token share";
  return (
    <div className="activity-table" data-projects={projects ? "" : undefined}>
      {undo}
      {group === "day" && (
        <DayChart zoom={zoom} rows={query.data.rows} measure={measure} open={open}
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
        {sections.map((section, index) => (
          <tbody key={section.key} aria-labelledby={section.label ? id + index : undefined}>
            {section.label && (
              <tr>
                <th id={id + index} scope="rowgroup" colSpan={5} className="project-section">
                  {section.label}
                  <span className="ml-2 font-normal text-[var(--text-muted)]">
                    {section.key === "git" ? "All checkouts" : section.key.startsWith("machine:") ? "Includes subfolders" : ""}
                  </span>
                </th>
              </tr>
            )}
            {section.entries.map((entry) => {
              const row = entry.row;
              const folder = entry.kind === "folder";
              const expanded = folder ? projects?.expanded.has(entry.key)
                : (projects ? projects.selected : open) === entry.key;
              const Chevron = expanded ? ChevronDown : ChevronRight;
              const Icon = expanded ? FolderOpen : Folder;
              const unpriced = row.unpriced_events > 0 && row.unpriced_events === row.event_count;
              const scoped = entry.kind === "project" ? withinGroup(group, entry.row, filters) : null;
              const name = entry.path
                ? [entry.label, section.label, entry.path === entry.label ? null : entry.path].filter(Boolean).join(" · ")
                : undefined;
              function activate() {
                if (folder) return projects?.toggle(entry.key);
                const select = projects?.select ?? setOpen;
                select(expanded ? undefined : entry.key);
              }
              return (
                <Fragment key={entry.kind + entry.key}>
                  <tr id={group === "day" ? "day-" + entry.key : undefined}
                    data-folder={folder || undefined} className="activity-summary border-y font-mono tabular-nums [&>td]:px-3">
                    <th scope="row" className="max-w-80 text-left font-medium"
                      style={entry.depth ? { paddingInlineStart: Math.min(entry.depth, 4) * 14 } : undefined}>
                      <button type="button" aria-label={name} aria-expanded={expanded}
                        aria-controls={expanded && !folder ? id : undefined}
                        onClick={activate}
                        className="flex min-h-12 w-full cursor-pointer items-center gap-2 px-3 py-2 text-left">
                        <Chevron aria-hidden className="size-4 shrink-0 text-[var(--text-secondary)]" />
                        {folder && <Icon aria-hidden className="size-4 shrink-0 text-[var(--accent)]" />}
                        {projects && !folder && !entry.key.startsWith("local:") && entry.key.includes("/") &&
                          <GitBranch aria-hidden className="size-4 shrink-0 text-[var(--text-secondary)]" />}
                        {group === "tool" && <IntegrationIcon id={entry.key} className="size-5 rounded" />}
                        <span className="min-w-0">
                          <span className="block [overflow-wrap:anywhere]" title={entry.path ?? entry.label}>
                            {entry.path ? entry.label.split(/([/\\])/).map((part, i) => (
                              <Fragment key={i}>{part}{i % 2 === 1 && <wbr />}</Fragment>
                            )) : entry.label}
                          </span>
                          {entry.context && (
                            <span className="block [overflow-wrap:anywhere] font-sans text-xs font-normal text-[var(--text-secondary)]">
                              {entry.context}
                            </span>
                          )}
                        </span>
                      </button>
                    </th>
                    <td data-label="Sessions">{entry.kind === "project" ? formatInteger(entry.row.session_count)
                      : <span aria-label="Distinct session count unavailable" title="Sessions can span multiple projects">—</span>}</td>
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
                  {expanded && !folder && (
                    <tr>
                      <td id={id} colSpan={5} className="bg-[var(--bg-panel)] px-2 pb-2 text-left">
                        {scoped ? (
                          <Matches filters={scoped} measure={measure}
                            project={projects ? { key: entry.key, label: entry.label === "This folder" ? entry.path ?? entry.label : entry.label } : undefined} />
                        ) : (
                          <p className="p-4">Day boundaries unavailable.</p>
                        )}
                      </td>
                    </tr>
                  )}
                </Fragment>
              );
            })}
          </tbody>
        ))}
      </table>
    </div>
  );
}

function DayChart({ rows, measure, open, select, zoom }: {
  zoom: ReturnType<typeof useChartZoom>["zoom"];
  rows: AttributionRow[];
  measure: Measure;
  open?: string;
  select: (key: string) => void;
}) {
  const { filters, zone } = useActivity();
  const { data } = useOverviewQuery({ ...filters, interval: "day" });
  if (!data?.burn_series.length) return null;

  const byStart = new Map(rows.map((row) => [row.start_us, row.key]));
  return (
    <section aria-label="Daily usage" className="mb-5">
      <UsageChart
        report={data}
        zone={zone}
        measure={measure}
        selected={data.burn_series.find((point) => open && byStart.get(point.start_us) === open)}
        onZoom={zoom}
        onSelect={(point) => {
          const key = byStart.get(point.start_us);
          if (!key) return;
          select(key);
          document.getElementById("day-" + key)?.scrollIntoView?.({ block: "nearest" });
        }}
      />
    </section>
  );
}

import { useEffect, useId, useRef, useState } from "react";
import { ChevronDown, ChevronRight, FileText, GitBranch } from "lucide-react";
import { Link, useLocation } from "react-router-dom";
import type { Measure } from "@/api/hub/types";
import type { SessionSummary } from "@/api/hub/sessions";
import { IntegrationIcon, useCatalog } from "@/components/integrations/Catalog";
import { Button } from "@/components/ui/primitives";
import { useActivity } from "@/lib/activity";
import {
  formatApiValue,
  formatInteger,
  formatPercentFromBps,
  formatTokens,
  shortProjectName,
} from "@/lib/format";
import { formatTimestamp } from "@/lib/time";
import { Highlight, roleLabel } from "./Highlight";
import { detailUrl, scopedUsage } from "./navigation";

const pageSize = 100;

type Props = {
  sessions: SessionSummary[];
  names?: Map<string, string>;
  measure?: Measure;
  showShares?: boolean;
  query?: string;
};

export function SessionRows({ sessions, names, measure, showShares = false, query = "" }: Props) {
  const [limit, setLimit] = useState(pageSize);
  const table = useRef<HTMLTableElement>(null);
  useEffect(() => {
    if (limit > pageSize) table.current?.tBodies[limit - pageSize]?.querySelector("a")?.focus();
  }, [limit]);
  const { params, zone } = useActivity();
  const { pathname, search } = useLocation();
  const { local } = useCatalog();
  const context = { params, zone, returnTo: { pathname, search }, showShares, query };
  return (
    <table
      ref={table}
      aria-label="Sessions"
      className="session-rows w-full table-fixed text-left text-[13px] max-sm:block"
    >
      <thead className="border-y bg-[var(--bg-elevated)] text-[var(--text-secondary)] max-sm:sr-only">
        <tr className="[&>th]:px-2 [&>th]:py-2.5 [&>th]:font-medium">
          <th className="pl-3!">Session</th>
          <th className="hidden w-[15%] lg:table-cell">Tool</th>
          <th className="hidden w-[19%] md:table-cell">Model / machine</th>
          <th className="hidden w-[21%] xl:table-cell">Last activity</th>
          <th className="w-[17%] text-right sm:w-[13%] lg:w-[10%]">Tokens</th>
          <th className="w-[18%] text-right lg:w-[13%]">API-equivalent value</th>
          {showShares && (
            <th className="w-[17%] text-right sm:w-[12%] lg:w-[9%]">
              <span className="sr-only">{measure === "cost" ? "Value" : "Token"} </span>Share
            </th>
          )}
        </tr>
      </thead>
      {sessions.slice(0, limit).map((session) => (
        <SessionGroup
          key={JSON.stringify([session.machine_id, session.tool, session.session_id, query])}
          name={session.machine_id === local ? names?.get(session.tool + "/" + session.session_id) : undefined}
          session={session}
          {...context}
        />
      ))}
      {sessions.length > limit && (
        <tfoot className="max-sm:block">
          <tr className="max-sm:block">
            <td colSpan={showShares ? 7 : 6} className="py-3 text-center max-sm:block">
              <Button onClick={() => setLimit(limit + pageSize)}>Show more sessions</Button>
              <span className="ml-3 text-xs text-[var(--text-secondary)]">
                {formatInteger(limit)} of {formatInteger(sessions.length)}
              </span>
            </td>
          </tr>
        </tfoot>
      )}
    </table>
  );
}

function SessionGroup({
  session: s,
  name,
  query,
  showShares,
  params,
  zone,
  returnTo,
}: {
  session: SessionSummary;
  name?: string;
  query: string;
  showShares: boolean;
  params: URLSearchParams;
  zone: string;
  returnTo: { pathname: string; search: string };
}) {
  const [expanded, setExpanded] = useState(false);
  const matchesId = useId();
  const tool = useCatalog().meta(s.tool, s.machine_id);
  const label = formatTimestamp(s.last_event_at, zone);
  const hits = s.matches.length;
  const children = s.contributions.some((entry) => entry.session_id !== s.session_id);
  const state = (id: string) => ({ returnTo, scope: scopedUsage(s, id) });
  const link = (id: string, turn?: number) => ({ to: detailUrl(params, s, id, turn), state: state(id) });
  const icon = <IntegrationIcon id={s.tool} machine={s.machine_id} className="size-5 rounded" />;
  const muted = "truncate text-xs text-[var(--text-secondary)]";
  return (
    <tbody className="border-b last:border-b-0 max-sm:block">
      <tr className="align-top transition-colors max-sm:grid max-sm:grid-cols-3 max-sm:py-3 max-sm:[&>td]:py-1 hover:bg-[var(--bg-elevated)] focus-within:bg-[var(--bg-elevated)] [&>td]:px-2 [&>td]:py-3">
        <td className="pl-3! max-sm:col-span-3">
          <div className="flex min-w-0 items-center gap-1.5">
            <span className="shrink-0 lg:hidden">{icon}</span>
            <Link
              className="truncate font-mono text-xs font-medium underline-offset-4 hover:underline"
              title={s.session_id}
              {...link(s.session_id)}
            >
              {name ?? s.session_id}
            </Link>
            {s.has_traces && (
              <FileText
                aria-label="Transcript available"
                className="size-3.5 shrink-0 text-[var(--text-secondary)]"
              />
            )}
          </div>
          <div className={muted + " max-lg:mt-1"} title={s.project ?? undefined}>
            <span className="lg:hidden">{tool.label} · </span>
            {s.project ? shortProjectName(s.project) : "Unattributed"}
          </div>
          <div className={`${muted} font-mono md:hidden`} title={s.model + " · " + s.machine_hostname}>
            {s.model} · {s.machine_hostname}
          </div>
          <time
            dateTime={s.last_event_at}
            className="mt-1 block font-mono text-[11px] text-[var(--text-secondary)] xl:hidden"
          >
            {label}
          </time>
          {query && !hits && (
            <div className="mt-1 text-xs text-[var(--text-secondary)]">
              Metadata match · 0 transcript matches
            </div>
          )}
          {(hits > 0 || children) && (
            <button
              type="button"
              aria-expanded={expanded}
              aria-controls={expanded ? matchesId : undefined}
              onClick={() => setExpanded(!expanded)}
              className="mt-1 flex min-h-6 cursor-pointer items-center gap-1 text-left text-xs font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
            >
              {expanded ? (
                <ChevronDown className="size-3.5 shrink-0" />
              ) : (
                <ChevronRight className="size-3.5 shrink-0" />
              )}
              <span>
                {hits > 0 && `${hits} ${hits === 1 ? "match" : "matches"}`}
                {hits > 0 && children && " · "}
                {children && `${s.subagent_count} ${s.subagent_count === 1 ? "subagent" : "subagents"}`}
              </span>
            </button>
          )}
        </td>
        <td className="hidden lg:table-cell">
          <div className="flex items-center gap-2">
            {icon}
            <span className="truncate" title={tool.label}>
              {tool.label}
            </span>
          </div>
        </td>
        <td className="hidden font-mono text-xs md:table-cell">
          <p className="truncate" title={s.model}>
            {s.model}
          </p>
          <p className={muted} title={s.machine_hostname}>
            {s.machine_hostname}
          </p>
        </td>
        <td className="hidden font-mono text-xs text-[var(--text-secondary)] xl:table-cell">
          <time dateTime={s.last_event_at}>{label}</time>
        </td>
        <td
          className="text-right font-mono text-xs tabular-nums max-sm:pl-3! max-sm:text-left"
          title={formatInteger(s.total_tokens)}
        >
          <span aria-hidden className="block font-sans text-[var(--text-secondary)] sm:hidden">
            Tokens
          </span>
          {formatTokens(s.total_tokens)}
        </td>
        <td
          className={`text-right font-mono text-xs tabular-nums [overflow-wrap:anywhere] ${showShares ? "" : "max-sm:col-span-2"}`}
        >
          <span aria-hidden className="block font-sans text-[var(--text-secondary)] sm:hidden">
            API-equivalent
          </span>
          {formatApiValue(s.cost_nanodollars, s.unpriced_events, s.event_count)}
        </td>
        {showShares && (
          <td className="text-right font-mono text-xs tabular-nums">
            <span aria-hidden className="block font-sans text-[var(--text-secondary)] sm:hidden">
              Share
            </span>
            {formatPercentFromBps(s.share_bps)}
          </td>
        )}
      </tr>
      {expanded && (
        <tr className="max-sm:block">
          <td
            id={matchesId}
            colSpan={showShares ? 7 : 6}
            className="bg-[var(--bg-subtle)] px-2 py-2 max-sm:block sm:px-6"
          >
            {s.matches.map((hit, i) => (
              <Link
                key={i}
                {...link(hit.session_id, hit.turn_index)}
                className="block space-y-1 rounded px-2 py-2 hover:bg-[var(--bg-elevated)] focus-visible:bg-[var(--bg-elevated)]"
              >
                <span className="block font-mono text-xs text-[var(--text-secondary)] [overflow-wrap:anywhere]">
                  {roleLabel(hit.role)} · {hit.session_id} · Turn {hit.turn_index + 1}
                </span>
                <span className="block max-w-[80ch] [overflow-wrap:anywhere]">
                  <Highlight text={hit.snippet} query={query} />
                </span>
              </Link>
            ))}
            {children && (
              <ul aria-label="Contributing sessions" className="divide-y">
                {s.contributions.map((item) => (
                  <li
                    key={item.session_id}
                    className="flex items-center gap-3 py-2 font-mono text-xs max-sm:flex-wrap"
                  >
                    <GitBranch className="size-3.5 shrink-0 text-[var(--text-secondary)]" />
                    {item.session_id === s.session_id ? (
                      <span>Parent only</span>
                    ) : (
                      <Link
                        className="truncate underline-offset-4 hover:underline max-sm:w-[85%]"
                        {...link(item.session_id)}
                      >
                        {item.session_id}
                      </Link>
                    )}
                    <span className="ml-auto whitespace-nowrap">
                      {formatInteger(item.total_tokens)} tokens
                    </span>
                    <span className="text-right">
                      {formatApiValue(item.cost_nanodollars, item.unpriced_events, item.event_count)}
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </td>
        </tr>
      )}
    </tbody>
  );
}

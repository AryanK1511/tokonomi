import { InlineLoading, LoadingRows } from "@/components/ui/Loading";
import { ArrowLeft } from "lucide-react";
import { Link, useLocation, useParams } from "react-router-dom";
import { useMachinesQuery } from "@/api/hub/machines";
import { HttpError } from "@/api/http";
import {
  useSessionDetailQuery,
  useSessionsQuery,
  type SessionDetailResponse,
  type SessionSummary,
} from "@/api/hub/sessions";
import { IntegrationIcon, useCatalog } from "@/components/integrations/Catalog";
import { ActivityTimeline, Subagents } from "@/components/sessions/ActivityTimeline";
import { Transcript } from "@/components/sessions/Transcript";
import {
  detailUrl,
  scopedUsage,
  sessionFilters,
  type ScopedUsage,
  type SessionLocation,
} from "@/components/sessions/navigation";
import { Button } from "@/components/ui/primitives";
import { useActivity } from "@/lib/activity";
import { formatApiValue, formatDuration, formatInteger, shortProjectName } from "@/lib/format";
import { formatBucket, formatTimestamp } from "@/lib/time";

const destinations: Record<string, string> = {
  "/": "Overview",
  "/analytics": "Analytics",
  "/projects": "Projects",
  "/sessions": "Sessions",
};

export function SessionDetailPage() {
  const { machineId = "", sessionId = "" } = useParams();
  const { params } = useActivity();
  const state = useLocation().state as SessionLocation | null;
  const search = new URLSearchParams(params);
  search.delete("turn");
  search.delete("session_tool");
  const returnTo =
    state?.returnTo && Object.hasOwn(destinations, state.returnTo.pathname)
      ? state.returnTo
      : { pathname: search.has("bucket_start_us") ? "/" : "/sessions", search: search.toString() };
  const tool = params.get("session_tool") || undefined;
  const { data, error, refetch } = useSessionDetailQuery(machineId, sessionId, tool);
  return (
    <div className="min-w-0 space-y-5">
      <Link
        to={returnTo}
        className="inline-flex items-center gap-1.5 text-[13px] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
      >
        <ArrowLeft className="size-4" /> Back to {destinations[returnTo.pathname]}
      </Link>
      {error ? (
        <div role="alert" className="flex items-center gap-4 border-y py-5 text-sm">
          {error instanceof HttpError && error.status === 404
            ? "This session is no longer available."
            : "Couldn’t load this session."}
          <Button onClick={() => void refetch()}>Retry</Button>
        </div>
      ) : !data ? (
        <LoadingRows label="Loading session" kind="transcript" count={3} />
      ) : (
        <SessionContent
          key={JSON.stringify([machineId, data.session.tool, sessionId])}
          detail={data}
          returnTo={returnTo}
          scope={state?.scope}
        />
      )}
    </div>
  );
}

function SessionContent({
  detail,
  returnTo,
  scope,
}: SessionLocation & { detail: SessionDetailResponse }) {
  const { params, zone, filters } = useActivity();
  const { session: s, tree, steps } = detail;
  const owners = new Map(steps.filter((step) => step.credited_machine_id).map((step) => [
    JSON.stringify([step.credited_machine_id, step.credited_session_id]), step,
  ]));
  const { data: machines } = useMachinesQuery({}, owners.size > 0);
  const tool = useCatalog().meta(s.tool, s.machine_id);
  const selection = sessionFilters(filters, params);
  const bucket = selection.bucket_start_us;
  const rehydrate = !!selection.q || bucket != null;
  const results = useSessionsQuery(selection, rehydrate);
  const current = rehydrate && !results.error ? results.data : undefined;
  const group = current?.sessions.find(
    (row) =>
      row.machine_id === s.machine_id &&
      row.tool === s.tool &&
      (row.session_id === s.session_id || row.contributions.some((c) => c.session_id === s.session_id)),
  );
  const contribution = rehydrate ? group && scopedUsage(group, s.session_id) : scope;
  const matches = group?.matches.filter((m) => m.session_id === s.session_id) ?? [];
  return (
    <>
      <header className="space-y-2 [overflow-wrap:anywhere]">
        <div className="flex flex-wrap items-center gap-2 text-[13px]">
          <IntegrationIcon id={s.tool} machine={s.machine_id} className="size-5 rounded" />
          {tool.label}
          <span className="font-mono text-xs text-[var(--text-secondary)]">{s.machine_hostname}</span>
        </div>
        <h1 className="text-2xl font-semibold" title={s.project ?? undefined}>
          {s.project ? shortProjectName(s.project) : "Unattributed"} ·{" "}
          {s.title ?? (s.parent_session_id ? "Subagent session" : "Session")}
        </h1>
        <p className="font-mono text-xs">
          {s.session_id} · {s.model}
        </p>
        <p className="font-mono text-xs text-[var(--text-secondary)]">
          <time dateTime={s.started_at}>{formatTimestamp(s.started_at, zone)}</time>
          {" · "}
          {formatDuration(s.duration_ms)} · {formatInteger(s.event_count)}{" "}
          {s.event_count === 1 ? "event" : "events"}
        </p>
        {Array.from(owners, ([key, step]) => (
          <p key={key} className="text-[13px] text-[var(--text-secondary)]">
            Copied usage credited to {machines?.find((m) => m.machine_id === step.credited_machine_id)?.hostname ?? step.credited_machine_id}
            {step.credited_session_id && <> · <Link className="underline underline-offset-4"
              to={detailUrl(params, { ...s, machine_id: step.credited_machine_id! }, step.credited_session_id)}
              state={{ returnTo }}>View original session</Link></>}
          </p>
        ))}
        {s.parent_session_id && (
          <Link
            to={detailUrl(params, s, s.parent_session_id)}
            state={{ returnTo }}
            className="inline-block text-[13px] underline underline-offset-4"
          >
            View parent session
          </Link>
        )}
      </header>
      <table
        className="w-full table-fixed text-right text-[13px] [overflow-wrap:anywhere] max-sm:text-xs max-sm:[&_:is(th,td)]:px-1"
        aria-label="Usage comparison"
      >
        <thead className="border-y bg-[var(--bg-elevated)] text-[var(--text-secondary)]">
          <tr className="[&>th]:px-2 [&>th]:py-2 [&>th]:font-medium">
            <th className="w-[42%] text-left max-sm:w-[34%]">Scope</th>
            <th>Tokens</th>
            <th className="max-sm:w-[37%]">API-equivalent value</th>
          </tr>
        </thead>
        <tbody>
          {contribution && (
            <UsageRow
              row={contribution}
              label={bucket == null ? "Selected range" : "Selected interval"}
              context={[
                bucket != null && formatBucket(bucket, filters.interval ?? "day", zone),
                contribution.includesChildren && "Includes subagents",
              ]
                .filter(Boolean)
                .join(" · ")}
            />
          )}
          <UsageRow
            row={s}
            label="Session lifetime"
            context={s.subagent_count ? "Excludes subagents" : ""}
          />
        </tbody>
      </table>
      {rehydrate && results.error && (
        <p role="alert" className="text-sm">
          Couldn’t restore the selection. <Button onClick={() => void results.refetch()}>Retry</Button>
        </p>
      )}
      {bucket != null && !results.error && !contribution && (
        results.data ? (
          <p role="status" className="text-sm">No usage in this interval.</p>
        ) : (
          <InlineLoading label="Loading interval" />
        )
      )}
      <div className="grid min-w-0 gap-7 lg:grid-cols-[minmax(0,2fr)_minmax(0,3fr)]">
        <div className="min-w-0 space-y-4">
          {tree.children.length > 0 && <Subagents session={s} tree={tree} returnTo={returnTo} />}
          <ActivityTimeline steps={steps} zone={zone} />
        </div>
        <Transcript session={s} matches={matches} truncated={!!current?.matches_truncated} />
      </div>
    </>
  );
}

function UsageRow({
  row,
  label,
  context,
}: {
  row: SessionSummary | ScopedUsage;
  label: string;
  context: string;
}) {
  return (
    <tr className="border-b [&>*]:px-2 [&>*]:py-3">
      <th scope="row" className="text-left font-medium">
        <span>{label}</span>
        {context && (
          <span className="block text-xs font-normal text-[var(--text-secondary)]">{context}</span>
        )}
      </th>
      <td className="font-mono tabular-nums">{formatInteger(row.total_tokens)}</td>
      <td className="font-mono tabular-nums">
        {formatApiValue(row.cost_nanodollars, row.unpriced_events, row.event_count)}
        {row.unpriced_events > 0 && (
          <span className="block font-sans text-xs text-[var(--text-secondary)]">
            Missing rates for {row.unpriced_events} {row.unpriced_events === 1 ? "event" : "events"}
          </span>
        )}
      </td>
    </tr>
  );
}

import { Line, Skeleton } from "@/components/ui/Loading";
import { Link, useLocation } from "react-router-dom";
import type { SessionSummary } from "@/api/hub/sessions";
import type { Measure } from "@/api/hub/types";
import { IntegrationIcon } from "@/components/integrations/Catalog";
import { detailUrl, scopedUsage } from "@/components/sessions/navigation";
import { useActivity } from "@/lib/activity";
import { formatApiValue, formatPercentFromBps, formatTokens } from "@/lib/format";

type Props = {
  project: string;
  label: string;
  sessions: SessionSummary[];
  measure: Measure;
};

export function ProjectSessions({ project, label, sessions, measure }: Props) {
  const { params } = useActivity();
  const { pathname, search } = useLocation();
  const query = new URLSearchParams(params);
  query.delete("view");
  query.delete("q");
  query.set("project", project);
  query.set("measure", measure);

  return (
    <div className="project-sessions">
      <div className="flex flex-wrap items-center justify-between gap-x-4 text-xs text-[var(--text-secondary)]">
        <span>{measure === "cost" ? "Value" : "Token"} share of {label}</span>
        <Link className="inline-flex min-h-11 items-center text-[var(--text-primary)] underline underline-offset-4"
          to={{ pathname: "/sessions", search: query.toString() }}>
          View all sessions
        </Link>
      </div>
      {sessions.slice(0, 3).map((s) => (
        <Link key={JSON.stringify([s.machine_id, s.tool, s.session_id])}
          className="project-session"
          to={detailUrl(query, s, s.session_id)}
          state={{ returnTo: { pathname, search }, scope: scopedUsage(s, s.session_id) }}>
          <IntegrationIcon id={s.tool} machine={s.machine_id} className="size-5 rounded" />
          <span className="min-w-0">
            <span className="block truncate" title={s.session_id}>{s.title ?? s.session_id}</span>
            <span className="block truncate text-xs text-[var(--text-secondary)]">
              {s.model} · {s.machine_hostname}
            </span>
          </span>
          <span className="text-right font-mono text-xs tabular-nums">
            {measure === "cost" ? formatApiValue(s.cost_nanodollars, s.unpriced_events, s.event_count)
              : formatTokens(s.total_tokens) + " tokens"}
          </span>
          <span className="text-right font-mono text-xs tabular-nums text-[var(--text-secondary)]">
            {formatPercentFromBps(s.share_bps)}
          </span>
        </Link>
      ))}
    </div>
  );
}

export function ProjectSessionsLoading() {
  return (
    <Skeleton label="Loading sessions">
      <div className="project-sessions">
        <div className="flex h-11 items-center justify-between">
          <Line className="h-2 w-2/5 max-w-48" />
          <Line className="h-2 w-24" />
        </div>
        {["w-52", "w-36", "w-44"].map((width) => (
          <div key={width} className="project-session">
            <Line className="size-5" />
            <div className="min-w-0 space-y-2">
              <Line className={width + " h-2.5 max-w-[95%]"} />
              <Line className="h-2 w-32 max-w-[65%] opacity-60" />
            </div>
            <Line className="h-2 w-12" />
            <Line className="h-2 w-8 justify-self-end opacity-70" />
          </div>
        ))}
      </div>
    </Skeleton>
  );
}

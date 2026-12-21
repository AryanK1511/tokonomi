import { useContext, useState } from "react";
import { RefreshCw } from "lucide-react";
import { Link } from "react-router-dom";
import { type PlanCycle, usePlanUsageQuery, useRefreshClaudeMutation } from "@/api/hub/plan-usage";
import { IntegrationIcon, useCatalog } from "@/components/integrations/Catalog";
import { ActivityClock, useActivity } from "@/lib/activity";
import "@/components/activity/plan-usage.css";

const plans = [
  ["codex", "ChatGPT · Codex"],
  ["claude_code", "Claude Code"],
] as const;
const windows = [[300, "5 hours"], [10080, "7 days"]] as const;

function percent(value: number) {
  return value / 100 + "%";
}

function RefreshClaude() {
  const refresh = useRefreshClaudeMutation();
  return (
    <div className="plan-refresh caption">
      <button className="refresh-button" type="button" disabled={refresh.isPending}
        onClick={() => refresh.mutate()}>
        <RefreshCw size={15} aria-hidden />
        {refresh.isPending ? "Refreshing Claude..." : "Refresh Claude"}
      </button>
      <p>Sends a short Haiku request using your plan.</p>
      {refresh.isError || refresh.data ? (
        <p role="alert">{refresh.data || "Could not confirm the refresh. Check your connection and latest reading."}</p>
      ) : refresh.isSuccess && <p role="status">Claude usage refreshed.</p>}
    </div>
  );
}

export function SubscriptionsPage() {
  const { data: report, error, refetch } = usePlanUsageQuery();
  const { zone } = useActivity();
  const now = useContext(ActivityClock);
  const catalog = useCatalog();
  const [selected, setSelected] = useState<Record<string, number>>({});
  const [duration, setDuration] = useState(300);
  const date = new Intl.DateTimeFormat("en-US", {
    timeZone: zone, month: "short", day: "numeric", hour: "numeric", minute: "2-digit",
  });
  const stamp = (seconds: number) => date.format(seconds * 1000);
  const plansForDisplay = plans.map(([tool, label]) => {
    const all = report?.cycles.filter(r => r.tool === tool) ?? [];
    const profiles = [...new Set(all.map(r => r.profile))];
    const profile = profiles.includes(selected[tool]) ? selected[tool] : profiles[0];
    return { tool, label, profiles, profile, rows: all.filter(r => r.profile === profile),
      color: catalog.meta(tool).color };
  });
  return (
    <section className="subscriptions" aria-labelledby="plans">
      <header className="page-line">
        <div>
          <h1 id="plans">Subscriptions</h1>
          <p className="caption">{zone}</p>
        </div>
        {report?.claude_refresh && <RefreshClaude />}
      </header>
      {error && <p role="alert">Could not load the latest readings.{" "}
        <button className="underline" onClick={() => void refetch()}>Retry</button></p>}
      {!report && !error && <p role="status">Loading subscriptions...</p>}
      {report && <>
        <div className="plan-grid">
          {plansForDisplay.map(({ tool, label, profiles, profile, rows, color }) => (
            <article className="plan-card" key={tool}>
              <div className="page-line">
                <h2><IntegrationIcon id={tool} />{label}</h2>
                {profiles.length > 1 ? (
                  <select aria-label={label + " profile"} value={profile}
                    onChange={e => setSelected({ ...selected, [tool]: Number(e.target.value) })}>
                    {profiles.map(n => <option key={n} value={n}>{n ? "Profile " + n : "Local"}</option>)}
                  </select>
                ) : !!profile && <span className="caption">Profile {profile}</span>}
              </div>
              <div className="plan-meters">
                {windows.map(([minutes, name]) => {
                  const row = rows.find(r => r.minutes === minutes);
                  const active = row && row.resets * 1000 > now;
                  return (
                    <div key={minutes}>
                      <h3>{name}</h3>
                      <div className="plan-ring">
                        <svg aria-hidden="true" viewBox="0 0 120 120" fill="none" strokeWidth="9">
                          <circle cx="60" cy="60" r="54" stroke="var(--border-hairline)" />
                          {active && <circle cx="60" cy="60" r="54" pathLength="10000"
                            stroke={color} strokeDasharray={row.used_bps + " 10000"} />}
                        </svg>
                        {active ? <strong><span className="sr-only">{percent(row.used_bps)} used</span><span aria-hidden="true">{percent(row.used_bps)}<small>used</small></span></strong>
                          : <span className="caption">{row ? "Awaiting update" : "No reading"}</span>}
                      </div>
                      {row && <div className="caption">{active ? "Resets " : "Reset "}{stamp(row.resets)}</div>}
                    </div>
                  );
                })}
              </div>
              <footer className="caption">
                {rows.length ? "Last read " + stamp(rows[0].observed)
                  : tool === "codex" ? "Waiting for Codex activity"
                  : report.claude_seen && !report.claude_supplied ? "No limits reported by Claude Code"
                  : report.claude_refresh ? "Refresh Claude to get a reading" : "Waiting for Claude Code activity"}
                {tool === "claude_code" && <Link to="/settings?section=integrations">Manage tracking</Link>}
              </footer>
            </article>
          ))}
        </div>
        <div className="page-line history-header">
          <h2>Peak usage by reset</h2>
          <div className="measure" role="group" aria-label="History window">
            {windows.map(([minutes, label]) => (
              <button key={minutes} aria-pressed={duration === minutes}
                onClick={() => setDuration(minutes)}>{label}</button>
            ))}
          </div>
        </div>
        <div className="plan-grid">
          {plansForDisplay.map(({ tool, label, profile, rows, color }) => (
            <History key={[tool, profile, duration].join("-")} label={label} color={color}
              rows={rows.filter(r => r.minutes === duration).reverse()} now={now} stamp={stamp} />
          ))}
        </div>
      </>}
    </section>
  );
}

function History({ label, color, rows, now, stamp }: {
  label: string;
  color: string;
  rows: PlanCycle[];
  now: number;
  stamp: (seconds: number) => string;
}) {
  const [reset, setReset] = useState<number>();
  const active = rows.find(r => r.resets === reset) ?? rows.at(-1);
  const describe = (r: PlanCycle) =>
    (r.resets * 1000 > now ? "Open \u00b7 " : "") + stamp(r.resets);
  return (
    <section className="plan-history" aria-label={label + " history"}>
      <div className="page-line">
        <h3>{label}</h3>
        {active && <span className="caption">{describe(active)} <strong>{percent(active.peak_bps)}</strong></span>}
      </div>
      {!active ? <p className="caption">No readings</p> : <>
        <div className="plan-chart" onMouseLeave={() => setReset(undefined)}>
          <div className="plan-scale caption" aria-hidden="true">
            <span>100%</span><span>50%</span><span>0%</span>
          </div>
          {rows.map(row => (
            <button type="button" key={row.resets}
              aria-label={describe(row) + ", " + percent(row.peak_bps) + " peak"}
              aria-pressed={active.resets === row.resets}
              onMouseEnter={() => setReset(row.resets)} onFocus={() => setReset(row.resets)}
              onClick={() => setReset(row.resets)}>
              <span style={{ height: percent(row.peak_bps), background: color }} />
            </button>
          ))}
        </div>
        <div className="plan-axis caption">
          {rows.length > 1 && <span>{stamp(rows[0].resets)}</span>}
          <span>{stamp(rows[rows.length - 1].resets)}</span>
        </div>
      </>}
    </section>
  );
}

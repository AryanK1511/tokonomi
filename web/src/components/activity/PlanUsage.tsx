import { useEffect, useState } from "react";
import { type PlanCycle, usePlanUsageQuery } from "@/api/hub/plan-usage";
import { useCatalog } from "@/components/integrations/Catalog";
import { useActivity } from "@/lib/activity";
import "./plan-usage.css";

const plans = [
  ["codex", "ChatGPT · Codex"],
  ["claude_code", "Claude Code"],
] as const;
const windows = [[300, "5 hours"], [10080, "7 days"]] as const;

function percent(value: number) {
  return value / 100 + "%";
}

function Setup() {
  return (
    <details className="caption plan-setup">
      <summary>How to collect plan usage</summary>
      <p>Codex readings come from local session logs when they include rate limits.
        They cover the Codex allowance on your ChatGPT plan.</p>
      <p>For Claude Code, set the status line command to <code>tokonomi claude-statusline</code> on
        the Hub machine. If you already use a status line, pass a copy of its JSON input to this
        command. History starts when Claude reports limits.</p>
      <p>Readings assume one account per tool. They stay on this Hub and ignore activity filters.</p>
    </details>
  );
}

export function PlanUsage() {
  const { data, error } = usePlanUsageQuery();
  const { zone } = useActivity();
  const catalog = useCatalog();
  const [history, setHistory] = useState(false);
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 15_000);
    return () => window.clearInterval(timer);
  }, []);
  if (error) return <p className="caption">Plan readings unavailable.</p>;
  if (!data) return null;
  if (!data.length) return <Setup />;

  const date = new Intl.DateTimeFormat("en-US", {
    timeZone: zone, month: "short", day: "numeric", hour: "numeric", minute: "2-digit",
  });
  const stamp = (seconds: number) => date.format(seconds * 1000);
  return (
    <section className="overview-group" aria-labelledby="plans">
      <div className="page-line">
        <h2 id="plans">Plan usage</h2>
        <button className="breakdown-toggle" aria-expanded={history}
          onClick={() => setHistory(!history)}>
          {history ? "Hide history" : "View history"}
        </button>
      </div>
      <p className="caption">Latest account readings on this Hub · All activity · {zone}</p>
      <div className="plan-grid">
        {plans.map(([tool, label]) => {
          const { color, icon } = catalog.meta(tool);
          return (
            <div key={tool}>
              <h3>{icon && <img src={icon} alt="" width="18" height="18" />}{label}</h3>
              {windows.map(([minutes, name]) => {
                const row = data.find(r => r.tool === tool && r.minutes === minutes);
                const active = row && row.resets * 1000 > now;
                return (
                  <div className="plan-window" key={minutes}>
                    <div className="plan-line">
                      <span>{name}</span>
                      {active ? <>
                        <span className="plan-track"><span style={{ width: percent(row.used_bps), background: color }} /></span>
                        <strong>{percent(row.used_bps)} used</strong>
                      </> : <span className="caption">{row ? "Awaiting update" : "No reading"}</span>}
                    </div>
                    {row && <p className="caption">
                      {active ? "Resets " : "Reset "}{stamp(row.resets)} · Read {stamp(row.observed)}
                    </p>}
                  </div>
                );
              })}
            </div>
          );
        })}
      </div>
      {history && <History data={data} stamp={stamp} now={now} />}
      <Setup />
    </section>
  );
}

function History({ data, stamp, now }: {
  data: PlanCycle[];
  stamp: (seconds: number) => string;
  now: number;
}) {
  const [duration, setDuration] = useState(300);
  return (
    <div className="plan-history">
      <div className="page-line">
        <h3>Peak usage by reset</h3>
        <div className="measure" role="group" aria-label="History window">
          {windows.map(([minutes, label]) => (
            <button key={minutes} aria-pressed={duration === minutes}
              onClick={() => setDuration(minutes)}>{label}</button>
          ))}
        </div>
      </div>
      <p className="caption">Highest reading in each of the last 30 observed windows per tool.
        Activity between readings may be missing.</p>
      <div className="plan-grid">
        {plans.map(([tool, label]) => {
          const rows = data.filter(r => r.tool === tool && r.minutes === duration);
          return <div key={tool}>
            <h3>{label}</h3>
            {!rows.length && <p className="caption">No readings</p>}
            {rows.map(row => (
              <div className="plan-line" key={row.resets}>
                <span>{stamp(row.resets)}{row.resets * 1000 > now && " · Open"}</span>
                <strong>{percent(row.peak_bps)}</strong>
              </div>
            ))}
          </div>;
        })}
      </div>
    </div>
  );
}

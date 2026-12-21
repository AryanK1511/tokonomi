import { useEffect, useState } from "react";
import { type PlanCycle, useEnableClaudeMutation, usePlanUsageQuery, useRefreshClaudeMutation } from "@/api/hub/plan-usage";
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

function RefreshClaude() {
  const refresh = useRefreshClaudeMutation();
  return (
    <div className="plan-refresh caption">
      <button className="breakdown-toggle" type="button" disabled={refresh.isPending}
        onClick={() => refresh.mutate()}>
        {refresh.isPending ? "Refreshing Claude\u2026" : "Refresh Claude"}
      </button>
      <p>Uses a small amount of your plan. Sends "Reply OK" through Claude Code on this computer.</p>
      {refresh.isError || refresh.data ? (
        <p role="alert">{refresh.data || "Could not confirm the refresh. Check your connection and latest reading."}</p>
      ) : refresh.isSuccess && <p role="status">Claude usage refreshed.</p>}
    </div>
  );
}

export function ClaudeSetup() {
  const { data } = usePlanUsageQuery();
  const enable = useEnableClaudeMutation();
  const [message, setMessage] = useState("");
  const command = "tokonomi integrations claude enable-usage";
  return (
    <details className="caption plan-setup">
      <summary>Set up Claude Code plan tracking</summary>
      <p>For a one-time reading, run <code>tokonomi integrations claude refresh</code>.
        Use the same Claude subscription in the CLI and Desktop. Each refresh sends a short
        Haiku request and uses a small amount of your plan. Passive tracking is optional.</p>
      <h4 className="mt-3">Passive tracking</h4>
      {data?.claude_setup === "available" && (
        <div className="my-2">
          <p>Add the Tokonomi status line to this Hub user's Claude Code settings.
            This requires tokonomi on your PATH.</p>
          <button type="button" className="underline" disabled={enable.isPending}
            onClick={() => enable.mutate()}>Enable on this Hub</button>
          {enable.isError && <p role="alert">Could not enable tracking. Check local settings.</p>}
        </div>
      )}
      {data?.claude_setup === "configured" && <p>Configured on this Hub. Readings update after eligible responses.</p>}
      {data?.claude_setup === "existing" && <p>Existing status line detected. It will be left untouched.</p>}
      {data?.claude_setup === "disabled" && <p>Local collection or Claude hooks are disabled.</p>}
      {data?.claude_setup === "unavailable" && <p>Check your Claude settings file before enabling tracking.</p>}
      <p>For terminal setup, run this on the computer where you use Claude Code in a terminal.
        This command keeps existing status lines in place.</p>
      <p><code>{command}</code>{" "}
        <button type="button" className="underline" onClick={async () => {
          try {
            await navigator.clipboard.writeText(command);
            setMessage("Copied");
          } catch {
            setMessage("Select and copy the command above.");
          }
        }}>Copy command</button>{" "}<span role="status">{message}</span>
      </p>
      <p>Already have a status line? Keep it and pass a copy of its JSON input to
        <code> tokonomi claude-statusline</code>. See <code>tokonomi integrations claude --help</code> for options.</p>
      <p>After an eligible response, check this page for a reading. Desktop Chat and Cowork do not run this command.
        To remove it, run <code>tokonomi integrations claude disable-usage</code>.</p>
    </details>
  );
}

function Setup() {
  return <>
    <ClaudeSetup />
    <details className="caption plan-setup">
      <summary>About Codex and account profiles</summary>
      <p>Codex reports its allowance on a ChatGPT plan in local session logs. These account readings
        ignore activity filters. Each meter shows the latest sample until the window resets.</p>
      <p>Profile 0 stays local. Before changing accounts, select a different number with
        <code> tokonomi integrations profile codex 1</code> or <code>tokonomi integrations profile claude_code 1</code>.
        To share new readings from an enrolled Agent, add <code>--sync</code>.
        Use the same number only for machines sharing the same account.</p>
    </details>
  </>;
}

export function PlanUsage() {
  const { data: report, error } = usePlanUsageQuery();
  const { zone } = useActivity();
  const catalog = useCatalog();
  const [selected, setSelected] = useState<Record<string, number>>({});
  const [history, setHistory] = useState(false);
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 15_000);
    return () => window.clearInterval(timer);
  }, []);
  if (error) return <p className="caption">Plan readings unavailable.</p>;
  if (!report) return null;
  const profiles = (tool: string) =>
    [...new Set(report.cycles.filter(row => row.tool === tool).map(row => row.profile))];
  const activeProfile = (tool: string) => {
    const options = profiles(tool);
    return options.includes(selected[tool]) ? selected[tool] : options[0];
  };
  const data = report.cycles.filter(row => row.profile === activeProfile(row.tool));
  if (!data.length && !report.claude_seen && !report.claude_refresh) return <Setup />;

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
          const choices = profiles(tool);
          const latest = data.find(r => r.tool === tool);
          const live = data.some(r => r.tool === tool && r.resets * 1000 > now);
          const status = latest
            ? !live ? "Waiting for a new window"
              : now - latest.observed * 1000 > 3600000 ? "Last reading over an hour ago" : "Reading received"
            : tool === "codex" ? "Waiting for a Codex limit record"
              : report.claude_refresh ? "Refresh to get a reading"
              : report.claude_setup === "configured" && !report.claude_seen ? "Waiting for a CLI response"
              : !report.claude_seen ? "Check setup or start a CLI session"
                : "Status line detected. Waiting for limits";
          return (
            <div key={tool}>
              <h3>{icon && <img src={icon} alt="" width="18" height="18" />}{label}</h3>
              <div className="plan-line caption">
                <span>{status}</span>
                {choices.length > 1 ? (
                  <select aria-label={label + " profile"} value={activeProfile(tool)}
                    onChange={e => setSelected({ ...selected, [tool]: Number(e.target.value) })}>
                    {choices.map(n => <option key={n} value={n}>{n ? "Profile " + n : "Local"}</option>)}
                  </select>
                ) : !!choices[0] && <span>Profile {choices[0]}</span>}
              </div>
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
              {tool === "claude_code" && report.claude_refresh && <RefreshClaude />}
            </div>
          );
        })}
      </div>
      {report.claude_seen && !report.claude_supplied && (
        <p className="caption">The local Claude status line supplied no limits at {stamp(report.claude_seen)}.
          Check again after an eligible response.</p>
      )}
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

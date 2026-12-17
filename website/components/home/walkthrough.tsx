import { useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { MousePointer2 } from "lucide-react";
import { clamp, ramp } from "./motion";
import { date, dollars, millions, series, shares, sum, tokens } from "./usage";
import { ToolMark } from "./tool-mark";

const all = tokens.map((total, i) => shares[i].map((share) => share * total));
const laptop = all.map(([claude, codex], i) => [
  claude * (0.53 + 0.23 * Math.cos(i * 1.9)),
  codex,
  0,
]);
const studio = all.map(([claude, , gravity], i) => [claude - laptop[i][0], 0, gravity]);
const machines = [
  { name: "All machines", days: all, bills: [584, 316, 186], sessions: 149 },
  { name: "MacBook Pro", days: laptop, bills: [351, 316, 0], sessions: 83 },
  { name: "Mac Studio", days: studio, bills: [233, 0, 186], sessions: 66 },
];

function Terminal({ time, remote = false }: { time: number; remote?: boolean }) {
  const [start, end, done] = remote ? [0.215, 0.267, 0.274] : [0.09, 0.146, 0.152];
  const command = remote ? "tokonomi agent run" : "tokonomi hub serve";
  const typed = command.slice(
    0,
    Math.floor(command.length * clamp((time - start) / (end - start))),
  );
  return (
    <div className={remote ? "ssh-term" : "local-term"}>
      <div className="shell">
        <div className="tty-row">
          <span className="prompt">
            aryan@{remote ? "mac-studio" : "macbook-pro"} <b>~</b>
          </span>
          <span aria-label={command} className={time < done ? "typing" : undefined}>
            <span>{typed.slice(0, 8)}</span>
            {typed.slice(8)}
          </span>
        </div>
        <div className={remote ? "sync-log" : "hub-log"} style={{ opacity: time >= done ? 1 : 0 }}>
          {remote ? (
            <>
              Connected to Hub
              <br />
              <b style={{ opacity: time >= 0.292 ? 1 : 0 }}>66 sessions synced</b>
            </>
          ) : (
            <>
              <b>Hub running</b> at 127.0.0.1:7742
            </>
          )}
        </div>
      </div>
    </div>
  );
}

export function Walkthrough({ time, stacked }: { time: number; stacked: boolean }) {
  const [manual, setManual] = useState<number | null>(null);
  const pointer = useRef<HTMLDivElement>(null);
  const target = useRef<HTMLButtonElement>(null);
  const auto = manual === null;
  const selected = manual ?? (time < 0.406 ? 1 : 0);
  const machine = machines[selected];
  const reveal = ramp(time, 0.328, 0.348);
  const cursor = auto && time >= 0.365 && time < 0.437;
  useLayoutEffect(() => {
    if (time < 0.31 || time >= 0.6) setManual(null);
    if (!cursor) return;
    const el = pointer.current!;
    const box = el.parentElement!.getBoundingClientRect();
    const tab = target.current!.getBoundingClientRect();
    const t = ramp(time, 0.365, 0.405);
    const x = box.width * 0.69 * (1 - t) + (tab.left - box.left + tab.width * 0.6) * t;
    const y =
      box.height * 0.67 * (1 - t) +
      (tab.top - box.top + tab.height * 0.6) * t -
      22 * Math.sin(t * Math.PI);
    el.style.transform = `translate(${x}px,${y}px)`;
  }, [cursor, time]);
  return (
    <section className="tour" aria-label="Tokonomi usage walkthrough">
      <div className="desk">
        <div
          className="terminal-stack"
          aria-hidden={!stacked && time >= 0.335}
          style={
            {
              "--remote": ramp(time, 0.18, 0.215) + "fr",
              opacity: stacked ? 1 : 1 - ramp(time, 0.313, 0.335),
            } as CSSProperties
          }
        >
          <Terminal time={time} />
          <Terminal time={time} remote />
        </div>
        <div
          className="browser-win"
          inert={reveal < 0.86}
          style={{ opacity: reveal, transform: `scale(${0.96 + 0.04 * ramp(time, 0.313, 0.348)})` }}
        >
          <div className="app-bar">
            <b>Tokonomi</b>
            <span>Overview</span>
            <small>Dec 2 – 15</small>
          </div>
          <div className="app-content">
            <div className="machine-tabs" role="group" aria-label="Filter example usage by machine">
              {machines.map(({ name }, i) => (
                <button
                  key={name}
                  ref={i === 0 ? target : null}
                  aria-pressed={i === selected}
                  onClick={() => setManual(i)}
                >
                  {name}
                </button>
              ))}
            </div>
            <div className="summary-totals" aria-live={auto ? "off" : "polite"}>
              <div>
                Reported charges<strong>{dollars(sum(machine.bills) / 100)}</strong>
              </div>
              <div>
                Tokens<strong>{millions(sum(machine.days.map(sum)))}</strong>
              </div>
              <div>
                Sessions<strong>{machine.sessions}</strong>
              </div>
            </div>
            <div className="daily-head">
              Daily tokens<span>20M</span>
            </div>
            <div
              className="usage-bars"
              role="img"
              aria-label={
                machine.name +
                " daily tokens. " +
                machine.days
                  .map(
                    (values, i) =>
                      date(i) +
                      " " +
                      values.map((n, j) => series[j].name + " " + millions(n)).join(", "),
                  )
                  .join("; ")
              }
            >
              {machine.days.map((values, i) => {
                const growth = auto ? ramp(time, 0.336 + i * 0.0014, 0.357 + i * 0.0014) : 1;
                const merge = ramp(time, 0.406 + i * 0.0008, 0.433 + i * 0.0008);
                return (
                  <i key={i}>
                    {values.map((value, j) => {
                      const count = auto ? laptop[i][j] + studio[i][j] * merge : value;
                      return <span key={j} style={{ height: count * 5 * growth + "%" }} />;
                    })}
                  </i>
                );
              })}
            </div>
            <div className="usage-period">
              {[0, 3, 6, 9, 13].map((i) => (
                <span key={i}>{date(i)}</span>
              ))}
            </div>
            <div className="spend-by-tool">
              {series.map((tool, i) => (
                <div
                  key={tool.id}
                  className={machine.bills[i] ? "" : "unused"}
                  title={millions(sum(machine.days.map((values) => values[i]))) + " tokens"}
                >
                  <ToolMark tool={tool} decorative />
                  {tool.name}
                  <b>{machine.bills[i] ? dollars(machine.bills[i] / 100) : "—"}</b>
                </div>
              ))}
            </div>
          </div>
        </div>
        <div
          className="screen-mouse"
          ref={pointer}
          hidden={!cursor}
          style={{ opacity: ramp(time, 0.365, 0.372) * (1 - ramp(time, 0.421, 0.437)) }}
          aria-hidden
        >
          <MousePointer2 fill="#08090a" color="white" />
        </div>
      </div>
    </section>
  );
}

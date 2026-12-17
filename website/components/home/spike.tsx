import Link from "next/link";
import { memo, useEffect, useRef, useState } from "react";
import { trackDemoSession } from "@/lib/analytics";
import { examples } from "./samples";
import { breakdown, date, millions, series, shares, tokens } from "./usage";
import { DayButtons, type DaySelection } from "./day-buttons";
import { ToolMark } from "./tool-mark";

function Tower({ i }: { i: number }) {
  const heights = shares[i].map((part) => part * tokens[i] * 9.15);
  let y = 209;
  return (
    <>
      <svg viewBox="0 0 48 234" preserveAspectRatio="none" aria-hidden>
        <path d="M0 212l24 -12 24 12 -24 12Z" fill="none" stroke="#ffffff49" />
        <g className="column">
          {heights.map((height, j) => {
            const base = y;
            y -= height + 2.5;
            return (
              <g key={j} className={"tier segment" + j} transform={`translate(0 ${base})`}>
                <path className="block-left" d={`M5 0l19 9.5v-${height}l-19 -9.5Z`} />
                <path className="block-right" d={`M24 9.5l19 -9.5v-${height}l-19 9.5Z`} />
                <path
                  className="etch"
                  d={Array.from(
                    { length: Math.floor(height / 5) },
                    (_, n) => `M5 -${5 * (n + 1)}l19 9.5 19 -9.5`,
                  ).join(" ")}
                />
                <path className="block-top" d={`M5 -${height}l19 -9.5 19 9.5 -19 9.5Z`} />
              </g>
            );
          })}
          <g className="signal">
            <circle cx="24" cy={y - 14} r="3" />
            <circle className="ping" cx="24" cy={y - 14} r="4" />
          </g>
        </g>
      </svg>
      {String(i + 2).padStart(2, "0")}
    </>
  );
}

const change = (value: number) =>
  (value > 0 ? "+" : value < 0 ? "−" : "") + millions(Math.abs(value));

function SessionList({ day, select }: DaySelection) {
  const [opened, setOpened] = useState<number>();
  const [hover, setHover] = useState<number>();
  useEffect(() => {
    setOpened(undefined);
    setHover(undefined);
  }, [day]);
  const amounts = breakdown(day, tokens[day]);
  const prior = day ? breakdown(day - 1, tokens[day - 1]) : amounts;
  const changes = amounts.map((n, i) => n - prior[i]);
  return (
    <>
      <div
        id="tiny"
        role="group"
        aria-label="Daily token usage, December 2 to 15"
        data-source={hover ?? opened}
      >
        <DayButtons day={day} select={select} labels={tokens.map((n) => millions(n) + " tokens")}>
          {(i) => <Tower i={i} />}
        </DayButtons>
      </div>
      <div className="session-cols">
        <span>Session</span>
        <span>Change</span>
        <span>Tokens</span>
      </div>
      {[0, 1, 2]
        .sort((a, b) => amounts[b] - amounts[a])
        .map((i) => {
          const [title, question, answer] = examples[day][i];
          const tool = series[i];
          return (
            <details
              key={day + "-" + i}
              className={
                "excerpt" +
                (changes[i] > 0 && changes[i] === Math.max(...changes) ? " largest" : "")
              }
              name="sessions"
              onToggle={(e) => {
                if (e.currentTarget.open) {
                  setOpened(i);
                  trackDemoSession(tool.id);
                } else setOpened((active) => (active === i ? undefined : active));
              }}
            >
              <summary
                onMouseEnter={() => setHover(i)}
                onMouseLeave={() => setHover(undefined)}
                onFocus={() => setHover(i)}
                onBlur={() => setHover(undefined)}
              >
                <ToolMark tool={tool} size={21} />
                <span>{title}</span>
                <span className="session-delta">{day ? change(changes[i]) : "—"}</span>
                <b>{millions(amounts[i])}</b>
              </summary>
              <div>
                <p>
                  <strong>You</strong>
                  {question}
                </p>
                <p>
                  <strong>{tool.name}</strong>
                  {answer}
                </p>
              </div>
            </details>
          );
        })}
    </>
  );
}

export const Spike = memo(function Spike({ day, select }: DaySelection) {
  const plot = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const observer = new IntersectionObserver(
      ([entry]) => {
        if (entry.isIntersecting) {
          entry.target.classList.add("live");
          observer.disconnect();
        }
      },
      { threshold: 0.15 },
    );
    observer.observe(plot.current!);
    return () => observer.disconnect();
  }, []);
  return (
    <section className="split" id="investigate">
      <div>
        <h2>
          What caused
          <br />
          that <em>spike?</em>
        </h2>
        <p>
          Pick a day to compare each tool’s usage with the day before. Open a session to highlight
          that tool and read the exchange.
        </p>
        <Link prefetch={false} className="jump" href="/docs/usage">
          Investigate a spike
        </Link>
      </div>
      <div className="visual">
        <div className="paper">
          <div className="spike-plot" ref={plot}>
            <div className="spike-head" aria-live="polite" aria-atomic>
              <span id="date">{date(day)}</span>
              <div id="total">
                <span>{millions(tokens[day])}</span>
                <small>tokens</small>
              </div>
              <div className="comparison">
                {day > 0 && <b>{change(tokens[day] - tokens[day - 1])}</b>}
                <span>{day ? "vs " + date(day - 1) : "First day"}</span>
              </div>
            </div>
            <SessionList day={day} select={select} />
          </div>
        </div>
      </div>
    </section>
  );
});

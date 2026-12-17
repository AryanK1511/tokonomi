import { memo, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { tools } from "./samples";
import {
  breakdown,
  date,
  dollars,
  estimates,
  millions,
  series,
  shares,
  sum,
  tokens,
} from "./usage";
import { DayButtons, type DaySelection } from "./day-buttons";
import { ToolMark } from "./tool-mark";

export const ToolField = memo(function ToolField() {
  return (
    <section id="scatter" aria-label="Supported coding tools">
      <div id="verse">
        <h2>
          Usage across tools.
          <br />
          <em>One dashboard.</em>
        </h2>
      </div>
      {tools.map((tool, i) => (
        <div
          key={tool.id}
          className="piece"
          style={
            {
              "--size": tool.size,
              "--depth": Math.min(1, tool.size + 0.17),
              "--left": tool.wide[0] + "%",
              "--top": tool.wide[1] + "%",
              "--phone-left": tool.compact[0] + "%",
              "--phone-top": tool.compact[1] + "%",
              "--drift-time": 3.2 + ((i * 13) % 30) * 0.1 + "s",
              "--offset": -((i * 1.73) % 6) + "s",
            } as CSSProperties
          }
        >
          <span className="floating-mark">
            <ToolMark tool={tool} size={80} />
          </span>
        </div>
      ))}
    </section>
  );
});

// Monotone cubic interpolation keeps the curve within the observed daily peaks.
function curve(heights: number[], width: number, height: number) {
  const dx = width / (heights.length - 1);
  const y = heights.map((fraction) => fraction * height);
  const slope = y.map((n, i) => {
    if (i === 0 || i === y.length - 1) return 0;
    const a = n - y[i - 1],
      b = y[i + 1] - n;
    return a * b <= 0 ? 0 : (2 * a * b) / (a + b);
  });
  return y
    .slice(1)
    .reduce(
      (path, n, i) =>
        path +
        ` C${(i + 1 / 3) * dx} ${y[i] + slope[i] / 3} ${(i + 2 / 3) * dx} ${n - slope[i + 1] / 3} ${(i + 1) * dx} ${n}`,
      `M0 ${y[0]}`,
    );
}

export const Graph = memo(function Graph({ day, select }: DaySelection) {
  const [money, setMoney] = useState(false);
  const [size, setSize] = useState({ w: 1000, h: 300, tag: 140 });
  const plot = useRef<HTMLDivElement>(null);
  const tag = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const observer = new ResizeObserver(() =>
      setSize({
        w: plot.current!.clientWidth,
        h: plot.current!.clientHeight,
        tag: tag.current!.offsetWidth,
      }),
    );
    observer.observe(plot.current!);
    observer.observe(tag.current!);
    return () => observer.disconnect();
  }, []);
  const values = money ? estimates : tokens;
  const fmt = money ? dollars : millions;
  const max = money ? 120 : 20;
  const heights = values.map((n) => 1 - n / max);
  const { w, h } = size;
  const path = curve(heights, w, h);
  const x = day / (values.length - 1);
  const anchor = Math.min(Math.max(-size.tag / 2, -x * w), w - x * w - size.tag);
  const peak = Math.min(
    ...heights.filter((_, i) => {
      const dx = w * (i / (values.length - 1) - x);
      return dx > anchor - 5 && dx < anchor + size.tag + 5;
    }),
  );
  const lift = Math.max(0, (heights[day] - peak) * h - 4);
  const parts = breakdown(day, values[day]);
  return (
    <section id="board" aria-label="Explore sample usage">
      <div id="mount">
        <div id="preview">
          <div className="headline">
            <div>
              <div className="context">
                <span>Dec 2 – 15</span>
                <span>149 sessions</span>
                <span>2 machines</span>
              </div>
              <h2>
                <b id="figure" style={{ fontWeight: "inherit" }}>
                  {fmt(sum(values))}
                </b>
                <span>{money ? "API value" : "tokens"}</span>
              </h2>
            </div>
            <div className="mode-block">
              <div className="switcher" role="group" aria-label="Usage measure">
                <button aria-pressed={!money} onClick={() => setMoney(false)}>
                  Tokens
                </button>
                <button
                  aria-pressed={money}
                  title="Estimated API-equivalent value at available model rates"
                  onClick={() => setMoney(true)}
                >
                  API value
                </button>
              </div>
              <div className="subnote">
                {money ? (
                  <>
                    Partial estimate<span className="sep"> · </span>
                    <b>$10.86 charged</b>
                  </>
                ) : (
                  <>
                    Reported charges <b>$10.86</b>
                  </>
                )}
              </div>
            </div>
          </div>
          <div
            className="ridge"
            ref={plot}
            role="group"
            aria-label="Daily usage, December 2 to 15. Use arrow keys to change the selected day."
          >
            <div className="axis" aria-hidden>
              {[4, 3, 2, 1, 0].map((i) => (
                <i key={i} className="y" style={{ top: (4 - i) * 25 + "%" }}>
                  <span>{money ? "$" + i * 30 : i ? i * 5 + "M" : "0"}</span>
                </i>
              ))}
              {(w < 520 ? [0, 4, 8, 13] : [0, 2, 4, 6, 8, 10, 13]).map((i) => (
                <i className="x" style={{ left: (i * 100) / 13 + "%" }} key={i}>
                  {date(i)}
                </i>
              ))}
            </div>
            <div className="draw" aria-hidden>
              <div
                className="terrain"
                style={{ clipPath: `path("${path} L${w} ${h} L0 ${h} Z")` }}
              />
              <svg viewBox={`0 0 ${w} ${h}`} preserveAspectRatio="none">
                <path className="stroke" vectorEffect="non-scaling-stroke" d={path} />
              </svg>
            </div>
            <div
              className="marker"
              aria-hidden
              style={
                {
                  "--pos": x * 100 + "%",
                  "--alt": heights[day] * 100 + "%",
                  "--anchor": anchor + "px",
                  "--lift": lift + "px",
                } as CSSProperties
              }
            >
              <span className="tag" ref={tag} style={{ marginBottom: lift }}>
                {date(day)} · {fmt(values[day])}
              </span>
            </div>
            <DayButtons
              day={day}
              select={select}
              labels={values.map((n) => fmt(n) + (money ? " API equivalent" : " tokens"))}
            />
          </div>
          <div id="readout" aria-live="polite" aria-atomic>
            <div className="selectedDay">
              <small>{date(day)}</small>
              <span>
                {fmt(values[day])}
                {money ? "" : " tokens"}
              </span>
            </div>
            {series.map((tool, i) => (
              <div className="daily-tool" key={tool.id}>
                <ToolMark tool={tool} size={30} decorative />
                <div>
                  <span>{i === 1 ? "OpenAI Codex" : tool.name}</span>
                  <strong>{fmt(parts[i])}</strong>
                </div>
                <span className="fraction">{Number((100 * shares[day][i]).toFixed(1))}%</span>
              </div>
            ))}
          </div>
        </div>
      </div>
    </section>
  );
});

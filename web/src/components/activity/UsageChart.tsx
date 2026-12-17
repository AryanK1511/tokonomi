import { lazy, Suspense, useContext, useMemo, useRef, useState } from "react";
import type { EChartsOption } from "echarts";
import type { BurnPoint, OverviewResponse } from "@/api/hub/overview";
import type { Measure } from "@/api/hub/types";
import { groupSeries, seriesLimit, toolSeries, type Series } from "@/components/charts/tool-series";
import { useCatalog } from "@/components/integrations/Catalog";
import { ActivityClock, clearBucket, useActivity } from "@/lib/activity";
import { formatApiValue, formatInteger, formatUsdFromNanodollars } from "@/lib/format";
import { axisTickFormatter, currentDay, formatBucket } from "@/lib/time";

const EChart = lazy(async () => ({ default: (await import("@/components/charts/EChart")).EChart }));
const grid = { left: 60, top: 14, right: 6, bottom: 42 };
const height = 252;
type Props = {
  report: OverviewResponse;
  measure: Measure;
  zone: string;
  selected?: BurnPoint;
  onSelect: (point: BurnPoint) => void;
  onZoom: (window: Pick<BurnPoint, "start_us" | "end_us">) => void;
};

function chartLayout(report: OverviewResponse, zone: string, now: number) {
  const points = report.burn_series;
  const start = report.since_us ?? points[0].start_us;
  const last = points[points.length - 1];
  const today = report.interval === "day" ? currentDay(zone, now) : undefined;
  const partial =
    today &&
    last.start_us >= today.since_us &&
    last.end_us === report.until_us &&
    last.end_us < today.until_us;
  // Only extend the drawing and hit area. Selection and zoom use the original Hub bounds.
  const end = partial ? today.until_us : report.until_us;
  const displayEnd = (point: BurnPoint) => (partial && point === last ? end : point.end_us);
  return { start, span: end - start, displayEnd, todayPoint: partial ? last : undefined };
}

function chartOptions(
  { start, span, displayEnd }: ReturnType<typeof chartLayout>,
  report: OverviewResponse,
  series: Series[],
  measure: Measure,
  zone: string,
): EChartsOption {
  const points = report.burn_series;
  const baseline = points.map(() => 0);
  const axis = {
    color: "#A6A49B",
    fontSize: 11,
    fontFamily: "IBM Plex Mono, monospace",
  };
  const number = new Intl.NumberFormat("en-US", {
    notation: "compact",
    maximumSignificantDigits: 3,
  });
  function ticks(count: number) {
    const interval = span / count;
    const format = axisTickFormatter(start, span, interval, zone);
    return {
      interval,
      axisLabel: {
        ...axis,
        margin: 13,
        hideOverlap: true,
        showMaxLabel: false,
        align: "left" as const,
        formatter: (offset: number) => (start + offset < report.until_us ? format(offset) : ""),
      },
    };
  }
  return {
    animation: false,
    grid,
    xAxis: {
      type: "value",
      min: 0,
      max: span,
      splitLine: { show: false },
      ...ticks(8),
    },
    media: [
      { query: { maxWidth: 720 }, option: { xAxis: ticks(5) } },
      { query: { maxWidth: 480 }, option: { xAxis: ticks(3) } },
      { option: { xAxis: ticks(8) } },
    ],
    yAxis: {
      type: "value",
      min: 0,
      minInterval: 1,
      splitNumber: 4,
      splitLine: { lineStyle: { color: "#30302D" } },
      axisLabel: {
        ...axis,
        margin: 10,
        formatter: (v: number) =>
          measure === "tokens" ? number.format(v) : "$" + number.format(v / 1e9),
      },
    },
    series: series.map(({ name, color, values }) => ({
      type: "custom",
      name,
      silent: true,
      encode: { x: [0, 1], y: [2, 3] },
      data: points.map((point, i) => {
        const bottom = baseline[i];
        baseline[i] += Number(values[i]);
        return [point.start_us - start, displayEnd(point) - start, bottom, baseline[i]];
      }),
      renderItem: (_, api) => {
        const [left, bottom] = api.coord([api.value(0), api.value(2)]);
        const [right, top] = api.coord([api.value(1), api.value(3)]);
        if (bottom === top) return;
        const width = Math.max(1, Math.min(54, (right - left) * 0.76));
        return {
          type: "rect",
          shape: { x: (right + left - width) / 2, y: top, width, height: bottom - top },
          style: { fill: color },
        };
      },
    })),
  };
}

// Buckets have unequal widths and there can be long gaps without activity.
function nearestPoint(points: BurnPoint[], us: number) {
  let lo = 0;
  let hi = points.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (us < (points[mid].end_us + points[mid + 1].start_us) / 2) hi = mid;
    else lo = mid + 1;
  }
  return lo;
}

export function UsageChart({ report, measure, selected, zone, onSelect, onZoom }: Props) {
  const catalog = useCatalog();
  const [expanded, setExpanded] = useState(false);
  const [hover, setHover] = useState<number>();
  const [focus, setFocus] = useState<number>();
  const [drag, setDrag] = useState<number>();
  const zoomed = useRef(false);
  const points = report.burn_series;
  const now = useContext(ActivityClock);
  const layout = useMemo(() => chartLayout(report, zone, now), [report, zone, now]);
  const { start, span, displayEnd, todayPoint } = layout;
  const percent = (us: number) => ((us - start) / span) * 100;
  const { series, count, option } = useMemo(() => {
    const items = toolSeries(report.burn_series, catalog, measure);
    const series = groupSeries(items, expanded);
    return {
      series,
      count: items.length,
      option: chartOptions(layout, report, series, measure, zone),
    };
  }, [catalog, report, measure, expanded, zone, layout]);
  const format = (value: number | bigint) =>
    measure === "tokens" ? formatInteger(value) + " tokens" : formatUsdFromNanodollars(value);
  const title = (point: BurnPoint) =>
    formatBucket(point.start_us, report.interval, zone) + (point === todayPoint ? " (today so far)" : "");
  const total = (point: BurnPoint) =>
    measure === "tokens"
      ? format(point.total_tokens)
      : formatApiValue(point.total_nanodollars, point.unpriced_events, point.event_count);
  const current = hover ?? focus;
  const active = current === undefined ? undefined : points[current];
  // Give the whole chart one tab stop. Subpixel bars share one movable target.
  const dense = points.length > 180;
  const entry = selected ? Math.max(0, points.indexOf(selected)) : 0;
  const cursor = active && current != null ? current : entry;
  const tabStop = focus != null && points[focus] ? focus : entry;
  const targets = dense ? [cursor] : points.map((_, index) => index);
  const spanStyle = (first: BurnPoint, last = first) => ({
    left: percent(first.start_us) + "%",
    width: percent(displayEnd(last)) - percent(first.start_us) + "%",
  });
  const resetPointer = () => {
    setDrag(undefined);
    setHover(undefined);
  };

  return (
    <>
      <div className="chart-info">
        <ul className="chart-legend" aria-label="Chart series">
          {series.map(({ color, name }, i) => (
            <li key={name}>
              <span className="swatch" style={{ background: color }} />
              {!expanded && count > seriesLimit && i === seriesLimit ? (
                <button type="button" onClick={() => setExpanded(true)}>
                  {name}
                </button>
              ) : (
                <span>{name}</span>
              )}
            </li>
          ))}
          {todayPoint && (
            <li>
              <span className="swatch today-slot" />
              Today so far
            </li>
          )}
          {expanded && count > seriesLimit && (
            <li>
              <button type="button" onClick={() => setExpanded(false)}>
                Show less
              </button>
            </li>
          )}
        </ul>
        <p className="caption">
          Select a bar for sessions · Drag to zoom{dense && " · Arrow keys to step"}
        </p>
      </div>
      {series.length === 0 && (
        <p role="status">
          {measure === "tokens"
            ? "No tokens in this range."
            : report.by_tool.every((tool) => tool.unpriced_events === tool.event_count)
              ? "No rates available for this range."
              : "API-equivalent value is $0.00 at known rates."}
        </p>
      )}
      <div className="plot" style={{ height }}>
        <Suspense
          fallback={
            <p role="status" className="caption">
              Drawing chart…
            </p>
          }
        >
          <EChart option={option} height={height} />
        </Suspense>
        <div
          className="plot-interaction"
          style={grid}
          onPointerLeave={resetPointer}
          onPointerCancel={resetPointer}
        >
          {todayPoint && <span className="today-slot" style={spanStyle(todayPoint)} />}
          {dense && selected && (
            <span className="bar-marker selected" style={spanStyle(selected)} />
          )}
          {dense && active && <span className="bar-marker" style={spanStyle(active)} />}
          {drag != null && points[drag] && active && drag !== hover && (
            <span
              className="zoom-band"
              style={spanStyle(points[Math.min(drag, cursor)], points[Math.max(drag, cursor)])}
            />
          )}
          {targets.map((i) => {
            const point = points[i];
            function target(event: { currentTarget: HTMLButtonElement; clientX: number }) {
              if (!dense) return i;
              const { left, width } = event.currentTarget.getBoundingClientRect();
              const perPixel = span / width;
              const us = start + (event.clientX - left) * perPixel;
              const index = nearestPoint(points, us);
              const hit = points[index];
              if (us < hit.start_us - perPixel || us > displayEnd(hit) + perPixel) return undefined;
              return index;
            }
            return (
              <button
                type="button"
                key={dense ? "cursor" : point.start_us}
                className={dense ? "chart-cursor" : undefined}
                style={dense ? undefined : spanStyle(point)}
                aria-label={"Show sessions for " + title(point) + " · " + total(point)}
                aria-pressed={point.start_us === selected?.start_us}
                tabIndex={dense || i === tabStop ? 0 : -1}
                aria-description="Use arrow keys, Home or End to move between bars."
                onKeyDown={(event) => {
                  const next = {
                    Home: 0,
                    End: points.length - 1,
                    ArrowLeft: Math.max(0, i - 1),
                    ArrowRight: Math.min(points.length - 1, i + 1),
                  }[event.key];
                  if (next == null || event.altKey || event.metaKey || event.ctrlKey) return;
                  event.preventDefault();
                  setHover(undefined);
                  setFocus(next);
                  if (!dense) {
                    event.currentTarget.parentElement?.querySelectorAll("button")[next]?.focus();
                  }
                }}
                onFocus={(event) => {
                  if (event.currentTarget.matches(":focus-visible")) setFocus(i);
                }}
                onBlur={() => setFocus(undefined)}
                onPointerEnter={(event) => setHover(target(event))}
                onPointerMove={dense ? (event) => setHover(target(event)) : undefined}
                onPointerLeave={() => setHover(undefined)}
                onPointerDown={(event) => {
                  zoomed.current = false;
                  if (event.button === 0 || event.button == null) setDrag(target(event));
                  if (event.currentTarget.hasPointerCapture?.(event.pointerId)) {
                    event.currentTarget.releasePointerCapture(event.pointerId);
                  }
                }}
                onPointerUp={(event) => {
                  const end = target(event);
                  setDrag(undefined);
                  if (end == null || drag == null || !points[drag] || drag === end) return;
                  zoomed.current = true;
                  onZoom({
                    start_us: points[Math.min(drag, end)].start_us,
                    end_us: points[Math.max(drag, end)].end_us,
                  });
                }}
                onClick={(event) => {
                  if (event.detail && zoomed.current) return;
                  setHover(undefined);
                  const index = event.detail ? target(event) : i;
                  if (index != null) onSelect(points[index]);
                }}
              />
            );
          })}
          {active && current != null && (
            <div
              className="point-details"
              role="tooltip"
              style={{
                [percent(active.start_us) > 50 ? "right" : "left"]:
                  Math.min(
                    50,
                    percent(active.start_us) > 50
                      ? 100 - percent(active.start_us)
                      : percent(displayEnd(active)),
                  ) + "%",
              }}
            >
              <strong>{title(active)}</strong>
              {series.map(
                ({ color, name, values }) =>
                  values[current] > 0 && (
                    <div key={name}>
                      <span className="swatch" style={{ background: color }} />
                      <span>{name}</span>
                      <b>{format(values[current])}</b>
                    </div>
                  ),
              )}
              <div>
                Total <b>{total(active)}</b>
              </div>
            </div>
          )}
        </div>
      </div>
    </>
  );
}

type Window = Pick<BurnPoint, "start_us" | "end_us">;
const rangeKeys = ["range", "since_us", "until_us"];

export function useChartZoom() {
  const { params, setParams } = useActivity();
  const [previous, setPrevious] = useState<URLSearchParams>();

  function zoom(window?: Window) {
    const query = clearBucket(new URLSearchParams(params));
    for (const key of rangeKeys) query.delete(key);
    if (window) {
      setPrevious(params);
      query.set("since_us", String(window.start_us));
      query.set("until_us", String(window.end_us));
    } else {
      for (const key of rangeKeys) {
        const value = previous?.get(key);
        if (value) query.set(key, value);
      }
      setPrevious(undefined);
    }
    setParams(query);
  }

  return { previous, zoom };
}

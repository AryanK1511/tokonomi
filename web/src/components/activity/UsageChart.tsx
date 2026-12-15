import { lazy, Suspense, useMemo, useRef, useState } from "react";
import type { EChartsOption } from "echarts";
import type { BurnPoint, OverviewResponse } from "@/api/hub/overview";
import { toolSeries } from "@/components/charts/tool-series";
import { useCatalog } from "@/components/integrations/Catalog";
import { formatApiValue, formatInteger, formatUsdFromNanodollars } from "@/lib/format";
import { useTheme } from "@/lib/theme";
import { formatBucket } from "@/lib/time";

const EChart = lazy(async () => ({ default: (await import("@/components/charts/EChart")).EChart }));
const grid = { left: 60, top: 14, right: 6, bottom: 34 };
const height = 252;
const limit = 5;

export type Measure = "tokens" | "cost";
type Series = { name: string; color: string; values: (number | bigint)[] };
type Props = {
  report: OverviewResponse;
  measure: Measure;
  zone: string;
  selected?: BurnPoint;
  onSelect: (point: BurnPoint) => void;
  onZoom: (window: Pick<BurnPoint, "start_us" | "end_us">) => void;
};

function groupSeries(items: ReturnType<typeof toolSeries>, dark: boolean, expanded: boolean) {
  const sorted = items
    .map(({ name, itemStyle, values }) => ({
      name,
      color: itemStyle.color,
      values,
      total: values.reduce<bigint>((sum, n) => sum + BigInt(n), 0n),
    }))
    .sort((a, b) => Number(b.total - a.total));
  if (expanded || sorted.length <= limit) return sorted;
  const rest = sorted.slice(limit);
  return [
    ...sorted.slice(0, limit),
    {
      name: "Other (" + rest.length + ")",
      color: dark ? "#A8A69C" : "#68645D",
      values: rest[0].values.map((_, i) =>
        rest.reduce((sum, item) => sum + BigInt(item.values[i]), 0n),
      ),
    },
  ];
}

function chartOptions(
  report: OverviewResponse,
  series: Series[],
  measure: Measure,
  dark: boolean,
  zone: string,
): EChartsOption {
  const points = report.burn_series;
  const start = report.since_us ?? points[0].start_us;
  const span = report.until_us - start;
  const baseline = points.map(() => 0);
  const axis = {
    color: dark ? "#A6A49B" : "#69655C",
    fontSize: 11,
    fontFamily: "IBM Plex Mono, monospace",
  };
  const number = new Intl.NumberFormat("en-US", {
    notation: "compact",
    maximumSignificantDigits: 3,
  });
  const date = new Intl.DateTimeFormat("en-US", {
    timeZone: zone,
    ...(span <= 86_400_000_000
      ? { hour: "2-digit", minute: "2-digit", hourCycle: "h23" }
      : span > 365 * 86_400_000_000
        ? { month: "short", year: "2-digit" }
        : { month: "short", day: "numeric" }),
  });
  return {
    animation: false,
    grid,
    xAxis: {
      type: "value",
      min: 0,
      max: span,
      interval: span / 8,
      splitLine: { show: false },
      axisLabel: {
        ...axis,
        margin: 13,
        hideOverlap: true,
        showMaxLabel: false,
        align: "left",
        formatter: (us: number) => date.format((us + start) / 1000),
      },
    },
    media: [
      { query: { maxWidth: 720 }, option: { xAxis: { interval: span / 5 } } },
      { query: { maxWidth: 480 }, option: { xAxis: { interval: span / 3 } } },
    ],
    yAxis: {
      type: "value",
      min: 0,
      minInterval: 1,
      splitNumber: 4,
      splitLine: { lineStyle: { color: dark ? "#30302D" : "#E7E2D7" } },
      axisLabel: {
        ...axis,
        margin: 10,
        formatter: (v: number) =>
          measure === "tokens" ? number.format(v) : "$" + number.format(v / 1e9),
      },
    },
    // Use actual bounds so inactive periods stay blank and shortened days have the right width.
    series: series.map(({ name, color, values }) => ({
      type: "custom",
      name,
      silent: true,
      encode: { x: [0, 1], y: [2, 3] },
      data: points.map(({ start_us, end_us }, i) => {
        const bottom = baseline[i];
        baseline[i] += Number(values[i]);
        return [start_us - start, end_us - start, bottom, baseline[i]];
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

export function UsageChart({ report, measure, selected, zone, onSelect, onZoom }: Props) {
  const catalog = useCatalog();
  const dark = useTheme().theme === "dark";
  const [expanded, setExpanded] = useState(false);
  const [hover, setHover] = useState<number>();
  const drag = useRef<number>(undefined);
  const points = report.burn_series;
  const start = report.since_us ?? points[0].start_us;
  const percent = (us: number) => ((us - start) / (report.until_us - start)) * 100;
  const { series, count, option } = useMemo(() => {
    const items = toolSeries(report.burn_series, catalog, dark, measure);
    const series = groupSeries(items, dark, expanded);
    return {
      series,
      count: items.length,
      option: chartOptions(report, series, measure, dark, zone),
    };
  }, [catalog, report, measure, dark, expanded, zone]);
  const format = (value: number | bigint) =>
    measure === "tokens" ? formatInteger(value) + " tokens" : formatUsdFromNanodollars(value);
  const title = (point: BurnPoint) => formatBucket(point.start_us, report.interval, zone);
  const total = (point: BurnPoint) =>
    measure === "tokens"
      ? format(point.total_tokens)
      : formatApiValue(point.total_nanodollars, point.unpriced_events, point.event_count);
  const active = hover === undefined ? undefined : points[hover];

  return (
    <>
      <div className="chart-info">
        <ul className="chart-legend" aria-label="Chart series">
          {series.map(({ color, name }, i) => (
            <li key={name}>
              <span className="swatch" style={{ background: color }} />
              {!expanded && count > limit && i === limit ? (
                <button type="button" onClick={() => setExpanded(true)}>
                  {name}
                </button>
              ) : (
                <span>{name}</span>
              )}
            </li>
          ))}
          {expanded && count > limit && (
            <li>
              <button type="button" onClick={() => setExpanded(false)}>
                Show less
              </button>
            </li>
          )}
        </ul>
        <p className="caption">Select a bar for sessions · Drag to zoom</p>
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
          onPointerLeave={() => {
            drag.current = undefined;
            setHover(undefined);
          }}
          onPointerCancel={() => {
            drag.current = undefined;
            setHover(undefined);
          }}
        >
          {points.map((point, i) => {
            const left = percent(point.start_us);
            const end = percent(point.end_us);
            return (
              <button
                type="button"
                key={point.start_us}
                style={{ left: left + "%", width: end - left + "%" }}
                aria-label={"Show sessions for " + title(point) + " · " + total(point)}
                aria-pressed={point.start_us === selected?.start_us}
                onFocus={() => setHover(i)}
                onBlur={() => setHover(undefined)}
                onPointerEnter={() => setHover(i)}
                onPointerLeave={() => setHover(undefined)}
                onPointerDown={(event) => {
                  if (event.button === 0 || event.button == null) drag.current = i;
                  if (event.currentTarget.hasPointerCapture?.(event.pointerId)) {
                    event.currentTarget.releasePointerCapture(event.pointerId);
                  }
                }}
                onPointerUp={() => {
                  const from = drag.current;
                  drag.current = undefined;
                  if (from != null && from !== i)
                    onZoom({
                      start_us: points[Math.min(from, i)].start_us,
                      end_us: points[Math.max(from, i)].end_us,
                    });
                }}
                onClick={() => {
                  setHover(undefined);
                  onSelect(point);
                }}
              />
            );
          })}
          {active && hover != null && (
            <div
              className="point-details"
              role="tooltip"
              style={{
                [percent(active.start_us) > 50 ? "right" : "left"]:
                  Math.min(
                    50,
                    percent(active.start_us) > 50
                      ? 100 - percent(active.start_us)
                      : percent(active.end_us),
                  ) + "%",
              }}
            >
              <strong>{title(active)}</strong>
              {series.map(
                ({ color, name, values }) =>
                  values[hover] > 0 && (
                    <div key={name}>
                      <span className="swatch" style={{ background: color }} />
                      <span>{name}</span>
                      <b>{format(values[hover])}</b>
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

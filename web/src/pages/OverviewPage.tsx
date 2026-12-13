import { useMemo, useState } from "react";
import type { EChartsOption } from "echarts";
import {
  AlertTriangle,
  ArrowUpRight,
  Cpu,
  Layers,
  TrendingUp,
  Zap,
} from "lucide-react";
import { Link } from "react-router-dom";
import { useOverviewQuery } from "@/api/hub/overview";
import { EChart } from "@/components/charts/EChart";
import { Standings } from "@/components/podium/Standings";
import {
  HubUnavailableBanner,
  PageHeader,
  Panel,
  StatusPill,
  ToolBadge,
} from "@/components/ui/primitives";
import {
  formatInteger,
  formatPercentFromBps,
  formatRelativeTime,
  formatRoi,
  formatTokens,
  formatUsdFromNanodollars,
  NANODOLLARS_PER_USD,
  sumTokens,
  TOOL_META,
} from "@/lib/format";
import { useTheme } from "@/lib/theme";
import { cn } from "@/lib/utils";

const RANGES = [
  { id: "24h", label: "24h" },
  { id: "7d", label: "7d" },
  { id: "30d", label: "30d" },
  { id: "90d", label: "90d" },
  { id: "all", label: "All" },
] as const;

export function OverviewPage() {
  const [range, setRange] = useState<string>("30d");
  const { theme } = useTheme();

  const { data, isLoading, isPlaceholderData, error, refetch } = useOverviewQuery(range);

  const burnChartOption = useMemo<EChartsOption>(() => {
    const isDark = theme === "dark";
    const series = data?.burn_series ?? [];
    const dates = series.map((p) => p.bucket.slice(5));
    const gridColor = isDark ? "rgba(255,255,255,0.06)" : "rgba(15,23,42,0.07)";
    const axisColor = isDark ? "#6b7280" : "#64748b";
    const tooltipBg = isDark ? "#161920" : "#ffffff";
    const tooltipBorder = isDark ? "rgba(255,255,255,0.12)" : "rgba(15,23,42,0.12)";
    const textColor = isDark ? "#f3f4f6" : "#0f172a";

    return {
      animationDuration: 350,
      tooltip: {
        trigger: "axis",
        backgroundColor: tooltipBg,
        borderColor: tooltipBorder,
        borderWidth: 1,
        textStyle: {
          color: textColor,
          fontSize: 12,
          fontFamily: "JetBrains Mono, monospace",
        },
        valueFormatter: (val) => `$${Number(val ?? 0).toFixed(2)}`,
      },
      legend: {
        top: 0,
        right: 0,
        icon: "circle",
        itemWidth: 8,
        itemHeight: 8,
        textStyle: {
          color: axisColor,
          fontSize: 11,
        },
      },
      grid: {
        top: 32,
        right: 12,
        bottom: 24,
        left: 48,
      },
      xAxis: {
        type: "category",
        boundaryGap: false,
        data: dates,
        axisLine: { lineStyle: { color: gridColor } },
        axisTick: { show: false },
        axisLabel: { color: axisColor, fontSize: 11, fontFamily: "JetBrains Mono, monospace" },
      },
      yAxis: {
        type: "value",
        splitLine: { lineStyle: { color: gridColor } },
        axisLabel: {
          color: axisColor,
          fontSize: 11,
          fontFamily: "JetBrains Mono, monospace",
          formatter: (v: number) => `$${v}`,
        },
      },
      series: [
        {
          name: "Claude Code",
          type: "line",
          stack: "burn",
          smooth: 0.25,
          showSymbol: false,
          lineStyle: { width: 1.75, color: TOOL_META.claude_code.color },
          itemStyle: { color: TOOL_META.claude_code.color },
          areaStyle: { color: "rgba(217, 119, 87, 0.18)" },
          data: series.map((p) =>
            Number((p.claude_code_nanodollars / NANODOLLARS_PER_USD).toFixed(2)),
          ),
        },
        {
          name: "OpenAI Codex",
          type: "line",
          stack: "burn",
          smooth: 0.25,
          showSymbol: false,
          lineStyle: { width: 1.75, color: TOOL_META.codex.color },
          itemStyle: { color: TOOL_META.codex.color },
          areaStyle: { color: "rgba(16, 185, 129, 0.16)" },
          data: series.map((p) =>
            Number((p.codex_nanodollars / NANODOLLARS_PER_USD).toFixed(2)),
          ),
        },
        {
          name: "Antigravity",
          type: "line",
          stack: "burn",
          smooth: 0.25,
          showSymbol: false,
          lineStyle: { width: 1.75, color: TOOL_META.antigravity.color },
          itemStyle: { color: TOOL_META.antigravity.color },
          areaStyle: { color: "rgba(129, 140, 248, 0.16)" },
          data: series.map((p) =>
            Number((p.antigravity_nanodollars / NANODOLLARS_PER_USD).toFixed(2)),
          ),
        },
      ],
    };
  }, [data, theme]);

  if (error) {
    return (
      <div>
        <PageHeader
          title="Overview"
          subtitle="Multi-machine token burn, API-equivalent value, and subscription ROI"
        />
        <HubUnavailableBanner
          error={error as Error}
          onRetry={() => void refetch()}
        />
      </div>
    );
  }

  const totalTokens = data ? sumTokens(data.total_tokens) : 0;
  const netDeltaNano =
    data && data.total_plan_price_nanodollars !== null
      ? data.total_api_cost_nanodollars - data.total_plan_price_nanodollars
      : null;

  return (
    <div className="space-y-5">
      <PageHeader
        title="Overview"
        subtitle="Multi-machine token burn, API-equivalent value, and flat-rate subscription ROI"
        actions={
          <div
            aria-busy={isPlaceholderData}
            className="inline-flex items-center rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-panel)] p-0.5 aria-busy:opacity-60"
          >
            {RANGES.map((r) => (
              <button
                key={r.id}
                type="button"
                onClick={() => setRange(r.id)}
                className={cn(
                  "rounded-md px-2.5 py-1 font-mono text-xs font-medium transition-colors cursor-pointer",
                  range === r.id
                    ? "bg-[var(--bg-elevated)] text-[var(--text-primary)]"
                    : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]",
                )}
              >
                {r.label}
              </button>
            ))}
          </div>
        }
      />

      {Object.entries(data?.auto_review_estimates ?? {}).map(([model, count]) => (
        <p key={model} className="text-xs text-[var(--text-secondary)]">
          {formatInteger(count)} codex-auto-review {count === 1 ? "event" : "events"} estimated using {model} rates.
        </p>
      ))}

      {data && data.unpriced_models.length > 0 && (
        <div
          role="alert"
          className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-amber-500/30 bg-amber-500/8 px-4 py-2.5 text-xs"
        >
          <div className="flex items-center gap-2.5">
            <AlertTriangle className="h-4 w-4 shrink-0 text-amber-400" />
            <div>
              <span className="font-medium text-amber-300">
                Unpriced models detected ({formatInteger(data.unpriced_events)} events):
              </span>{" "}
              <span className="font-mono text-[var(--text-secondary)]">
                {data.unpriced_models.join(", ")}
              </span>
              <span className="text-[var(--text-muted)]">
                {" "}
                — priced at $0.00 until the catalog updates.
              </span>
            </div>
          </div>
          <Link
            to="/settings"
            className="font-medium text-amber-300 underline-offset-4 hover:underline"
          >
            Review config
          </Link>
        </div>
      )}

      {isLoading || !data ? (
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
          {[0, 1, 2, 3].map((i) => (
            <Panel key={i} className="h-24 animate-pulse p-4" />
          ))}
        </div>
      ) : (
        <>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
            <Panel className="p-4">
              <div className="flex items-center justify-between text-[11px] font-medium text-[var(--text-secondary)]">
                <span>API-Equivalent Burn ({data.range})</span>
                <Zap className="h-3.5 w-3.5 text-[var(--text-muted)]" />
              </div>
              <div className="mt-2 font-mono text-2xl font-semibold tracking-tight tabular-nums">
                {formatUsdFromNanodollars(data.total_api_cost_nanodollars)}
              </div>
              <div className="mt-1 flex items-center gap-2 font-mono text-[11px] text-[var(--text-muted)] tabular-nums">
                <span>
                  Plan spend:{" "}
                  {data.total_plan_price_nanodollars !== null
                    ? formatUsdFromNanodollars(data.total_plan_price_nanodollars, 0)
                    : "Unconfigured"}
                </span>
                {netDeltaNano !== null && (
                  <span
                    className={
                      netDeltaNano >= 0 ? "text-emerald-400" : "text-rose-400"
                    }
                  >
                    ({netDeltaNano >= 0 ? "+" : ""}
                    {formatUsdFromNanodollars(netDeltaNano, 0)})
                  </span>
                )}
              </div>
            </Panel>

            <Panel className="p-4">
              <div className="flex items-center justify-between text-[11px] font-medium text-[var(--text-secondary)]">
                <span>Overall Subscription ROI</span>
                <TrendingUp className="h-3.5 w-3.5 text-[var(--text-muted)]" />
              </div>
              <div className="mt-2 flex items-baseline gap-2">
                <span
                  className={cn(
                    "font-mono text-2xl font-semibold tracking-tight tabular-nums",
                    data.overall_roi_bps !== null && data.overall_roi_bps >= 10_000
                      ? "text-emerald-400"
                      : "text-[var(--text-primary)]",
                  )}
                >
                  {formatRoi(data.overall_roi_bps)}
                </span>
                <span className="text-[11px] text-[var(--text-muted)]">
                  API ÷ plan
                </span>
              </div>
              <div className="mt-1 font-mono text-[11px] text-[var(--text-muted)] tabular-nums">
                {formatInteger(data.session_count)} sessions tracked
              </div>
            </Panel>

            <Panel className="p-4">
              <div className="flex items-center justify-between text-[11px] font-medium text-[var(--text-secondary)]">
                <span>Total Tokens</span>
                <Layers className="h-3.5 w-3.5 text-[var(--text-muted)]" />
              </div>
              <div className="mt-2 font-mono text-2xl font-semibold tracking-tight tabular-nums">
                {formatTokens(totalTokens)}
              </div>
              <div className="mt-1 flex items-center gap-3 font-mono text-[11px] text-[var(--text-muted)] tabular-nums">
                <span>Cache hit {formatPercentFromBps(data.cache_hit_ratio_bps)}</span>
                <span>Subagents {formatPercentFromBps(data.subagent_share_bps)}</span>
              </div>
            </Panel>

            <Panel className="p-4">
              <div className="flex items-center justify-between text-[11px] font-medium text-[var(--text-secondary)]">
                <span>Fleet Status</span>
                <Cpu className="h-3.5 w-3.5 text-[var(--text-muted)]" />
              </div>
              <div className="mt-2 font-mono text-2xl font-semibold tracking-tight tabular-nums">
                {data.active_machine_count}
                <span className="text-base font-normal text-[var(--text-muted)]">
                  /{data.total_machine_count}
                </span>
              </div>
              <div className="mt-1 text-[11px] text-[var(--text-muted)]">
                machines reporting live
              </div>
            </Panel>
          </div>

          <div className="grid items-stretch gap-3 xl:grid-cols-[1.2fr_1fr]">
            <Standings tools={data.by_tool} />
            <div className="grid gap-2">
              {data.by_tool.map((item) => {
                const meta = TOOL_META[item.tool];
                const pct =
                  item.plan_price_nanodollars && item.plan_price_nanodollars > 0
                    ? Math.min(
                        100,
                        Math.round(
                          (item.api_cost_nanodollars / item.plan_price_nanodollars) * 100,
                        ),
                      )
                    : 0;
                return (
                  <Panel key={item.tool} className="grid grid-cols-2 items-center gap-x-2 p-3">
                    <div className="flex flex-col items-start gap-1">
                      <ToolBadge tool={item.tool} />
                      <span className="font-mono text-[11px] text-[var(--text-muted)]">
                        {item.plan_label ?? "No plan"}
                      </span>
                    </div>

                    <div className="flex flex-wrap items-baseline justify-between">
                      <div>
                        <div className="font-mono text-xl font-semibold tabular-nums">
                          {formatUsdFromNanodollars(item.api_cost_nanodollars)}
                        </div>
                        <div className="mt-0.5 font-mono text-[11px] text-[var(--text-muted)] tabular-nums">
                          vs{" "}
                          {item.plan_price_nanodollars !== null
                            ? `${formatUsdFromNanodollars(item.plan_price_nanodollars, 0)}/mo`
                            : "pay-as-you-go"}
                        </div>
                      </div>
                      <div className="text-right">
                        <div
                          className="font-mono text-lg font-semibold tabular-nums"
                          style={{ color: meta.color }}
                        >
                          {formatRoi(item.roi_bps)}
                        </div>
                        <div className="text-[10px] uppercase tracking-wider text-[var(--text-muted)]">
                          ROI
                        </div>
                      </div>
                    </div>

                    <div className="col-span-2 mt-2 h-1 w-full overflow-hidden rounded-full bg-[var(--bg-elevated)]">
                      <div
                        className="h-full rounded-full transition-all"
                        style={{ width: `${pct}%`, backgroundColor: meta.color }}
                      />
                    </div>

                    <div className="col-span-2 mt-2 grid grid-cols-3 gap-2 font-mono text-[11px] tabular-nums">
                      <div>
                        <div className="text-[10px] text-[var(--text-muted)]">Tokens</div>
                        <div className="text-[var(--text-primary)]">
                          {formatTokens(sumTokens(item.tokens))}
                        </div>
                      </div>
                      <div>
                        <div className="text-[10px] text-[var(--text-muted)]">Cache Read</div>
                        <div className="text-[var(--text-primary)]">
                          {formatTokens(item.tokens.cache_read_tokens)}
                        </div>
                      </div>
                      <div>
                        <div className="text-[10px] text-[var(--text-muted)]">Thinking</div>
                        <div className="text-[var(--text-primary)]">
                          {formatTokens(item.tokens.thinking_tokens)}
                        </div>
                      </div>
                    </div>
                  </Panel>
                );
              })}
            </div>
          </div>

          <Panel className="p-4">
            <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
              <div>
                <h2 className="text-sm font-semibold text-[var(--text-primary)]">
                  API-Equivalent Burn Over Time
                </h2>
                <p className="text-[11px] text-[var(--text-secondary)]">
                  Daily stacked burn across all enrolled machines in exact API dollars
                </p>
              </div>
              <Link
                to="/attribution"
                className="inline-flex items-center gap-1 text-xs font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
              >
                Explore attribution
                <ArrowUpRight className="h-3.5 w-3.5" />
              </Link>
            </div>
            <EChart option={burnChartOption} height={270} />
          </Panel>

          <Panel className="p-4">
            <div className="mb-3 flex items-center justify-between">
              <div>
                <h2 className="text-sm font-semibold text-[var(--text-primary)]">
                  Active Machine Strip
                </h2>
                <p className="text-[11px] text-[var(--text-secondary)]">
                  Enrolled agents pushing deduplicated usage events and trace chunks
                </p>
              </div>
              <Link
                to="/machines"
                className="inline-flex items-center gap-1 text-xs font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
              >
                Manage fleet
                <ArrowUpRight className="h-3.5 w-3.5" />
              </Link>
            </div>

            <div className="grid grid-cols-1 gap-2.5 md:grid-cols-3">
              {data.machines.map((machine) => (
                <div
                  key={machine.machine_id}
                  className="flex flex-col justify-between rounded-md border border-[var(--border-hairline)] bg-[var(--bg-canvas)] p-3"
                >
                  <div className="flex items-start justify-between gap-2">
                    <div>
                      <div className="font-mono text-xs font-semibold text-[var(--text-primary)]">
                        {machine.hostname}
                      </div>
                      <div className="mt-0.5 font-mono text-[11px] text-[var(--text-muted)]">
                        {machine.os ?? "unknown"} · {machine.arch ?? "unknown"} ·{" "}
                        {machine.agent_version ? `v${machine.agent_version}` : "—"}
                      </div>
                    </div>
                    <StatusPill status={machine.status} />
                  </div>
                  <div className="mt-3 flex items-center justify-between border-t border-[var(--border-hairline)] pt-2 font-mono text-[11px] tabular-nums">
                    <span className="text-[var(--text-secondary)]">
                      {formatUsdFromNanodollars(machine.cost_nanodollars_30d)} (30d)
                    </span>
                    <span className="text-[var(--text-muted)]">
                      {formatRelativeTime(machine.last_seen_at)}
                    </span>
                  </div>
                </div>
              ))}
            </div>
          </Panel>
        </>
      )}
    </div>
  );
}

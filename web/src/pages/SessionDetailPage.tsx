import { useCatalog } from "@/components/integrations/Catalog";
import { useMemo } from "react";
import type { EChartsOption } from "echarts";
import { ArrowLeft, FileSearch, GitBranch, Layers } from "lucide-react";
import { Link, useParams, useSearchParams } from "react-router-dom";
import { type SessionTreeNode, useSessionDetailQuery } from "@/api/hub/sessions";
import { chartColor } from "@/components/charts/tool-series";
import { EChart } from "@/components/charts/EChart";
import {
  Button,
  HubUnavailableBanner,
  PageHeader,
  Panel,
  ToolBadge,
} from "@/components/ui/primitives";
import {
  formatApiValue,
  formatDuration,
  formatInteger,
  formatTokens,
  formatUsdFromNanodollars,
  shortProjectName,
  sumTokens,
} from "@/lib/format";
import { useTheme } from "@/lib/theme";

function SubagentTreeItem({ node, depth = 0 }: { node: SessionTreeNode; depth?: number }) {
  const color = useCatalog().meta(node.tool).color;
  return (
    <div className="space-y-1.5">
      <div
        className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-3 py-2"
        style={{ marginLeft: Math.min(depth * 20, 60) }}
      >
        <div className="flex items-center gap-2">
          <span className="h-2 w-2 shrink-0 rounded-full" style={{ backgroundColor: color }} />
          <div>
            <div className="flex items-center gap-2">
              <span className="text-xs font-medium text-[var(--text-primary)]">{node.label}</span>
              {node.is_subagent && (
                <span className="rounded bg-indigo-500/15 px-1.5 py-0.5 font-mono text-[10px] text-indigo-400">
                  subagent
                </span>
              )}
            </div>
            <div className="font-mono text-[11px] text-[var(--text-muted)]">
              {node.session_id} · {node.model} · {formatInteger(node.event_count)} events
            </div>
          </div>
        </div>
        <div className="flex items-center gap-4 font-mono text-xs tabular-nums">
          <span className="text-[var(--text-secondary)]">
            {formatTokens(sumTokens(node.tokens))} tok
          </span>
          <span className="font-semibold text-[var(--text-primary)]">
            {formatApiValue(node.cost_nanodollars, node.unpriced_events, node.event_count)}
          </span>
        </div>
      </div>
      {node.children.map((child) => (
        <SubagentTreeItem key={child.session_id} node={child} depth={depth + 1} />
      ))}
    </div>
  );
}

export function SessionDetailPage() {
  const catalog = useCatalog();
  const { machineId = "", sessionId = "" } = useParams();
  const { theme } = useTheme();

  const [params] = useSearchParams();
  const { data, isLoading, error, refetch } = useSessionDetailQuery(
    machineId,
    sessionId,
    params.get("tool") || undefined,
  );

  const stepChartOption = useMemo<EChartsOption>(() => {
    const isDark = theme === "dark";
    const steps = data?.steps ?? [];
    const tokenBar = (name: string, color: string, counts: (number | bigint)[]) => ({
      name,
      type: "bar" as const,
      stack: "tokens",
      itemStyle: { color },
      data: counts.map(Number),
      tooltip: { valueFormatter: (_: unknown, index: number) => formatInteger(counts[index]) },
    });
    const outputTint = chartColor(
      data ? catalog.meta(data.session.tool, data.session.machine_id).color : "#818cf8",
      isDark,
      ["#64748b", "#3b82f6", "#d97706"],
    );
    const gridColor = isDark ? "rgba(255,255,255,0.06)" : "rgba(15,23,42,0.07)";
    const axisColor = isDark ? "#6b7280" : "#64748b";
    return {
      animationDuration: 300,
      tooltip: {
        trigger: "axis",
        renderMode: "richText",
        confine: true,
        axisPointer: { type: "shadow" },
        backgroundColor: isDark ? "#161920" : "#ffffff",
        borderColor: isDark ? "rgba(255,255,255,0.12)" : "rgba(15,23,42,0.12)",
        textStyle: {
          color: isDark ? "#f3f4f6" : "#0f172a",
          fontSize: 12,
          fontFamily: "JetBrains Mono Variable, JetBrains Mono, monospace",
        },
      },
      grid: { top: 20, right: 16, bottom: 26, left: 56 },
      xAxis: {
        type: "category",
        data: steps.map((_, idx) => `Step ${idx + 1}`),
        axisLine: { lineStyle: { color: gridColor } },
        axisLabel: {
          color: axisColor,
          fontSize: 11,
          fontFamily: "JetBrains Mono Variable, JetBrains Mono, monospace",
        },
      },
      yAxis: {
        type: "value",
        splitLine: { lineStyle: { color: gridColor } },
        axisLabel: {
          color: axisColor,
          fontSize: 11,
          fontFamily: "JetBrains Mono Variable, JetBrains Mono, monospace",
          formatter: (v: number) => formatTokens(Math.round(v)),
        },
      },
      series: [
        tokenBar(
          "Cache Read",
          "#64748b",
          steps.map((s) => s.tokens.cache_read_tokens),
        ),
        tokenBar(
          "Cache Write",
          "#d97706",
          steps.map(
            (s) => BigInt(s.tokens.cache_write_5m_tokens) + BigInt(s.tokens.cache_write_1h_tokens),
          ),
        ),
        tokenBar(
          "Input",
          "#3b82f6",
          steps.map((s) => s.tokens.input_tokens),
        ),
        tokenBar(
          "Output + Thinking",
          outputTint,
          steps.map((s) => BigInt(s.tokens.output_tokens) + BigInt(s.tokens.thinking_tokens)),
        ),
      ],
    };
  }, [data, theme, catalog]);

  if (error) {
    return (
      <div className="space-y-4">
        <Link
          to="/sessions"
          className="inline-flex items-center gap-1.5 text-xs text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
        >
          <ArrowLeft className="h-3.5 w-3.5" />
          Back to sessions
        </Link>
        <HubUnavailableBanner error={error as Error} onRetry={() => void refetch()} />
      </div>
    );
  }

  if (isLoading || !data) {
    return (
      <Panel className="p-8 text-center text-xs text-[var(--text-muted)]">
        Loading session waterfall…
      </Panel>
    );
  }

  const { session, tree, steps } = data;
  const totalDuration = Math.max(1, session.duration_ms);
  const toolColor = catalog.meta(session.tool, session.machine_id).color;

  return (
    <div className="space-y-5 [overflow-wrap:anywhere]">
      <div className="flex flex-wrap items-center gap-2 text-xs text-[var(--text-secondary)]">
        <Link
          to="/sessions"
          className="inline-flex items-center gap-1 hover:text-[var(--text-primary)]"
        >
          <ArrowLeft className="h-3.5 w-3.5" />
          Sessions
        </Link>
        <span>/</span>
        <span className="font-mono text-[var(--text-muted)]">{session.machine_hostname}</span>
        <span>/</span>
        <span className="font-mono text-[var(--text-primary)]">{session.session_id}</span>
      </div>

      <PageHeader
        title={session.session_id}
        subtitle={`${session.machine_hostname} · ${shortProjectName(session.project)} · ${session.model}`}
        actions={
          <div className="flex flex-wrap items-center gap-2">
            <ToolBadge tool={session.tool} machine={session.machine_id} />
            {session.has_traces && (
              <Link
                to={`/traces?machine=${encodeURIComponent(session.machine_id)}&session=${encodeURIComponent(session.session_id)}&tool=${session.tool}`}
              >
                <Button variant="secondary" size="sm">
                  <FileSearch className="h-3.5 w-3.5" />
                  Inspect Transcript
                </Button>
              </Link>
            )}
          </div>
        }
      />

      <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
        <Panel className="p-3.5">
          <div className="text-[11px] text-[var(--text-secondary)]">Estimated API value</div>
          <div className="mt-1 font-mono text-base font-semibold tabular-nums sm:text-xl">
            {formatApiValue(session.cost_nanodollars, session.unpriced_events, session.event_count)}
          </div>
        </Panel>
        <Panel className="p-3.5">
          <div className="text-[11px] text-[var(--text-secondary)]">Total Tokens</div>
          <div className="mt-1 font-mono text-xl font-semibold tabular-nums">
            {formatTokens(session.total_tokens)}
          </div>
        </Panel>
        <Panel className="p-3.5">
          <div className="text-[11px] text-[var(--text-secondary)]">Duration</div>
          <div className="mt-1 font-mono text-xl font-semibold tabular-nums">
            {formatDuration(session.duration_ms)}
          </div>
        </Panel>
        <Panel className="p-3.5">
          <div className="text-[11px] text-[var(--text-secondary)]">Subagents</div>
          <div className="mt-1 font-mono text-xl font-semibold tabular-nums">
            {session.subagent_count}
          </div>
        </Panel>
      </div>

      <Panel className="p-4">
        <div className="mb-3 flex items-center gap-2">
          <GitBranch className="h-4 w-4 text-[var(--text-muted)]" />
          <h2 className="text-sm font-semibold">Parent & Subagent Tree</h2>
        </div>
        <SubagentTreeItem node={tree} />
      </Panel>

      <Panel className="p-4">
        <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Layers className="h-4 w-4 text-[var(--text-muted)]" />
            <h2 className="text-sm font-semibold">Step Execution Waterfall</h2>
          </div>
          <span className="font-mono text-[11px] text-[var(--text-muted)] tabular-nums">
            {steps.length} steps · {formatDuration(totalDuration)} total
          </span>
        </div>

        <div className="space-y-2">
          {steps.map((step, index) => {
            const leftPct = Math.min(92, (step.offset_ms / totalDuration) * 100);
            const widthPct = Math.max(
              4,
              Math.min(100 - leftPct, (step.duration_ms / totalDuration) * 100),
            );
            return (
              <div
                key={step.event_id}
                className="grid grid-cols-12 items-center gap-3 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-canvas)] px-3 py-2 text-xs"
              >
                <div className="col-span-12 md:col-span-4">
                  <div className="flex items-center gap-2">
                    <span className="font-mono text-[11px] text-[var(--text-muted)] tabular-nums">
                      {String(index + 1).padStart(2, "0")}
                    </span>
                    <span className="truncate font-medium text-[var(--text-primary)]">
                      {step.label}
                    </span>
                    {step.is_subagent && (
                      <span className="max-w-1/2 truncate rounded bg-indigo-500/15 px-1.5 py-0.5 font-mono text-[10px] text-indigo-400">
                        {step.subagent_id ?? "subagent"}
                      </span>
                    )}
                  </div>
                  <div className="mt-0.5 font-mono text-[10px] text-[var(--text-muted)]">
                    {step.model} · +{formatDuration(step.offset_ms)}
                    {step.estimated_using && " · Estimated using " + step.estimated_using}
                  </div>
                  <div className="mt-0.5 text-[11px] text-[var(--text-secondary)]">
                    Provider {step.provider ?? "unknown"} · Billing account{" "}
                    {step.billing_account ?? "unassigned"}
                  </div>
                </div>

                <div className="col-span-8 md:col-span-5">
                  <div className="relative h-4 w-full rounded bg-[var(--bg-elevated)]">
                    <div
                      className="absolute top-0.5 bottom-0.5 rounded"
                      style={{
                        left: `${leftPct}%`,
                        width: `${widthPct}%`,
                        backgroundColor: step.is_subagent ? "#818CF8" : toolColor,
                        opacity: 0.85,
                      }}
                    />
                  </div>
                </div>

                <div className="col-span-4 text-right font-mono text-[11px] tabular-nums md:col-span-3">
                  <div className="font-medium text-[var(--text-primary)]">
                    {step.priced ? formatUsdFromNanodollars(step.cost_nanodollars) : "Unavailable"}
                  </div>
                  <div className="text-[10px] text-[var(--text-muted)]">
                    {formatTokens(sumTokens(step.tokens))} tok · {formatDuration(step.duration_ms)}
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      </Panel>

      <Panel className="p-4">
        <h2 className="mb-2 text-sm font-semibold">Per-Step Token Composition</h2>
        <EChart option={stepChartOption} height={220} />
      </Panel>
    </div>
  );
}

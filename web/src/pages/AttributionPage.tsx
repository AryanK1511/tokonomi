import { useMemo, useState } from "react";
import {
  createColumnHelper,
  flexRender,
  getCoreRowModel,
  getFilteredRowModel,
  getSortedRowModel,
  type SortingState,
  useReactTable,
} from "@tanstack/react-table";
import type { EChartsOption } from "echarts";
import { ArrowUpDown, Search } from "lucide-react";
import {
  type AttributionGroupBy,
  type AttributionRow,
  useAttributionQuery,
} from "@/api/hub/attribution";
import {
  attributionBars,
  attributionLimit,
  chartAmount,
  toolSeries,
} from "@/components/charts/tool-series";
import { useCatalog } from "@/components/integrations/Catalog";
import { ToolFilter } from "@/components/integrations/ToolFilter";
import { EChart } from "@/components/charts/EChart";
import {
  HubUnavailableBanner,
  Input,
  PageHeader,
  Panel,
  ToolBadge,
} from "@/components/ui/primitives";
import { formatInteger, formatPercentFromBps, formatTokens, formatApiValue } from "@/lib/format";
import { useTheme } from "@/lib/theme";
import { cn } from "@/lib/utils";

const GROUP_OPTIONS: Array<{ id: AttributionGroupBy; label: string }> = [
  { id: "machine", label: "Machine" },
  { id: "project", label: "Project" },
  { id: "tool", label: "Tool" },
  { id: "provider", label: "Provider" },
  { id: "account", label: "Billing account" },
  { id: "model", label: "Model" },
  { id: "subagent", label: "Subagent" },
  { id: "day", label: "Day" },
];

const columnHelper = createColumnHelper<AttributionRow>();

export function AttributionPage() {
  const [groupBy, setGroupBy] = useState<AttributionGroupBy>("project");
  const [range, setRange] = useState("30d");
  const [expanded, setExpanded] = useState(false);
  const [globalFilter, setGlobalFilter] = useState("");
  const [sorting, setSorting] = useState<SortingState>([{ id: "cost_nanodollars", desc: true }]);
  const { theme } = useTheme();
  const catalog = useCatalog();
  const [tools, setTools] = useState<string[]>([]);

  const { data, isLoading, error, refetch } = useAttributionQuery(groupBy, range, tools);

  const rows = useMemo(
    () =>
      (data?.rows ?? []).map((row) => {
        if (groupBy === "tool" && row.tool) return { ...row, label: catalog.meta(row.tool).label };
        if (groupBy === "provider") {
          const provider = catalog.providers.find((integration) => integration.id === row.key);
          if (provider) return { ...row, label: provider.name };
        }
        return row;
      }),
    [data, groupBy, catalog],
  );

  const columns = useMemo(
    () => [
      columnHelper.accessor("label", {
        header: () => <span>{groupBy.charAt(0).toUpperCase() + groupBy.slice(1)}</span>,
        cell: (info) => {
          const row = info.row.original;
          return (
            <div className="flex items-center gap-2">
              {row.tool && <ToolBadge tool={row.tool} compact />}
              <span className="font-mono text-xs text-[var(--text-primary)]">
                {info.getValue()}
              </span>
            </div>
          );
        },
      }),
      columnHelper.accessor("cost_nanodollars", {
        header: "API Value",
        cell: (info) => (
          <span className="font-mono font-medium tabular-nums">
            {formatApiValue(
              info.getValue(),
              info.row.original.unpriced_events,
              info.row.original.event_count,
            )}
          </span>
        ),
      }),
      columnHelper.accessor("share_bps", {
        header: "Share",
        cell: (info) => (
          <div className="flex items-center gap-2 font-mono tabular-nums">
            <div className="h-1.5 w-14 overflow-hidden rounded-full bg-[var(--bg-elevated)]">
              <div
                className="h-full rounded-full bg-[var(--text-primary)]/70"
                style={{ width: `${Math.min(100, info.getValue() / 100)}%` }}
              />
            </div>
            <span className="text-[var(--text-secondary)]">
              {formatPercentFromBps(info.getValue())}
            </span>
          </div>
        ),
      }),
      columnHelper.accessor("total_tokens", {
        header: "Total Tokens",
        cell: (info) => (
          <span className="font-mono tabular-nums">{formatTokens(info.getValue())}</span>
        ),
      }),
      columnHelper.accessor((row) => row.tokens.input_tokens, {
        id: "input_tokens",
        header: "Input",
        cell: (info) => (
          <span className="font-mono text-[var(--text-secondary)] tabular-nums">
            {formatTokens(info.getValue())}
          </span>
        ),
      }),
      columnHelper.accessor((row) => row.tokens.cache_read_tokens, {
        id: "cache_read_tokens",
        header: "Cache Read",
        cell: (info) => (
          <span className="font-mono text-[var(--text-secondary)] tabular-nums">
            {formatTokens(info.getValue())}
          </span>
        ),
      }),
      columnHelper.accessor(
        (row) => BigInt(row.tokens.output_tokens) + BigInt(row.tokens.thinking_tokens),
        {
          id: "output_thinking",
          header: "Out + Think",
          cell: (info) => (
            <span className="font-mono text-[var(--text-secondary)] tabular-nums">
              {formatTokens(info.getValue())}
            </span>
          ),
        },
      ),
      columnHelper.accessor("event_count", {
        header: "Events",
        cell: (info) => (
          <span className="font-mono text-[var(--text-secondary)] tabular-nums">
            {formatInteger(info.getValue())}
          </span>
        ),
      }),
      columnHelper.accessor("session_count", {
        header: "Sessions",
        cell: (info) => (
          <span className="font-mono text-[var(--text-secondary)] tabular-nums">
            {formatInteger(info.getValue())}
          </span>
        ),
      }),
    ],
    [groupBy],
  );

  const table = useReactTable({
    data: rows,
    columns,
    state: { sorting, globalFilter },
    onSortingChange: setSorting,
    onGlobalFilterChange: setGlobalFilter,
    getCoreRowModel: getCoreRowModel(),
    getSortedRowModel: getSortedRowModel(),
    getFilteredRowModel: getFilteredRowModel(),
  });

  const chartOption = useMemo<EChartsOption>(() => {
    const isDark = theme === "dark";
    const chartRows = attributionBars(rows, expanded);
    const categories = chartRows.map((r) => r.label);
    const gridColor = isDark ? "rgba(255,255,255,0.06)" : "rgba(15,23,42,0.07)";
    const axisColor = isDark ? "#6b7280" : "#64748b";
    const tooltipBg = isDark ? "#161920" : "#ffffff";
    const tooltipBorder = isDark ? "rgba(255,255,255,0.12)" : "rgba(15,23,42,0.12)";
    const textColor = isDark ? "#f3f4f6" : "#0f172a";

    return {
      animationDuration: 300,
      tooltip: {
        trigger: "axis",
        renderMode: "richText",
        confine: true,
        axisPointer: { type: "shadow" },
        backgroundColor: tooltipBg,
        borderColor: tooltipBorder,
        borderWidth: 1,
        textStyle: {
          color: textColor,
          fontSize: 12,
          fontFamily: "JetBrains Mono Variable, JetBrains Mono, monospace",
        },
        valueFormatter: chartAmount,
      },
      legend: {
        type: "scroll",
        left: 0,
        top: 0,
        right: 0,
        icon: "roundRect",
        itemWidth: 10,
        itemHeight: 8,
        textStyle: { color: axisColor, fontSize: 11 },
      },
      grid: { top: 32, right: 22, bottom: 28, left: 52 },
      xAxis: {
        type: "category",
        data: categories,
        axisLine: { lineStyle: { color: gridColor } },
        axisTick: { show: false },
        axisLabel: {
          color: axisColor,
          fontSize: 11,
          fontFamily: "JetBrains Mono Variable, JetBrains Mono, monospace",
          interval: "auto",
          hideOverlap: true,
          width: 78,
          overflow: "truncate",
          formatter: (label: string) =>
            groupBy === "project" ? (label.split("/").filter(Boolean).at(-1) ?? label) : label,
        },
      },
      yAxis: {
        type: "value",
        splitLine: { lineStyle: { color: gridColor } },
        axisLabel: {
          color: axisColor,
          fontSize: 11,
          fontFamily: "JetBrains Mono Variable, JetBrains Mono, monospace",
          formatter: (v: number) => `$${v}`,
        },
      },
      series: toolSeries(chartRows, catalog, isDark).map((item, index) => ({
        ...item,
        type: "bar" as const,
        stack: "cost",
        barMaxWidth: 36,
        itemStyle: {
          ...item.itemStyle,
          borderWidth: 0.75,
          borderColor: tooltipBg,
          opacity: index % 2 ? 0.9 : 1,
        },
      })),
    };
  }, [rows, expanded, groupBy, theme, catalog]);

  if (error) {
    return (
      <div>
        <PageHeader
          title="Attribution"
          subtitle="Measured tokens and estimated API-equivalent value by source, provider and payer"
        />
        <HubUnavailableBanner error={error as Error} onRetry={() => void refetch()} />
      </div>
    );
  }

  return (
    <div className="space-y-5">
      <PageHeader
        title="Attribution"
        subtitle="Measured tokens and estimated API-equivalent value by source, provider and payer"
        actions={
          <div className="inline-flex items-center rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-panel)] p-0.5">
            {["24h", "7d", "30d"].map((r) => (
              <button
                key={r}
                type="button"
                onClick={() => setRange(r)}
                className={cn(
                  "rounded-md px-2.5 py-1 font-mono text-xs font-medium cursor-pointer",
                  range === r
                    ? "bg-[var(--bg-elevated)] text-[var(--text-primary)]"
                    : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]",
                )}
              >
                {r}
              </button>
            ))}
          </div>
        }
      />

      <div className="flex flex-wrap items-center justify-between gap-3">
        <ToolFilter selected={tools} onChange={setTools} />
        <div
          role="tablist"
          aria-label="Attribution grouping"
          className="inline-flex flex-wrap items-center gap-0.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-panel)] p-0.5"
        >
          {GROUP_OPTIONS.map((opt) => (
            <button
              key={opt.id}
              type="button"
              role="tab"
              aria-selected={groupBy === opt.id}
              onClick={() => setGroupBy(opt.id)}
              className={cn(
                "rounded-md px-3 py-1.5 text-xs font-medium transition-colors cursor-pointer",
                groupBy === opt.id
                  ? "bg-[var(--bg-elevated)] text-[var(--text-primary)]"
                  : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]",
              )}
            >
              {opt.label}
            </button>
          ))}
        </div>

        <div className="relative w-64">
          <Search className="pointer-events-none absolute top-2 left-2.5 h-3.5 w-3.5 text-[var(--text-muted)]" />
          <Input
            value={globalFilter}
            onChange={(e) => setGlobalFilter(e.target.value)}
            placeholder={`Filter ${groupBy}s…`}
            className="pl-8"
          />
        </div>
      </div>

      <Panel className="p-4">
        <div className="mb-2 flex flex-wrap items-center justify-between gap-1">
          <h2 className="text-sm font-semibold">
            API value by {GROUP_OPTIONS.find((o) => o.id === groupBy)?.label}
          </h2>
          {data && (
            <div className="font-mono text-xs text-[var(--text-secondary)] tabular-nums">
              Total{" "}
              {formatApiValue(
                data.total_cost_nanodollars,
                data.rows.reduce((sum, row) => sum + row.unpriced_events, 0),
                data.rows.reduce((sum, row) => sum + row.event_count, 0),
              )}{" "}
              · {formatTokens(data.total_tokens)} tokens
            </div>
          )}
        </div>
        <EChart option={chartOption} height={260} />
        {rows.length > attributionLimit && (
          <button
            className="mt-2 cursor-pointer text-xs font-medium underline underline-offset-4"
            aria-expanded={expanded}
            onClick={() => setExpanded((value) => !value)}
          >
            {expanded
              ? "Collapse chart"
              : "Expand Other · Show all " + formatInteger(rows.length) + " groups"}
          </button>
        )}
      </Panel>

      <Panel className="overflow-hidden">
        <div className="overflow-x-auto">
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              {table.getHeaderGroups().map((hg) => (
                <tr
                  key={hg.id}
                  className="border-b border-[var(--border-hairline)] bg-[var(--bg-elevated)]/60 text-[11px] font-medium text-[var(--text-secondary)]"
                >
                  {hg.headers.map((header) => (
                    <th key={header.id} className="px-3.5 py-2.5">
                      <button
                        type="button"
                        onClick={header.column.getToggleSortingHandler()}
                        className="inline-flex items-center gap-1 hover:text-[var(--text-primary)] cursor-pointer"
                      >
                        {flexRender(header.column.columnDef.header, header.getContext())}
                        <ArrowUpDown className="h-3 w-3 opacity-50" />
                      </button>
                    </th>
                  ))}
                </tr>
              ))}
            </thead>
            <tbody>
              {isLoading ? (
                <tr>
                  <td
                    colSpan={columns.length}
                    className="px-4 py-8 text-center text-[var(--text-muted)]"
                  >
                    Loading attribution breakdown…
                  </td>
                </tr>
              ) : table.getRowModel().rows.length === 0 ? (
                <tr>
                  <td
                    colSpan={columns.length}
                    className="px-4 py-8 text-center text-[var(--text-muted)]"
                  >
                    No matching attribution rows.
                  </td>
                </tr>
              ) : (
                table.getRowModel().rows.map((row) => (
                  <tr
                    key={row.id}
                    className="border-b border-[var(--border-hairline)] last:border-b-0 hover:bg-[var(--bg-elevated)]/50"
                  >
                    {row.getVisibleCells().map((cell) => (
                      <td key={cell.id} className="px-3.5 py-2.5 whitespace-nowrap">
                        {flexRender(cell.column.columnDef.cell, cell.getContext())}
                      </td>
                    ))}
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </div>
      </Panel>
    </div>
  );
}

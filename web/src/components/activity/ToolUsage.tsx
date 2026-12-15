import type { OverviewResponse } from "@/api/hub/overview";
import { IntegrationIcon, useCatalog } from "@/components/integrations/Catalog";
import { Panel } from "@/components/ui/primitives";
import {
  formatApiValue,
  formatInteger,
  formatPercentFromBps,
  formatTokens,
  sumTokens,
} from "@/lib/format";

export function ToolUsage({ report }: { report: OverviewResponse }) {
  const catalog = useCatalog();
  const tools = report.by_tool
    .filter((item) => item.event_count > 0)
    .map((item) => ({ item, tokens: BigInt(sumTokens(item.tokens)) }))
    .sort((a, b) => Number(b.tokens - a.tokens));
  if (!tools.length) return null;
  const total = tools.reduce((sum, row) => sum + row.tokens, 0n);

  return (
    <section className="overview-group" aria-labelledby="usage-by-tool">
      <h2 id="usage-by-tool">Usage by tool</h2>
      <ul className="tool-usage">
        {tools.map(({ item, tokens }) => {
          const { label, color } = catalog.meta(item.tool);
          const share = total ? Number((tokens * 10_000n + total / 2n) / total) : 0;
          const counts = [
            ["Total tokens", tokens],
            ["Cache reads", item.tokens.cache_read_tokens],
            ["Thinking", item.tokens.thinking_tokens],
          ] as const;
          return (
            <li key={item.tool}>
              <Panel className="flex h-full flex-col p-4">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <h3 className="flex min-w-0 items-center gap-2 text-sm font-medium">
                    <IntegrationIcon id={item.tool} className="size-6" />
                    {label}
                  </h3>
                  <span className="caption">
                    {formatInteger(item.session_count)}{" "}
                    {item.session_count === 1 ? "session" : "sessions"}
                  </span>
                </div>
                <p className="caption mt-auto pt-4">API-equivalent value</p>
                <div className="flex flex-wrap items-baseline justify-between gap-x-2">
                  <p className="font-mono text-lg font-medium">
                    {formatApiValue(item.cost_nanodollars, item.unpriced_events, item.event_count)}
                  </p>
                  {total > 0n && (
                    <span className="caption ml-auto">{formatPercentFromBps(share)} of tokens</span>
                  )}
                </div>
                <div className="tool-share" aria-hidden="true">
                  <div style={{ width: share / 100 + "%", backgroundColor: color }} />
                </div>
                <dl className="grid grid-cols-3 gap-2">
                  {counts.map(([name, count]) => (
                    <div key={name}>
                      <dt className="caption">{name}</dt>
                      <dd className="font-mono text-sm" title={formatInteger(count)}>
                        {formatTokens(count)}
                      </dd>
                    </div>
                  ))}
                </dl>
              </Panel>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

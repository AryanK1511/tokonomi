import { useState } from "react";
import { Link } from "react-router-dom";
import type { SessionStep, SessionSummary, SessionTreeNode } from "@/api/hub/sessions";
import { Button } from "@/components/ui/primitives";
import { useActivity } from "@/lib/activity";
import { formatMoney } from "@/lib/amounts";
import {
  formatApiValue,
  formatInteger,
  formatTokens,
  formatUsdFromNanodollars,
  sumTokens,
} from "@/lib/format";
import { formatTimestamp } from "@/lib/time";
import { detailUrl, type SessionLocation } from "./navigation";

export function Subagents({
  session,
  tree,
  returnTo,
}: {
  session: SessionSummary;
  tree: SessionTreeNode;
  returnTo: SessionLocation["returnTo"];
}) {
  const { params } = useActivity();
  function children(node: SessionTreeNode) {
    return (
      <ul className="ml-1 divide-y border-l pl-3">
        {node.children.map((child) => (
          <li key={child.session_id} className="py-2 [overflow-wrap:anywhere]">
            <Link
              to={detailUrl(params, session, child.session_id)}
              state={{ returnTo }}
              className="text-[13px] font-medium underline-offset-4 hover:underline"
            >
              {child.label}
            </Link>
            <p className="mt-1 font-mono text-xs text-[var(--text-secondary)]">
              {formatInteger(sumTokens(child.tokens))} tokens ·{" "}
              {formatApiValue(child.cost_nanodollars, child.unpriced_events, child.event_count)}{" "}
              API-equivalent
            </p>
            {child.children.length > 0 && children(child)}
          </li>
        ))}
      </ul>
    );
  }
  return (
    <details className="border-b pb-3">
      <summary className="cursor-pointer text-sm font-medium">
        {formatInteger(session.subagent_count)} {session.subagent_count === 1 ? "subagent" : "subagents"}
      </summary>
      {children(tree)}
    </details>
  );
}

const page = 40;

export function ActivityTimeline({ steps, zone }: { steps: SessionStep[]; zone: string }) {
  const [limit, setLimit] = useState(page);
  const peak = steps.reduce((max, step) => {
    const count = BigInt(sumTokens(step.tokens));
    return count > max ? count : max;
  }, 1n);
  return (
    <section aria-label="Activity timeline">
      <h2 className="text-lg font-semibold">Activity timeline</h2>
      {steps.length === 0 ? (
        <p className="py-3 text-sm text-[var(--text-secondary)]">No activity recorded.</p>
      ) : (
        <>
          <p className="my-2 text-xs text-[var(--text-secondary)]">
            Tokens and API-equivalent value per event
            {steps.some((s) => s.is_subagent) && ", including subagents"}
          </p>
          <ol className="max-h-[64dvh] divide-y overflow-y-auto border-y">
            {steps.slice(0, limit).map((step) => {
              const total = sumTokens(step.tokens);
              const width = Number((BigInt(total) * 10_000n) / peak) / 100;
              return (
                <li key={step.event_id}>
                  <details>
                    <summary className="cursor-pointer px-2 py-3 text-xs hover:bg-[var(--bg-elevated)]">
                      <time dateTime={step.timestamp} className="font-mono text-[var(--text-secondary)]">
                        {formatTimestamp(step.timestamp, zone)}
                      </time>
                      <span className="mt-1 flex items-baseline gap-3 font-mono tabular-nums">
                        <span className="truncate" title={step.label}>
                          {step.label}
                        </span>
                        <span className="ml-auto">{formatTokens(total)}</span>
                        <span>
                          {step.priced ? formatUsdFromNanodollars(step.cost_nanodollars) : "Unavailable"}
                        </span>
                      </span>
                      <span aria-hidden className="mt-2 block h-1 bg-[var(--bg-subtle)]">
                        <span
                          className="block h-full bg-[var(--accent,#DA7856)]"
                          style={{ width: width + "%" }}
                        />
                      </span>
                    </summary>
                    <EventBreakdown step={step} />
                  </details>
                </li>
              );
            })}
          </ol>
          {limit < steps.length && (
            <Button className="mt-2" onClick={() => setLimit(limit + page)}>
              Show more events
            </Button>
          )}
        </>
      )}
    </section>
  );
}

function EventBreakdown({ step }: { step: SessionStep }) {
  const value = step.priced ? formatUsdFromNanodollars(step.cost_nanodollars) : "Missing rate";
  const billing =
    step.billing_method === "subscription"
      ? "Subscription · " + (step.subscription_id || "Unassigned")
      : step.billing_method === "api"
        ? "API"
        : "Unknown billing";
  const tokens = step.tokens;
  const rows = [
    ["Session", step.session_id],
    ["Model", step.model],
    ["Provider", step.provider ?? "Unknown"],
    ["Billing", billing],
    ["Plan", step.plan],
    ["Actual spend", formatMoney(step.actual_spend_nanodollars)],
    [
      "Estimated API spend",
      step.billing_method === "api" && step.actual_spend_nanodollars == null ? value : null,
    ],
    ["API-equivalent value", value],
    ["Estimated using", step.estimated_using],
    ["Input", formatInteger(tokens.input_tokens)],
    ["Output", formatInteger(tokens.output_tokens)],
    ["Thinking", formatInteger(tokens.thinking_tokens)],
    ["Cache reads", formatInteger(tokens.cache_read_tokens)],
    ["Cache writes (5m)", formatInteger(tokens.cache_write_5m_tokens)],
    ["Cache writes (1h)", formatInteger(tokens.cache_write_1h_tokens)],
  ];
  return (
    <dl className="space-y-1 bg-[var(--bg-elevated)] p-3 text-xs">
      {rows.map(
        ([label, amount]) =>
          amount != null && (
            <div key={label} className="flex items-baseline justify-between gap-4">
              <dt className="shrink-0 text-[var(--text-secondary)]">{label}</dt>
              <dd className="text-right font-mono [overflow-wrap:anywhere]">{amount}</dd>
            </div>
          ),
      )}
    </dl>
  );
}

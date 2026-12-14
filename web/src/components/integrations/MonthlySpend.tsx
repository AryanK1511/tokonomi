import { useState } from "react";
import { Link } from "react-router-dom";
import { ArrowUpRight } from "lucide-react";
import {
  type BillingResponse,
  type Payer,
  type PayerTotals,
  useBillingQuery,
} from "@/api/hub/billing";
import { Panel } from "@/components/ui/primitives";
import { formatInteger, formatRoi } from "@/lib/format";
import { formatMoney } from "@/lib/amounts";

export function CostFigures({
  totals,
  compact = false,
}: {
  totals: PayerTotals;
  compact?: boolean;
}) {
  const metrics = [
    ["Effective Cost", formatMoney(totals.effective_cost_nanodollars), "Monthly cost for ROI"],
    ["Actual Spend", formatMoney(totals.actual_spend_nanodollars), "Payments and top-ups"],
    ["API-Equivalent Value", formatMoney(totals.api_value_nanodollars), "Estimated at API rates"],
    [
      "ROI",
      totals.roi_bps === null ? "Unavailable" : formatRoi(totals.roi_bps),
      "API value ÷ effective cost",
    ],
  ];
  return (
    <dl className="grid min-w-0 grid-cols-2 gap-3 lg:grid-cols-4">
      {metrics.map(([title, value, detail]) => (
        <div key={title} className="min-w-0">
          <dt className="text-[11px] font-medium text-[var(--text-secondary)]">{title}</dt>
          <dd
            className={
              "mt-1 break-words font-mono font-semibold tracking-tight tabular-nums " +
              (value === "Unavailable"
                ? "text-sm text-[var(--text-muted)]"
                : compact
                  ? "text-base"
                  : "text-xl")
            }
          >
            {value}
          </dd>
          {!compact && <dd className="mt-0.5 text-[11px] text-[var(--text-muted)]">{detail}</dd>}
        </div>
      ))}
    </dl>
  );
}

export function MonthlySpend({ data, overview }: { data: BillingResponse; overview?: boolean }) {
  const [payer, setPayer] = useState<Payer>("personal");
  const totals = data[payer];
  const hasAccounts = data.accounts.some((account) => account.payer === payer);
  return (
    <Panel className="space-y-3 p-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap items-baseline gap-2">
          <h2 className="text-sm font-semibold">Monthly spending</h2>
          <span className="font-mono text-[11px] text-[var(--text-muted)]">{data.month} UTC</span>
        </div>
        <div className="flex items-center gap-3">
          <div className="inline-flex rounded-md bg-[var(--bg-elevated)] p-0.5">
            {(["personal", "employer"] as const).map((id) => (
              <button
                type="button"
                key={id}
                aria-pressed={payer === id}
                onClick={() => setPayer(id)}
                className="cursor-pointer rounded px-2.5 py-1 text-xs capitalize text-[var(--text-secondary)] aria-pressed:bg-[var(--bg-panel)] aria-pressed:text-[var(--text-primary)] aria-pressed:shadow-xs"
              >
                {id === "personal" ? "Personal" : "Employer"}
              </button>
            ))}
          </div>
          {overview && (
            <Link
              to="/integrations?tab=accounts"
              className="inline-flex items-center gap-1 text-xs hover:underline"
            >
              Accounts <ArrowUpRight size={13} />
            </Link>
          )}
        </div>
      </div>
      {hasAccounts ? (
        <>
          <CostFigures totals={totals} />
          <p className="border-t pt-2 text-[11px] text-[var(--text-secondary)]">
            {formatInteger(totals.tokens)} measured tokens assigned to {payer} accounts.
            {totals.unpriced_events > 0 &&
              " Missing rates for " + formatInteger(totals.unpriced_events) + " events."}{" "}
            {formatInteger(data.unassigned_tokens)} unassigned tokens excluded from ROI.
          </p>
        </>
      ) : (
        <p className="text-xs text-[var(--text-secondary)]">
          Effective Cost and Actual Spend are unavailable until you add a {payer} account. Assign
          usage to calculate ROI.
        </p>
      )}
    </Panel>
  );
}

export function OverviewSpending() {
  const { data, error } = useBillingQuery();
  if (error)
    return (
      <p role="alert" className="text-xs text-[var(--status-warn)]">
        Monthly billing is unavailable.
      </p>
    );
  return data ? <MonthlySpend data={data} overview /> : null;
}

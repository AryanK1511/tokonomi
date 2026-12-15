import { ChevronLeft, ChevronRight } from "lucide-react";
import { Link } from "react-router-dom";
import { useBillingQuery, type BillingTotals, type SubscriptionSummary } from "@/api/hub/billing";
import { useCatalog } from "@/components/integrations/Catalog";
import { Button, HubUnavailableBanner } from "@/components/ui/primitives";
import { useActivity } from "@/lib/activity";
import { formatMoney } from "@/lib/amounts";
import { formatInteger, formatRoi, formatTokens } from "@/lib/format";
import { plansForProvider } from "@/lib/plans";
import { browserTimeZone, localInput } from "@/lib/time";

function shift(month: string, steps: number) {
  const date = new Date(month + "-01T00:00:00Z");
  date.setUTCMonth(date.getUTCMonth() + steps);
  return date.toISOString().slice(0, 7);
}

function Subscription({ item }: { item: SubscriptionSummary }) {
  const catalog = useCatalog();
  const plan = plansForProvider(catalog.plans, item.provider).find((p) => p.id === item.plan);
  const provider = item.provider.replace(/^.|ai$/g, (c) => c.toUpperCase());
  return (
    <tr>
      <th scope="row">
        {provider} {plan?.name ?? item.plan}
        <span className="subscription-id">{item.id}</span>
        {!item.include_in_roi && <span className="excluded">Excluded</span>}
      </th>
      <Figures totals={item} />
    </tr>
  );
}

function Figures({ totals }: { totals: BillingTotals }) {
  return (
    <>
      <td data-label="Tokens" title={formatInteger(totals.tokens)}>
        {formatTokens(totals.tokens)}
      </td>
      <td data-label="Effective cost">{formatMoney(totals.effective_cost_nanodollars)}</td>
      <td data-label="API-equivalent value">
        {formatMoney(totals.api_value_nanodollars)}
        {totals.unpriced_events > 0 && (
          <span className="excluded">{formatInteger(totals.unpriced_events)} unpriced</span>
        )}
      </td>
      <td data-label="ROI">{totals.roi_bps == null ? "Unavailable" : formatRoi(totals.roi_bps)}</td>
    </>
  );
}

export function SubscriptionROI() {
  const { params, setParams, zone } = useActivity();
  const current = localInput(Date.now(), zone).slice(0, 7);
  const requested = params.get("month");
  const month =
    requested && /^\d{4}-(0[1-9]|1[0-2])$/.test(requested) && requested <= current
      ? requested
      : current;
  const { data, error, refetch } = useBillingQuery(month, browserTimeZone());

  function choose(value: string) {
    if (!value || value > current) return;
    const next = new URLSearchParams(params);
    if (value === current) next.delete("month");
    else next.set("month", value);
    setParams(next);
  }

  return (
    <section className="overview-group" aria-labelledby="roi">
      <div className="page-line">
        <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
          <h2 id="roi">Subscription ROI</h2>
          {data && (
            <span className="caption">
              {data.is_current_month ? "Month to date" : "Completed month"}
            </span>
          )}
        </div>
        <div className="month-picker">
          <Button
            size="icon"
            variant="ghost"
            aria-label="Previous month"
            onClick={() => choose(shift(month, -1))}
          >
            <ChevronLeft size={16} />
          </Button>
          <input
            type="month"
            aria-label="ROI month"
            value={month}
            max={current}
            onChange={(e) => choose(e.target.value)}
          />
          <Button
            size="icon"
            variant="ghost"
            aria-label="Next month"
            disabled={month === current}
            onClick={() => choose(shift(month, 1))}
          >
            <ChevronRight size={16} />
          </Button>
        </div>
      </div>
      {error ? (
        <HubUnavailableBanner error={error} onRetry={() => void refetch()} />
      ) : !data ? (
        <p role="status">Loading subscriptions…</p>
      ) : data.subscriptions.length === 0 ? (
        <p className="mt-4 text-[var(--text-secondary)]">
          <Link className="underline underline-offset-4" to="/settings?section=subscriptions">
            Add a subscription
          </Link>{" "}
          to compare your monthly fee with the API-equivalent value of your usage.
        </p>
      ) : (
        <>
          <table className="roi-table" aria-label="Monthly subscription costs">
            <thead>
              <tr>
                <th scope="col">Subscription</th>
                <th scope="col">Tokens</th>
                <th scope="col">Effective cost</th>
                <th scope="col">API-equivalent value</th>
                <th scope="col">ROI</th>
              </tr>
            </thead>
            <tbody>
              {data.subscriptions.map((item) => (
                <Subscription key={item.id} item={item} />
              ))}
            </tbody>
            <tfoot>
              <tr>
                <th scope="row">All included plans</th>
                <Figures totals={data.overall} />
              </tr>
            </tfoot>
          </table>
          <p className="caption mt-3">
            ROI divides API-equivalent value by the monthly fee. Activity filters don’t affect this
            calendar month.
          </p>
        </>
      )}
    </section>
  );
}

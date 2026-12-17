import type { OverviewResponse } from "@/api/hub/overview";
import { decimalAmount, formatMoney } from "@/lib/amounts";
import { formatInteger } from "@/lib/format";

const categories = [
  ["input_tokens", "Uncached input"],
  ["output_tokens", "Output"],
  ["thinking_tokens", "Thinking"],
  ["cache_read_tokens", "Cache reads"],
  ["cache_write_5m_tokens", "Cache writes · 5 min"],
  ["cache_write_1h_tokens", "Cache writes · 1 hour"],
] as const;

function priceDate(us: number) {
  return new Date(us / 1000).toISOString().slice(0, 10);
}

export function UsageBreakdown({ data, showRates }: { data: OverviewResponse; showRates: boolean }) {
  const pricing = showRates ? data.pricing : undefined;
  const title = pricing ? "Pricing breakdown" : "Token breakdown";
  return (
    <section id="usage-breakdown" aria-label={title} className="usage-breakdown">
      <div className="flex flex-wrap items-baseline justify-between gap-2">
        <h3 className="text-sm font-medium">{title}</h3>
        {pricing && (
          <p className="caption">
            Rates per million tokens{pricing.last_checked_at_us > 0 && " · Last checked " + priceDate(pricing.last_checked_at_us)}
          </p>
        )}
      </div>
      <div
        className="relative overflow-x-auto"
        role="group"
        aria-label={pricing ? "Model rates by token category" : "Tokens by category"}
        tabIndex={0}
      >
        <table>
          <thead>
            <tr>
              <th scope="col">Category</th>
              <th scope="col">Tokens</th>
              {pricing && <th scope="col">Known value</th>}
              {pricing?.rates.map((rate, index) => (
                <th scope="col" key={index}>
                  {rate.model}{rate.provider && " · " + rate.provider}
                  <span className="caption block">
                    {rate.source.replace("litellm", "LiteLLM")} · {rate.tier === "base" ? "Base" : "Over 200k"}
                  </span>
                  <span className="caption block">
                    {priceDate(rate.observed_at_us)}{rate.estimated && " · Estimated"}
                  </span>
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {categories.map(([key, label]) => {
              const amount = pricing?.components[key];
              const missing = pricing?.missing_tokens[key];
              return (
                <tr key={key}>
                  <th scope="row">{label}</th>
                  <td>{formatInteger(data.total_tokens[key])}</td>
                  {pricing && (
                    <td>
                      {amount == null ? "Unavailable" : formatMoney(String(amount))}
                      {!!missing && <span className="block text-[var(--status-warn)]">{formatInteger(missing)} unpriced</span>}
                    </td>
                  )}
                  {pricing?.rates.map((rate, index) => {
                    const value = rate.micro_per_mtok[key];
                    return <td key={index}>{value == null ? "—" : <>{ "$" + decimalAmount(String(value), 6) }<span className="sr-only"> per million</span></>}</td>;
                  })}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      {pricing && Object.entries(pricing.missing_by_model ?? {}).map(([model, counts]) => (
        <p className="caption mt-2" key={model}>
          Missing rates for {model} · {categories.filter(([key]) => counts[key]).map(([key, label]) =>
            formatInteger(counts[key]) + " " + label.toLowerCase()
          ).join(", ")}
        </p>
      ))}
    </section>
  );
}

import { useEffect, useRef, useState } from "react";
import { Link } from "react-router-dom";
import { useProgressQuery } from "@/api/hub/progress";
import { useCatalog } from "@/components/integrations/Catalog";
import { UsageBreakdown } from "@/components/activity/UsageBreakdown";
import { ChevronDown, Undo2, X } from "lucide-react";
import { useOverviewQuery, type BurnPoint, type OverviewResponse } from "@/api/hub/overview";
import { useSessionsQuery } from "@/api/hub/sessions";
import { scanning, useInitialScanQuery } from "@/api/hub/initial-scan";
import { InitialScan } from "@/components/activity/InitialScan";
import type { Measure } from "@/api/hub/types";
import { UsageChart } from "@/components/activity/UsageChart";
import { ToolUsage } from "@/components/activity/ToolUsage";
import { SessionRows } from "@/components/sessions/SessionRows";
import { Button, HubUnavailableBanner } from "@/components/ui/primitives";
import { clearBucket, useActivity } from "@/lib/activity";
import { formatMoney } from "@/lib/amounts";
import { formatApiValue, formatInteger, formatTokens, sumTokens } from "@/lib/format";
import { formatTimestamp } from "@/lib/time";
import "@/components/activity/overview.css";

function Metrics({ data }: { data: OverviewResponse }) {
  const [expanded, setExpanded] = useState<number>();
  const events = data.by_tool.reduce((n, t) => n + t.event_count, 0);
  const tokens = sumTokens(data.total_tokens);
  const status = data.pricing?.status;
  const api = status === "unavailable" ? "Unavailable" : status
    ? formatMoney(String(data.cost_nanodollars))
    : formatApiValue(data.cost_nanodollars, data.unpriced_events, events);
  const cards = [
    [
      "Tokens",
      formatTokens(tokens),
      formatInteger(data.session_count) + (data.session_count === 1 ? " session" : " sessions"),
    ],
    [
      "API-equivalent value",
      api.replace(" (partial)", ""),
      status === "partial" ? "Partial pricing" : data.unpriced_events
        ? data.unpriced_events === events
          ? "Missing model rates"
          : "Partial pricing"
        : "Estimated at model rates",
    ],
  ];
  if (data.actual_spend_nanodollars != null) {
    cards.push([
      "Reported charges",
      formatMoney(data.actual_spend_nanodollars),
      "Only charges recorded by tools",
    ]);
  }
  return (
    <>
      <dl className="metrics">
        {cards.map(([label, value, detail], i) => (
          <div key={label}>
            <dt>{label}</dt>
            <dd
              title={i === 0 ? formatInteger(tokens) : undefined}
              className={value === "Unavailable" ? "unavailable" : ""}
            >
              {value}
            </dd>
            <dd className="caption">
              {detail}
              {(i === 0 || (i === 1 && data.pricing)) && (
                <button
                  className="breakdown-toggle"
                  aria-label={i === 0 ? "Token breakdown" : "Pricing breakdown"}
                  aria-expanded={expanded === i}
                  aria-controls={expanded === i ? "usage-breakdown" : undefined}
                  onClick={() => setExpanded(expanded === i ? undefined : i)}
                >
                  Details <ChevronDown size={14} aria-hidden />
                </button>
              )}
            </dd>
          </div>
        ))}
      </dl>
      {expanded != null && <UsageBreakdown data={data} showRates={expanded === 1} />}
      <div className="price-notes">
        {data.unpriced_events > 0 && (
          <p>
            {formatInteger(data.unpriced_events)} {data.unpriced_events === 1 ? "event" : "events"}{" "}
            missing rates for {data.unpriced_models.join(", ")}.
          </p>
        )}
      </div>
    </>
  );
}

function Contributors({
  point,
  measure,
  clear,
}: {
  point: BurnPoint;
  measure: Measure;
  clear: () => void;
}) {
  const { filters, zone } = useActivity();
  const { data, error, refetch } = useSessionsQuery({
    ...filters,
    measure,
    bucket_start_us: point.start_us,
  });
  const stamp = (us: number) =>
    formatTimestamp(new Date(Math.floor(us / 1000)).toISOString(), zone);
  return (
    <section className="overview-group" aria-labelledby="contributors">
      <div className="page-line">
        <h2 id="contributors">Contributing sessions</h2>
        <Button onClick={clear}>
          <X size={14} aria-hidden />
          Clear selection
        </Button>
      </div>
      <p className="caption mt-2 mb-4" aria-live="polite">
        <time>{stamp(point.start_us)}</time> to <time>{stamp(point.end_us)}</time>
        {data && (
          <>
            {" "}
            · {measure === "tokens" ? "Tokens" : "API-equivalent value"} ·{" "}
            {measure === "tokens"
              ? formatInteger(point.total_tokens)
              : formatApiValue(point.total_nanodollars, point.unpriced_events, point.event_count)}
          </>
        )}
      </p>
      {error ? (
        <HubUnavailableBanner error={error} onRetry={() => void refetch()} />
      ) : !data ? (
        <p role="status">Loading contributors…</p>
      ) : data.sessions.length === 0 ? (
        <p>No sessions in this interval.</p>
      ) : (
        <SessionRows sessions={data.sessions} measure={measure} showShares />
      )}
    </section>
  );
}

type Window = Pick<BurnPoint, "start_us" | "end_us">;
const rangeKeys = ["range", "since_us", "until_us"];

export function OverviewPage() {
  const { filters, params, setParams, zone } = useActivity();
  const { data, error, refetch } = useOverviewQuery(filters);
  const { data: scan, isError: scanError } = useInitialScanQuery();
  const { data: progress } = useProgressQuery();
  const { local, tools } = useCatalog();
  const included = (selection: string | string[] | undefined, id: string) =>
    !selection || selection === "all" || (Array.isArray(selection) ? selection.includes(id) : selection === id);
  const selectedMachines = progress?.machines.filter(
    (machine) => machine.status === "online" && included(filters.machine_id, machine.machine_id),
  );
  const showLocal = !scanError && local && included(filters.machine_id, local);
  const importing = selectedMachines?.some((machine) =>
    Object.entries(machine.tools).some(([id, { usage }]) =>
      included(filters.tool, id) && usage.processed < usage.total,
    ),
  ) || Boolean(showLocal && !filters.tool && scanning(scan));
  const failed = tools.filter((tool) => included(filters.tool, tool.id) &&
    tool.machines.some((source) => source.status === "error" && source.allowed &&
      selectedMachines?.some((machine) => machine.machine_id === source.machine_id)),
  );
  const wasImporting = useRef(false);
  useEffect(() => {
    if (importing) {
      const timer = window.setInterval(() => void refetch({ cancelRefetch: false }), 2_000);
      wasImporting.current = true;
      return () => window.clearInterval(timer);
    }
    if (wasImporting.current) {
      wasImporting.current = false;
      void refetch();
    }
  }, [importing, refetch]);
  const [previous, setPrevious] = useState<URLSearchParams>();
  const measure = params.get("measure") === "cost" ? "cost" : "tokens";
  const selected = data?.burn_series.find(
    (p) => String(p.start_us) === params.get("bucket_start_us"),
  );
  const next = () => clearBucket(new URLSearchParams(params));

  function select(point: BurnPoint) {
    if (!data || data.since_us === null) return;
    const query = next();
    query.set("bucket_start_us", String(point.start_us));
    // Reuse the Hub's exact window and resolved interval, even for a rolling or all-time range.
    query.set("frozen_since_us", String(data.since_us));
    query.set("frozen_until_us", String(data.until_us));
    query.set("frozen_interval", data.interval);
    setParams(query);
  }

  function zoom(window?: Window) {
    const query = next();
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

  return (
    <>
      {scan && showLocal && <InitialScan scan={scan} />}
      {(importing || failed.length > 0) && (
        <p className="mb-4 text-sm text-[var(--text-secondary)]" role="status">
          {importing
            ? "Totals are partial while usage imports."
            : "Usage is incomplete. Some files could not be read for " + failed.map((t) => t.name).join(", ") + "."}
          {" "}<Link className="underline underline-offset-2" to={"/machines?" + params.toString()}>
            {importing ? "View progress" : "Check machines"}
          </Link>
        </p>
      )}
      {data && !error && <Metrics data={data} />}
      <section className="overview-group" aria-labelledby="usage">
        <div className="page-line">
          <div className="flex flex-wrap items-center gap-3">
            <h2 id="usage">Usage over time</h2>
            {previous && params.has("since_us") && (
              <Button size="sm" onClick={() => zoom()}>
                <Undo2 size={14} aria-hidden /> Undo zoom
              </Button>
            )}
          </div>
          <div className="measure" role="group" aria-label="Chart measure">
            {(["tokens", "cost"] as const).map((key) => (
              <button
                key={key}
                type="button"
                aria-pressed={measure === key}
                onClick={() => {
                  const query = new URLSearchParams(params);
                  query.set("measure", key);
                  setParams(query);
                }}
              >
                {key === "tokens" ? "Tokens" : "API-equivalent value"}
              </button>
            ))}
          </div>
        </div>
        {error ? (
          <HubUnavailableBanner error={error} onRetry={() => void refetch()} />
        ) : !data ? (
          <p role="status">Loading activity…</p>
        ) : data.burn_series.length > 0 ? (
          <UsageChart
            report={data}
            zone={zone}
            measure={measure}
            selected={selected}
            onSelect={select}
            onZoom={zoom}
          />
        ) : (
          <p role="status" className="empty-activity">
            {importing
              ? "Usage will appear here as matching files are imported."
              : "No activity in this range. Try a wider time range or fewer filters."}
          </p>
        )}
      </section>
      {!error && selected && (
        <Contributors point={selected} measure={measure} clear={() => setParams(next())} />
      )}
      {data && !error && <ToolUsage report={data} />}
    </>
  );
}

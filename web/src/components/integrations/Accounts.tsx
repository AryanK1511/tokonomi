import { useState } from "react";
import { Plus, Settings2 } from "lucide-react";
import { useBillingQuery, type AccountSummary, type Billing } from "@/api/hub/billing";
import { useConfigQuery } from "@/api/hub/config";
import { Button, HubUnavailableBanner, Input, Panel } from "@/components/ui/primitives";
import { formatInteger } from "@/lib/format";
import { IntegrationIcon, useCatalog } from "./Catalog";
import { CostFigures, MonthlySpend } from "./MonthlySpend";
import { AccountEditor, kinds } from "./AccountEditor";

function AccountReadings({
  account,
  historical,
  scope,
}: {
  account: AccountSummary;
  historical: boolean;
  scope?: string | null;
}) {
  const { connection } = account;
  const { providers } = useCatalog();
  const provider = providers.find((p) => p.id === account.provider);
  const authorized = connection && connection.status !== "disconnected";
  if (!provider && !connection)
    return <span className="text-[11px] text-[var(--text-muted)]">Manual tracking</span>;
  const status = historical ? "Historical observation" : (connection?.status ?? "Manual tracking");
  return (
    <div className="space-y-2 text-xs text-[var(--text-secondary)]">
      {(!historical || connection) && (
        <div className="flex flex-wrap items-center gap-2">
          <span className="rounded border bg-[var(--bg-elevated)] px-2 py-1 font-medium capitalize text-[var(--text-primary)]">
            {status}
          </span>
          {connection?.last_success_us != null && (
            <span>Last success {new Date(connection.last_success_us / 1000).toLocaleString()}</span>
          )}
          {!historical && connection?.status === "error" && (
            <span className="text-[var(--status-err)]">
              Refresh failed. Showing the last successful readings.
            </span>
          )}
        </div>
      )}
      {!!connection?.measurements.length && (
        <dl className="flex flex-wrap gap-2" aria-label="Provider measurements">
          {connection.measurements.map((m, i) => (
            <div key={i} className="rounded-md border bg-[var(--bg-canvas)] px-3 py-2 text-[11px]">
              <dt>
                {m.label}
                {m.month && " · " + m.month}
              </dt>
              <dd className="mt-1 font-mono text-sm font-semibold tabular-nums text-[var(--text-primary)]">
                {m.value} {m.unit}
              </dd>
              {m.reset_at && (
                <dd>
                  Resets <time dateTime={m.reset_at}>{new Date(m.reset_at).toLocaleString()}</time>
                </dd>
              )}
              {m.reset_interval && <dd>Resets {m.reset_interval}</dd>}
            </div>
          ))}
        </dl>
      )}
      {provider?.scope_label && !scope && !historical && (
        <p>To connect, add the {provider.scope_label} in the account editor.</p>
      )}
      {provider && (!provider.scope_label || scope) && !historical && (
        <details className="rounded-md border px-3 py-2">
          <summary className="cursor-pointer">
            {authorized ? "Manage local connection" : "Connect " + provider.name + " locally"}
          </summary>
          <div className="mt-2 space-y-2 leading-relaxed">
            <p>
              {provider.access}. Run this command on the machine with the account configuration.
              Enter the key at the hidden prompt.
            </p>
            <code className="block break-all rounded bg-[var(--bg-canvas)] px-2 py-1.5">
              tokonomi account connect {account.id}
            </code>
            <p>
              The running Agent refreshes this account at most hourly. Disconnecting preserves
              previous readings.
            </p>
            <code className="block break-all rounded bg-[var(--bg-canvas)] px-2 py-1.5">
              tokonomi account disconnect {account.id}
            </code>
          </div>
        </details>
      )}
    </div>
  );
}

function AccountCard({
  account,
  edit,
  settings,
  historical,
  month,
}: {
  account: AccountSummary;
  settings: Billing;
  edit: () => void;
  historical: boolean;
  month: string;
}) {
  const { byId } = useCatalog();
  const rules = settings.assignments.filter((r) => r.account === account.id);
  const reports = settings.reports.filter((r) => r.account === account.id && r.month === month);
  return (
    <article
      className="min-w-0 space-y-4 rounded-lg border bg-[var(--bg-panel)] p-4"
      aria-label={account.name}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-3">
          {account.provider && <IntegrationIcon id={account.provider} className="size-9" />}
          <div className="min-w-0">
            <h3 className="break-words text-sm font-semibold">{account.name}</h3>
            <p className="break-words text-[11px] text-[var(--text-secondary)]">
              <span className="capitalize">{account.payer}</span> · {kinds[account.kind]} ·{" "}
              {account.provider
                ? (byId.get(account.provider)?.name ?? account.provider)
                : "Provider unknown"}
            </p>
          </div>
        </div>
        <Button size="sm" aria-label={"Edit " + account.name} onClick={edit}>
          <Settings2 size={13} />
          Edit account
        </Button>
      </div>
      <CostFigures totals={account} compact />
      <div className="flex flex-wrap gap-x-4 gap-y-1 border-t pt-3 text-xs tabular-nums text-[var(--text-secondary)]">
        <span>{formatInteger(account.tokens)} measured tokens</span>
        <span>
          {rules.length} assignment {rules.length === 1 ? "rule" : "rules"}
        </span>
        {account.unpriced_events > 0 && (
          <span>{formatInteger(account.unpriced_events)} events without rates</span>
        )}
      </div>
      {reports.length > 0 && (
        <div className="space-y-1 text-xs text-[var(--text-secondary)]">
          <h4 className="font-medium text-[var(--text-primary)]">
            Provider reports · separate from measured usage
          </h4>
          {reports
            .filter((r) => !r.response_hash)
            .map((r) => (
              <div key={r.provider}>
                {r.provider} · {formatInteger(r.tokens)} reported tokens{" "}
                {r.definition === "other" && "· different or unknown buckets"}
              </div>
            ))}
          <p>
            {account.matched_responses} matched responses · {account.unmatched_responses} unmatched
            responses
          </p>
          {account.unattributed_tokens != null && (
            <p>{formatInteger(account.unattributed_tokens)} unattributed tokens</p>
          )}
          {account.discrepancy_tokens != null && (
            <p className="text-[var(--status-warn)]">
              Discrepancy · local usage exceeds the report by{" "}
              {formatInteger(account.discrepancy_tokens)} tokens
            </p>
          )}
        </div>
      )}
      <AccountReadings
        account={account}
        historical={historical}
        scope={settings.accounts.find((a) => a.id === account.id)?.scope_id}
      />
    </article>
  );
}

export function Accounts({
  initialProvider,
  clearProvider,
}: {
  initialProvider: string | null;
  clearProvider: () => void;
}) {
  const [month, setMonth] = useState("");
  const billing = useBillingQuery(month || undefined);
  const config = useConfigQuery();
  const [edit, setEdit] = useState<{ id?: string; provider?: string } | null>(() =>
    initialProvider ? { provider: initialProvider } : null,
  );
  const [notice, setNotice] = useState("");
  const currentMonth = new Date().toISOString().slice(0, 7);
  const data = billing.data;
  const close = () => {
    setEdit(null);
    if (initialProvider) clearProvider();
  };
  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <label className="flex items-center gap-2 text-xs text-[var(--text-secondary)]">
          Billing month
          <Input
            type="month"
            value={month || data?.month || currentMonth}
            onChange={(event) => setMonth(event.target.value)}
            className="w-40 font-mono"
          />
        </label>
        <Button
          variant="default"
          disabled={!config.data || !!config.data.error}
          onClick={() => {
            setNotice("");
            setEdit({});
          }}
        >
          <Plus size={14} />
          Add account
        </Button>
      </div>
      {billing.error && (
        <HubUnavailableBanner error={billing.error} onRetry={() => void billing.refetch()} />
      )}
      {config.error && (
        <HubUnavailableBanner error={config.error} onRetry={() => void config.refetch()} />
      )}
      {config.data?.error && (
        <p role="alert" className="text-xs text-[var(--status-warn)]">
          Fix the config error in Settings before editing accounts.
        </p>
      )}
      {notice && (
        <p role="status" className="text-xs text-[var(--status-ok)]">
          {notice}
        </p>
      )}
      {billing.isLoading && <div className="h-40 animate-pulse rounded-lg bg-[var(--bg-panel)]" />}
      {data && (
        <>
          <MonthlySpend data={data} />
          {data.accounts.length === 0 && (
            <Panel className="space-y-2 p-5">
              <h3 className="text-sm font-semibold">Track your first plan</h3>
              <p className="text-xs text-[var(--text-secondary)]">
                Enter a subscription, payment or free account. Assign usage from any machine without
                connecting a provider.
              </p>
            </Panel>
          )}
          {data.accounts.map((account) => (
            <AccountCard
              key={account.id}
              account={account}
              settings={data.settings}
              month={data.month}
              edit={() => {
                setNotice("");
                setEdit({ id: account.id });
              }}
              historical={data.month !== currentMonth}
            />
          ))}
        </>
      )}
      {edit && config.data && !config.data.error && (
        <AccountEditor
          {...edit}
          snapshot={config.data}
          month={month || data?.month || currentMonth}
          close={close}
          saved={(message) => {
            close();
            setNotice(message);
          }}
        />
      )}
    </div>
  );
}

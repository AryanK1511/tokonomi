import { useState, type FormEvent, type ReactNode } from "react";
import { Plus, Trash2 } from "lucide-react";
import type {
  Assignment,
  Billing,
  BillingAccount,
  BillingKind,
  ChargeKind,
  Payer,
  UsageReport,
} from "@/api/hub/billing";
import { useSaveConfigMutation, type HubConfigResponse } from "@/api/hub/config";
import { useMachinesQuery } from "@/api/hub/machines";
import { Button, Input, Modal } from "@/components/ui/primitives";
import { ReportMatch, reportEntry, type ReportDraft } from "./ReportMatch";
import { decimalAmount, parseAmount } from "@/lib/amounts";
import { useCatalog } from "./Catalog";
import { saveError } from "./errors";

export const kinds: Record<BillingKind, string> = {
  subscription: "Subscription",
  prepaid: "Prepaid credits",
  metered: "Metered",
  free: "Free",
  self_hosted: "Self-hosted",
};

const charges: Record<ChargeKind, string> = {
  payment: "Payment",
  top_up: "Top-up",
  consumption: "Prepaid consumption",
  metered: "Metered use",
  overage: "Overage",
};

const idPattern = "[a-z][a-z0-9_]{0,63}";

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <label className="grid min-w-0 grid-cols-1 gap-1 text-[11px] text-[var(--text-secondary)]">
      {label}
      {children}
    </label>
  );
}

function Section({
  title,
  hint,
  children,
  add,
}: {
  title: string;
  hint: string;
  children: ReactNode;
  add: () => void;
}) {
  return (
    <section className="space-y-2 border-t pt-3" aria-label={title}>
      <div className="flex items-center justify-between gap-2">
        <h3 className="font-medium">{title}</h3>
        <Button type="button" size="sm" aria-label={"Add to " + title} onClick={add}>
          <Plus size={13} />
          Add
        </Button>
      </div>
      <p className="text-[11px] leading-relaxed text-[var(--text-secondary)]">{hint}</p>
      {children}
    </section>
  );
}

function Entry({ remove, children }: { remove: () => void; children: ReactNode }) {
  return (
    <div className="flex items-start gap-1 rounded-md border p-2">
      <div className="grid min-w-0 flex-1 grid-cols-1 gap-2 min-[500px]:grid-cols-2">
        {children}
      </div>
      <Button type="button" size="icon" variant="ghost" aria-label="Remove row" onClick={remove}>
        <Trash2 size={13} />
      </Button>
    </div>
  );
}

function replace<T>(rows: T[], index: number, patch: Partial<T>) {
  return rows.map((row, i) => (i === index ? { ...row, ...patch } : row));
}

function withValues<T extends { nanodollars: string }>(rows: T[] = []) {
  return rows.map((row) => ({ ...row, usd: decimalAmount(row.nanodollars) }));
}

function initialDraft(
  id: string | undefined,
  config: Pick<HubConfigResponse, "config">,
  provider?: string,
) {
  const billing = config.config.billing;
  const original = billing?.accounts?.find((a) => a.id === id);
  const account: BillingAccount = original ?? {
    id: "",
    name: "",
    kind: "subscription",
    provider: provider ?? null,
    scope_id: null,
    payer: "personal",
    charges: [],
    prices: [],
  };
  return {
    account,
    prices: withValues(account.prices),
    payments: withValues(account.charges),
    assignments: billing?.assignments?.filter((a) => a.account === id) ?? [],
    reports:
      billing?.reports
        ?.filter((r) => r.account === id)
        .map((r): ReportDraft => ({ ...r, tokens: String(r.tokens), localResponseId: null })) ?? [],
  };
}

type EditorProps = {
  id?: string;
  provider?: string;
  month: string;
  snapshot: Pick<HubConfigResponse, "config" | "etag">;
  close: () => void;
} & (
  | { saved: (notice: string) => void; apply?: never }
  | { apply: (billing: Billing) => void; saved?: never }
);

export function AccountEditor({ id, provider, month, snapshot, close, saved, apply }: EditorProps) {
  const catalog = useCatalog();
  const { data: machines } = useMachinesQuery();
  const [base] = useState(snapshot);
  const [draft, setDraft] = useState(() => initialDraft(id, base, provider));
  const { account, prices, payments, assignments, reports } = draft;
  const update = (patch: Partial<BillingAccount>) =>
    setDraft({ ...draft, account: { ...account, ...patch } });
  const [error, setError] = useState("");
  const [hashing, setHashing] = useState(false);
  const [removing, setRemoving] = useState(false);
  const change = useSaveConfigMutation({
    onSuccess: () => saved?.(removing ? "Account removed" : account.name + " saved"),
    onError: (e) => setError(saveError(e)),
  });
  const integration = catalog.providers.find((p) => p.id === account.provider);
  const scope = integration?.scope_label;
  const old = base.config.billing;
  const existing = old?.accounts?.find((a) => a.id === id);

  function save(next?: BillingAccount, rules: Assignment[] = [], entries: UsageReport[] = []) {
    const billing: Billing = {
      accounts: (old?.accounts ?? []).filter((a) => a.id !== id),
      assignments: (old?.assignments ?? []).filter((rule) => rule.account !== id),
      reports: (old?.reports ?? []).filter((r) => r.account !== id),
    };
    if (next) {
      billing.accounts.push(next);
      billing.assignments.push(...rules);
      billing.reports.push(...entries);
    }
    if (apply) return apply(billing);
    change.mutate({ nextConfig: { ...base.config, billing }, etag: base.etag });
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (removing || hashing || change.isPending) return;
    if (id && !existing) return setError("This account has changed. Reload and try again.");
    if (
      !account.name.trim() ||
      !account.id ||
      (!id && old?.accounts?.some((a) => a.id === account.id))
    ) {
      return setError("Enter a unique account ID and a name.");
    }
    if (scope && account.scope_id && !/^[A-Za-z0-9_-]{1,128}$/.test(account.scope_id))
      return setError("Enter a valid " + scope + ".");
    if ([...prices, ...payments].some((entry) => parseAmount(entry.usd) == null))
      return setError("Enter non-negative USD amounts with up to nine decimal places.");
    if (new Set(prices.map((p) => p.month)).size !== prices.length)
      return setError("Use a different starting month for each price.");
    if (new Set(payments.map((c) => c.id)).size !== payments.length)
      return setError("Each charge needs a unique ID.");
    if (
      assignments.some(
        (rule) =>
          ![rule.tool, rule.machine_id, rule.session_id, rule.provider].some((v) => v?.trim()),
      )
    ) {
      return setError("Choose a machine, tool, provider or session in every assignment.");
    }
    if (reports.some((r) => parseAmount(r.tokens, 0) === null))
      return setError("Enter whole token counts.");
    const next: BillingAccount = {
      ...account,
      name: account.name.trim(),
      provider: account.provider?.trim() || null,
      scope_id: account.scope_id?.trim() || null,
      prices: prices.map(({ month, months, usd }) => ({
        month,
        months,
        nanodollars: parseAmount(usd)!,
      })),
      charges: payments.map(({ id, month, kind, usd }) => ({
        id,
        month,
        kind,
        nanodollars: parseAmount(usd)!,
      })),
    };
    setHashing(true);
    try {
      const entries = await Promise.all(reports.map((r) => reportEntry(r, account.id)));
      save(
        next,
        assignments.map((rule) => ({ ...rule, account: account.id })),
        entries,
      );
    } catch {
      setError("Could not hash the response ID locally. Enter its SHA-256 digest instead.");
    } finally {
      setHashing(false);
    }
  }

  return (
    <Modal
      open
      onOpenChange={(open) => {
        if (!open && !hashing && !change.isPending) close();
      }}
      title={id ? "Edit billing account" : "Add billing account"}
      description="Track one plan or account across multiple tools and machines. A connection is optional."
    >
      <form className="space-y-4 text-xs" onSubmit={submit}>
        <div className="grid gap-3 sm:grid-cols-2">
          <Field label="Account name">
            <Input
              value={account.name}
              onChange={(e) => update({ name: e.target.value })}
              placeholder="Personal plan"
              required
            />
          </Field>
          <Field label="Account ID">
            <Input
              value={account.id}
              onChange={(e) => update({ id: e.target.value })}
              placeholder="personal"
              className="font-mono"
              readOnly={!!id}
              pattern={idPattern}
              title="Lowercase letters, digits and underscores, starting with a letter"
              required
            />
          </Field>
          <Field label="Payer">
            <select
              className="form-select"
              value={account.payer}
              onChange={(e) => update({ payer: e.target.value as Payer })}
            >
              <option value="personal">Personal</option>
              <option value="employer">Employer</option>
            </select>
          </Field>
          <Field label="Billing type">
            <select
              className="form-select"
              value={account.kind}
              onChange={(e) => update({ kind: e.target.value as BillingKind })}
            >
              {Object.entries(kinds).map(([key, name]) => (
                <option value={key} key={key}>
                  {name}
                </option>
              ))}
            </select>
          </Field>
          <Field label="Provider ID (optional)">
            <Input
              list="known-providers"
              value={account.provider ?? ""}
              onChange={(e) => update({ provider: e.target.value || null, scope_id: null })}
              placeholder="Unknown or manual"
            />
            <datalist id="known-providers">
              {catalog.providers.map((p) => (
                <option value={p.id} key={p.id}>
                  {p.name}
                </option>
              ))}
            </datalist>
          </Field>
          {(scope || account.scope_id) && (
            <Field label={scope ?? "Scope ID"}>
              <Input
                placeholder="Needed for a connection"
                value={account.scope_id ?? ""}
                onChange={(e) => update({ scope_id: e.target.value || null })}
              />
            </Field>
          )}
        </div>
        <p className="rounded-md bg-[var(--bg-canvas)] p-2.5 text-[11px] leading-relaxed text-[var(--text-secondary)]">
          {integration?.access
            ? integration.access + ". Authorize locally with the CLI after saving."
            : "Manual tracking. Enter charges and assign recorded usage below."}{" "}
          Never enter a key here.
          {existing &&
            (existing.provider !== account.provider || existing.scope_id !== account.scope_id) &&
            " Changing the provider or scope requires new authorization."}
        </p>
        <Section
          title="Usage assignments"
          hint="Every filled field must match. More specific rules take priority. Ties between accounts stay unassigned."
          add={() =>
            setDraft({
              ...draft,
              assignments: [
                ...assignments,
                {
                  account: account.id,
                  machine_id: null,
                  tool: null,
                  provider: null,
                  session_id: null,
                },
              ],
            })
          }
        >
          {assignments.map((rule, i) => {
            const patch = (value: Partial<Assignment>) =>
              setDraft({ ...draft, assignments: replace(assignments, i, value) });
            return (
              <Entry
                key={i}
                remove={() =>
                  setDraft({ ...draft, assignments: assignments.filter((_, j) => i !== j) })
                }
              >
                <Field label="Tool">
                  <select
                    className="form-select"
                    value={rule.tool ?? ""}
                    onChange={(e) => patch({ tool: e.target.value || null })}
                  >
                    <option value="">Any tool</option>
                    {rule.tool && !catalog.byId.has(rule.tool) && <option>{rule.tool}</option>}
                    {catalog.tools.map((t) => (
                      <option key={t.id} value={t.id}>
                        {t.name}
                      </option>
                    ))}
                  </select>
                </Field>
                <Field label="Machine">
                  <select
                    className="form-select"
                    value={rule.machine_id ?? ""}
                    onChange={(e) => patch({ machine_id: e.target.value || null })}
                  >
                    <option value="">Any machine</option>
                    {rule.machine_id &&
                      !machines?.some((m) => m.machine_id === rule.machine_id) && (
                        <option>{rule.machine_id}</option>
                      )}
                    {machines?.map((m) => (
                      <option key={m.machine_id} value={m.machine_id}>
                        {m.hostname}
                      </option>
                    ))}
                  </select>
                </Field>
                <Field label="Recorded provider">
                  <Input
                    list="known-providers"
                    value={rule.provider ?? ""}
                    placeholder="Any provider"
                    onChange={(e) => patch({ provider: e.target.value || null })}
                  />
                </Field>
                <Field label="Session ID">
                  <Input
                    value={rule.session_id ?? ""}
                    placeholder="Any session"
                    onChange={(e) => patch({ session_id: e.target.value || null })}
                  />
                </Field>
              </Entry>
            );
          })}
        </Section>
        {account.kind === "free" && (prices.length > 0 || payments.length > 0) && (
          <p className="text-[var(--status-warn)]">
            Free accounts show zero cost in every month. To keep past spending visible, keep the
            original billing type and start a zero-price period in the first free month.
          </p>
        )}
        {(account.kind !== "free" || prices.length > 0 || payments.length > 0) && (
          <>
            <Section
              title="Recurring prices"
              hint="Enter the price for the full period. A new starting month preserves earlier prices. Use 1, 3 or 12 months for monthly, quarterly or annual plans."
              add={() =>
                setDraft({
                  ...draft,
                  prices: [...prices, { month, months: 1, usd: "", nanodollars: "" }],
                })
              }
            >
              {prices.map((price, i) => (
                <Entry
                  key={i}
                  remove={() => setDraft({ ...draft, prices: prices.filter((_, j) => j !== i) })}
                >
                  <Field label="Starts (UTC)">
                    <Input
                      type="month"
                      required
                      value={price.month}
                      onChange={(e) =>
                        setDraft({
                          ...draft,
                          prices: replace(prices, i, { month: e.target.value }),
                        })
                      }
                    />
                  </Field>
                  <Field label="Period in months">
                    <Input
                      type="number"
                      min={1}
                      max={120}
                      required
                      value={price.months || ""}
                      onChange={(e) =>
                        setDraft({
                          ...draft,
                          prices: replace(prices, i, { months: Number(e.target.value) }),
                        })
                      }
                    />
                  </Field>
                  <Field label="Period price (USD)">
                    <Input
                      inputMode="decimal"
                      required
                      value={price.usd}
                      onChange={(e) =>
                        setDraft({ ...draft, prices: replace(prices, i, { usd: e.target.value }) })
                      }
                    />
                  </Field>
                </Entry>
              ))}
            </Section>
            <Section
              title="Payments and usage costs"
              hint="Payments and top-ups count toward Actual Spend. Consumption, metered use and overages count toward Effective Cost. Record both when you pay a usage invoice."
              add={() =>
                setDraft({
                  ...draft,
                  payments: [
                    ...payments,
                    { month, id: "", kind: "payment", usd: "", nanodollars: "" },
                  ],
                })
              }
            >
              {payments.map((payment, i) => (
                <Entry
                  key={i}
                  remove={() =>
                    setDraft({ ...draft, payments: payments.filter((_, j) => j !== i) })
                  }
                >
                  <Field label="Charge ID">
                    <Input
                      required
                      pattern={idPattern}
                      placeholder="invoice_jan"
                      value={payment.id}
                      onChange={(e) =>
                        setDraft({
                          ...draft,
                          payments: replace(payments, i, { id: e.target.value }),
                        })
                      }
                    />
                  </Field>
                  <Field label="Charge month">
                    <Input
                      type="month"
                      required
                      value={payment.month}
                      onChange={(e) =>
                        setDraft({
                          ...draft,
                          payments: replace(payments, i, { month: e.target.value }),
                        })
                      }
                    />
                  </Field>
                  <Field label="Charge type">
                    <select
                      className="form-select"
                      value={payment.kind}
                      onChange={(e) =>
                        setDraft({
                          ...draft,
                          payments: replace(payments, i, { kind: e.target.value as ChargeKind }),
                        })
                      }
                    >
                      {Object.entries(charges).map(([key, name]) => (
                        <option value={key} key={key}>
                          {name}
                        </option>
                      ))}
                    </select>
                  </Field>
                  <Field label="Amount (USD)">
                    <Input
                      required
                      inputMode="decimal"
                      value={payment.usd}
                      onChange={(e) =>
                        setDraft({
                          ...draft,
                          payments: replace(payments, i, { usd: e.target.value }),
                        })
                      }
                    />
                  </Field>
                </Entry>
              ))}
            </Section>
          </>
        )}
        <Section
          title="Provider reports"
          hint="Separate evidence for reconciliation. Only compare monthly totals using the same disjoint token buckets."
          add={() =>
            setDraft({
              ...draft,
              reports: [
                ...reports,
                {
                  localResponseId: null,
                  provider: account.provider ?? "",
                  month,
                  tokens: "",
                  definition: "other",
                  response_hash: null,
                },
              ],
            })
          }
        >
          {reports.map((r, i) => {
            const patch = (v: Partial<(typeof reports)[number]>) =>
              setDraft({ ...draft, reports: replace(reports, i, v) });
            return (
              <Entry
                key={i}
                remove={() => setDraft({ ...draft, reports: reports.filter((_, j) => j !== i) })}
              >
                <Field label="Report provider">
                  <Input
                    required
                    list="known-providers"
                    value={r.provider}
                    onChange={(e) => patch({ provider: e.target.value })}
                  />
                </Field>
                <Field label="Report month">
                  <Input
                    required
                    type="month"
                    value={r.month}
                    onChange={(e) => patch({ month: e.target.value })}
                  />
                </Field>
                <Field label="Reported tokens">
                  <Input
                    required
                    inputMode="numeric"
                    value={r.tokens}
                    onChange={(e) => patch({ tokens: e.target.value })}
                  />
                </Field>
                <Field label="Token counts">
                  <select
                    className="form-select"
                    value={r.definition}
                    onChange={(e) =>
                      patch({ definition: e.target.value as UsageReport["definition"] })
                    }
                  >
                    <option value="other">Different or unknown</option>
                    <option value="disjoint">Same disjoint buckets</option>
                  </select>
                </Field>
                <ReportMatch report={r} patch={patch} />
              </Entry>
            );
          })}
        </Section>
        {error && (
          <p role="alert" className="text-[var(--status-err)]">
            {error}
          </p>
        )}
        {removing ? (
          <div className="space-y-2 rounded-md border p-3">
            <p>
              This removes the account, prices, charges, rules and reports. Usage events stay in
              history. Disconnect its local credentials using the CLI first.
            </p>
            <Button type="button" onClick={() => setRemoving(false)}>
              Keep account
            </Button>
            <Button
              type="button"
              variant="danger"
              disabled={change.isPending}
              onClick={() => save()}
            >
              Confirm removal
            </Button>
          </div>
        ) : (
          <div className="flex flex-wrap items-center justify-end gap-2">
            {id && (
              <Button
                type="button"
                variant="ghost"
                className="mr-auto"
                onClick={() => setRemoving(true)}
              >
                Remove account
              </Button>
            )}
            <Button type="button" onClick={close}>
              Cancel
            </Button>
            <Button
              variant="default"
              type="submit"
              disabled={hashing || change.isPending || !base.etag}
            >
              {apply ? "Apply to draft" : "Save account"}
            </Button>
          </div>
        )}
      </form>
    </Modal>
  );
}

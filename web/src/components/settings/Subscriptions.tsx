import { useState, type FormEvent } from "react";
import type { HubSubscription, UsageMapping } from "@/api/hub/config";
import { useMachinesQuery } from "@/api/hub/machines";
import { useCatalog } from "@/components/integrations/Catalog";
import { Button, Input, Modal } from "@/components/ui/primitives";
import { plansForProvider } from "@/lib/plans";
import type { SettingsProps } from "./LocalSettings";
import { SubscriptionEditor } from "./SubscriptionEditor";

function MappingEditor({
  initial,
  subscriptions,
  apply,
  close,
}: {
  initial?: UsageMapping;
  subscriptions: HubSubscription[];
  apply: (rule: UsageMapping) => void;
  close: () => void;
}) {
  const { tools } = useCatalog();
  const { data: machines } = useMachinesQuery();
  const [error, setError] = useState("");
  const apiTarget = subscriptions.some((s) => s.id === "api") ? "@api" : "api";
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const data = new FormData(event.currentTarget);
    const get = (key: string) => String(data.get(key) ?? "").trim();
    const tool = get("tool");
    const provider = get("provider");
    const machine_id = get("machine");
    const selected = get("target");
    if (!tool && !provider && !machine_id)
      return setError("Choose at least one tool, provider or machine.");
    if (tool && !/^[a-z][a-z0-9_]{0,63}$/.test(tool)) return setError("Use a valid tool ID.");
    apply({
      ...(tool ? { tool } : {}),
      ...(provider ? { provider } : {}),
      ...(machine_id ? { machine_id } : {}),
      ...(selected === apiTarget ? { api: true } : { subscription_id: selected }),
    });
  }
  return (
    <Modal
      open
      title={initial ? "Edit mapping" : "Add mapping"}
      description="Usage must match every filled field. Recorded billing details take precedence."
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <form onSubmit={submit} className="space-y-4 text-sm">
        <label className="grid gap-1">
          Tool
          <Input name="tool" list="tool-ids" defaultValue={initial?.tool} placeholder="Any tool" />
        </label>
        <datalist id="tool-ids">
          {tools.map((t) => (
            <option key={t.id} value={t.id}>
              {t.name}
            </option>
          ))}
        </datalist>
        <label className="grid gap-1">
          Provider
          <Input name="provider" defaultValue={initial?.provider} placeholder="Any provider" />
        </label>
        <label className="grid gap-1">
          Machine ID
          <Input
            name="machine"
            list="machine-ids"
            defaultValue={initial?.machine_id}
            placeholder="Any machine"
            className="font-mono"
          />
        </label>
        <datalist id="machine-ids">
          {machines?.map((m) => (
            <option key={m.machine_id} value={m.machine_id}>
              {m.hostname}
            </option>
          ))}
        </datalist>
        <label className="grid gap-1">
          Assign usage to
          <select
            name="target"
            className="form-select"
            defaultValue={initial?.subscription_id ?? apiTarget}
          >
            <option value={apiTarget}>API billing</option>
            {subscriptions.map((s) => (
              <option key={s.id} value={s.id}>
                {s.id} · {s.plan}
              </option>
            ))}
          </select>
        </label>
        {error && (
          <p role="alert" className="text-[var(--status-err)]">
            {error}
          </p>
        )}
        <div className="flex justify-end gap-2">
          <Button type="button" onClick={close}>
            Cancel
          </Button>
          <Button type="submit" variant="default">
            Apply to draft
          </Button>
        </div>
      </form>
    </Modal>
  );
}

type Editor = { kind: "subscription" | "mapping"; index: number };

export function Subscriptions(props: SettingsProps) {
  const [editor, setEditor] = useState<(Editor & SettingsProps) | null>(null);
  const { config, update } = editor ?? props;
  const { plans, meta } = useCatalog();
  const subscriptions = config.subscriptions ?? [];
  const mappings = config.usage_mappings ?? [];
  function close() {
    setEditor(null);
  }
  return (
    <div className="space-y-10">
      <section>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h2 className="text-base font-semibold">Subscriptions</h2>
          <Button
            onClick={() =>
              setEditor({ ...props, kind: "subscription", index: subscriptions.length })
            }
          >
            Add subscription
          </Button>
        </div>
        <p className="mt-2 max-w-prose text-sm leading-6 text-[var(--text-secondary)]">
          Each included plan counts once toward monthly ROI, even when several machines use it.
        </p>
        <div className="mt-4 divide-y divide-[var(--border-hairline)] border-y border-[var(--border-hairline)]">
          {subscriptions.map((subscription, index) => {
            const { id, provider, plan, period, price_usd, include_in_roi } = subscription;
            const price =
              price_usd ?? plansForProvider(plans, provider).find((p) => p.id === plan)?.monthlyUsd;
            const mapped = mappings.some((m) => m.subscription_id === id);
            return (
              <article aria-label={id} key={id} className="flex flex-wrap items-center gap-3 py-4">
                <div className="min-w-36 flex-1 break-words">
                  <h3 className="font-mono text-sm font-medium">{id}</h3>
                  <p className="mt-1 text-xs text-[var(--text-secondary)]">
                    {provider} · {plan}
                  </p>
                </div>
                <div className="min-w-32 flex-1">
                  <span className="font-mono text-sm tabular-nums">
                    {price === undefined
                      ? "Price unavailable"
                      : "$" + price + (period === "annual" ? "/year" : "/month")}
                  </span>
                  <p className="mt-1 text-xs text-[var(--text-secondary)]">
                    {include_in_roi === false ? "Excluded from ROI" : "Included in ROI"}
                  </p>
                </div>
                <div className="flex gap-2">
                  <Button
                    aria-label={"Edit " + id}
                    onClick={() => setEditor({ ...props, kind: "subscription", index })}
                  >
                    Edit
                  </Button>
                  <Button
                    variant="ghost"
                    aria-label={"Remove " + id}
                    disabled={mapped}
                    title={mapped ? "Remove or reassign its usage mappings first." : undefined}
                    onClick={() =>
                      update((c) => ({
                        ...c,
                        subscriptions: subscriptions.filter((s) => s.id !== id),
                      }))
                    }
                  >
                    Remove
                  </Button>
                </div>
              </article>
            );
          })}
          {!subscriptions.length && (
            <p className="py-4 text-sm">Add a subscription to compare monthly cost with usage.</p>
          )}
        </div>
      </section>
      <section>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h2 className="text-base font-semibold">Usage mappings</h2>
          <Button onClick={() => setEditor({ ...props, kind: "mapping", index: mappings.length })}>
            Add mapping
          </Button>
        </div>
        <p className="mt-2 max-w-prose text-sm leading-6 text-[var(--text-secondary)]">
          Map usage to a subscription or API billing. The rule matching the most fields wins.
          Conflicting ties stay unassigned.
        </p>
        <div className="mt-4 divide-y divide-[var(--border-hairline)]">
          {mappings.map((rule, index) => (
            <div
              key={index}
              className="flex flex-wrap items-center gap-3 border-t border-[var(--border-hairline)] py-4 text-sm"
            >
              <div className="min-w-36 flex-1 break-words">
                {[rule.tool && meta(rule.tool).label, rule.provider, rule.machine_id]
                  .filter(Boolean)
                  .join(" · ")}
              </div>
              <span className="min-w-32 flex-1 break-words font-mono">
                {rule.subscription_id ?? "API billing"}
              </span>
              <div className="flex gap-2">
                <Button
                  aria-label={"Edit mapping " + (index + 1)}
                  onClick={() => setEditor({ ...props, kind: "mapping", index })}
                >
                  Edit
                </Button>
                <Button
                  variant="ghost"
                  aria-label={"Remove mapping " + (index + 1)}
                  onClick={() =>
                    update((c) => ({
                      ...c,
                      usage_mappings: mappings.filter((_, i) => i !== index),
                    }))
                  }
                >
                  Remove
                </Button>
              </div>
            </div>
          ))}
        </div>
      </section>
      {editor?.kind === "subscription" && (
        <SubscriptionEditor
          subscriptions={subscriptions}
          initial={subscriptions[editor.index]}
          close={close}
          apply={(plan) => {
            const next = [...subscriptions];
            next[editor.index] = plan;
            update((c) => ({ ...c, subscriptions: next }));
            close();
          }}
        />
      )}
      {editor?.kind === "mapping" && (
        <MappingEditor
          subscriptions={subscriptions}
          initial={mappings[editor.index]}
          close={close}
          apply={(rule) => {
            const next = [...mappings];
            next[editor.index] = rule;
            update((c) => ({ ...c, usage_mappings: next }));
            close();
          }}
        />
      )}
    </div>
  );
}

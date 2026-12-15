import { useState, type FormEvent } from "react";
import type { HubSubscription } from "@/api/hub/config";
import { useCatalog } from "@/components/integrations/Catalog";
import { Button, Input, Modal, Switch } from "@/components/ui/primitives";
import { parseAmount } from "@/lib/amounts";
import { plansForProvider } from "@/lib/plans";

interface Props {
  subscriptions: HubSubscription[];
  initial?: HubSubscription;
  apply: (plan: HubSubscription) => void;
  close: () => void;
}

export function SubscriptionEditor({ subscriptions, initial, apply, close }: Props) {
  const { plans } = useCatalog();
  const [provider, setProvider] = useState(initial?.provider ?? "");
  const [plan, setPlan] = useState(initial?.plan ?? "");
  const [annual, setAnnual] = useState(initial?.period === "annual");
  const [included, setIncluded] = useState(initial?.include_in_roi ?? true);
  const [error, setError] = useState("");
  const choices = plansForProvider(plans, provider.trim());
  const catalogPrice = annual
    ? undefined
    : choices.find((item) => item.id === plan.trim())?.monthlyUsd;

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const data = new FormData(event.currentTarget);
    const id = String(data.get("id")).trim();
    const price = String(data.get("price")).trim();
    if (!/^[a-z][a-z0-9_]{0,63}$/.test(id) || (!initial && subscriptions.some((s) => s.id === id)))
      return setError(
        "Choose a unique ID of up to 64 lowercase letters, digits and underscores, starting with a letter.",
      );
    if (!provider.trim() || !plan.trim()) return setError("Enter a provider and plan.");
    if (!price && catalogPrice === undefined)
      return setError("Enter the full price for this plan and period.");
    if (price && parseAmount(price) === null)
      return setError(
        "Enter a non-negative USD amount with up to nine decimal places and no exponent.",
      );
    apply({
      id,
      provider: provider.trim(),
      plan: plan.trim(),
      period: annual ? "annual" : "monthly",
      ...(price ? { price_usd: price } : {}),
      include_in_roi: included,
    });
  }

  return (
    <Modal
      open
      title={initial ? "Edit subscription" : "Add subscription"}
      description="A subscription can cover several tools and machines. Its monthly cost is counted once."
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <form onSubmit={submit} className="space-y-4 text-sm">
        <label className="grid gap-1">
          Subscription ID
          <Input
            name="id"
            required
            readOnly={!!initial}
            defaultValue={initial?.id}
            placeholder="my_plan"
            maxLength={64}
            className="font-mono"
          />
        </label>
        <div className="grid gap-3 sm:grid-cols-2">
          <label className="grid min-w-0 gap-1">
            Provider
            <Input
              required
              list="providers"
              value={provider}
              onChange={(e) => setProvider(e.target.value)}
              placeholder="Choose or type a provider"
            />
          </label>
          <datalist id="providers">
            {[...new Set(plans.map((p) => p.provider))].map((id) => (
              <option key={id} value={id} />
            ))}
          </datalist>
          <label className="grid min-w-0 gap-1">
            Plan
            <Input
              required
              list="plans"
              value={plan}
              onChange={(e) => setPlan(e.target.value)}
              placeholder="Choose or type a plan"
            />
          </label>
          <datalist id="plans">
            {choices.map((choice) => (
              <option key={choice.id} value={choice.id}>
                {choice.name} · ${choice.monthlyUsd}/mo
              </option>
            ))}
          </datalist>
          <label className="grid min-w-0 gap-1">
            Period
            <select
              className="form-select"
              value={annual ? "annual" : "monthly"}
              onChange={(e) => setAnnual(e.target.value === "annual")}
            >
              <option value="monthly">Monthly</option>
              <option value="annual">Annual</option>
            </select>
          </label>
          <label className="grid min-w-0 gap-1">
            Price (USD)
            <Input
              name="price"
              inputMode="decimal"
              className="font-mono"
              defaultValue={initial?.price_usd ?? ""}
              placeholder={catalogPrice === undefined ? "Full price" : catalogPrice}
            />
          </label>
        </div>
        <p className="text-xs leading-5 text-[var(--text-secondary)]">
          {annual
            ? "Enter the full annual price. Each month counts one twelfth."
            : catalogPrice !== undefined
              ? "Leave the price blank to follow the catalog price of $" + catalogPrice + "/month."
              : "Enter the full monthly price."}
        </p>
        <label className="flex items-center justify-between gap-3">
          Include in ROI
          <Switch aria-label="Include in ROI" checked={included} onCheckedChange={setIncluded} />
        </label>
        <p className="text-xs leading-5 text-[var(--text-secondary)]">
          Turning this off keeps the plan and its usage visible while excluding both from ROI.
        </p>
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

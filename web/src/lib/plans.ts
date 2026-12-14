import type { PlanEntry } from "@/api/hub/integrations";
import { parseAmount } from "./amounts";
import { NANODOLLARS_PER_USD } from "./format";

export function plansForProvider(plans: PlanEntry[], provider: string) {
  return plans
    .filter((p) => p.provider === provider)
    .map(({ plan, monthly_nanodollars }) => ({
      id: plan,
      name: plan
        .split("_")
        .map((word) => (word === "ai" ? "AI" : word[0].toUpperCase() + word.slice(1)))
        .join(" "),
      monthlyUsd: monthly_nanodollars / NANODOLLARS_PER_USD,
      monthlyNanodollars: monthly_nanodollars,
    }));
}

export function resolvePlanPriceNanodollars(
  plans: ReturnType<typeof plansForProvider>,
  planId: string,
  customMonthlyUsd?: number | string,
) {
  const value =
    customMonthlyUsd == null
      ? plans.find((p) => p.id === planId)?.monthlyNanodollars
      : Number(parseAmount(String(customMonthlyUsd)));
  return value || null;
}

export function resolvePlanLabel(
  plans: ReturnType<typeof plansForProvider>,
  planId: string,
  customMonthlyUsd?: number | string,
) {
  const name = plans.find((p) => p.id === planId)?.name;
  return customMonthlyUsd == null
    ? (name ?? planId)
    : `${name ?? "Custom"} ($${customMonthlyUsd}/mo)`;
}

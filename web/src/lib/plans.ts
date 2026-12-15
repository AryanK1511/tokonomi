import type { PlanEntry } from "@/api/hub/integrations";
import { decimalAmount } from "./amounts";

export function plansForProvider(plans: PlanEntry[], provider: string) {
  return plans
    .filter((p) => p.provider === provider)
    .map(({ plan, monthly_nanodollars }) => ({
      id: plan,
      name: plan
        .split("_")
        .map((word) => (word === "ai" ? "AI" : word[0].toUpperCase() + word.slice(1)))
        .join(" "),
      monthlyUsd: decimalAmount(String(monthly_nanodollars)),
    }));
}

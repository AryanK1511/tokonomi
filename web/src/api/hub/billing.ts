import { useQuery } from "@tanstack/react-query";
import { filteredPath, getMetrics } from "./client";
import type { BillingResponse } from "./generated/BillingResponse";
import { hubKeys } from "./keys";

export type { BillingResponse };
export type { BillingTotals } from "./generated/BillingTotals";
export type { SubscriptionSummary } from "./generated/SubscriptionSummary";
export type { Spend } from "./generated/Spend";

export function getBilling(month?: string, time_zone?: string) {
  return getMetrics<BillingResponse>(filteredPath("/billing", { month, time_zone }));
}

export function useBillingQuery(month?: string, time_zone?: string) {
  return useQuery({
    queryKey: hubKeys.billing({ month, time_zone }),
    queryFn: () => getBilling(month, time_zone),
    refetchInterval: 60_000,
  });
}

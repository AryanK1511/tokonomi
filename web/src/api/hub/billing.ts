import { useQuery } from "@tanstack/react-query";
import { getMetrics } from "./client";
import type { BillingResponse } from "./generated/BillingResponse";
import { hubKeys } from "./keys";

export type { BillingResponse };
export type { AccountSummary } from "./generated/AccountSummary";
export type { AccountConnection } from "./generated/AccountConnection";
export type { Measurement } from "./generated/Measurement";
export type { Billing } from "./generated/Billing";
export type { BillingAccount } from "./generated/BillingAccount";
export type { BillingKind } from "./generated/BillingKind";
export type { Charge } from "./generated/Charge";
export type { ChargeKind } from "./generated/ChargeKind";
export type { Payer } from "./generated/Payer";
export type { PayerTotals } from "./generated/PayerTotals";
export type { Assignment } from "./generated/Assignment";
export type { PeriodPrice } from "./generated/PeriodPrice";
export type { UsageReport } from "./generated/UsageReport";

export function getBilling(month?: string) {
  const query = month ? "?" + new URLSearchParams({ month }) : "";
  return getMetrics<BillingResponse>("/billing" + query);
}

export function useBillingQuery(month?: string) {
  return useQuery({
    queryKey: hubKeys.billing({ month }),
    queryFn: () => getBilling(month),
    refetchInterval: 60_000,
  });
}

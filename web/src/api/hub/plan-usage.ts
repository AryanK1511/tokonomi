import { useQuery } from "@tanstack/react-query";
import { hubFetch } from "./client";
import type { PlanCycle } from "./generated/PlanCycle";
import { hubKeys } from "./keys";

export type { PlanCycle };

export function usePlanUsageQuery() {
  return useQuery({
    queryKey: hubKeys.planUsage(),
    queryFn: () => hubFetch<PlanCycle[]>("/plan-usage"),
    refetchInterval: 30_000,
  });
}

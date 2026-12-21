import { useQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import { hubFetch } from "./client";
import type { PlanCycle } from "./generated/PlanCycle";
import { hubKeys } from "./keys";

import type { PlanReport } from "./generated/PlanReport";

export type { PlanCycle, PlanReport };

export function useRefreshClaudeMutation() {
  const client = useQueryClient();
  return useMutation({
    mutationFn: () => hubFetch<string | null>("/plan-usage/claude/refresh", { method: "POST" }),
    retry: false,
    onSuccess: (error) => {
      if (!error) return client.invalidateQueries({ queryKey: hubKeys.planUsage() });
    },
  });
}

export function useEnableClaudeMutation() {
  const client = useQueryClient();
  return useMutation({
    mutationFn: () => hubFetch<boolean>("/plan-usage/claude", { method: "POST" }),
    onSettled: () => client.invalidateQueries({ queryKey: hubKeys.planUsage() }),
  });
}

export function usePlanUsageQuery() {
  return useQuery({
    queryKey: hubKeys.planUsage(),
    queryFn: () => hubFetch<PlanReport>("/plan-usage"),
    refetchInterval: 30_000,
  });
}

import { useQuery } from "@tanstack/react-query";
import type { ActivityFilters } from "./types";
import { activityRefresh, filteredPath, getMetrics } from "./client";
import type { OverviewResponse } from "./generated/OverviewResponse";
import { hubKeys } from "./keys";

export type { ByToolNanodollars } from "./generated/ByToolNanodollars";
export type { BurnPoint } from "./generated/BurnPoint";
export type { OverviewResponse } from "./generated/OverviewResponse";
export type { ToolUsageSummary } from "./generated/ToolUsageSummary";

export function getOverview(filters: ActivityFilters = {}): Promise<OverviewResponse> {
  return getMetrics(filteredPath("/overview", filters));
}

export function useOverviewQuery(filters: ActivityFilters) {
  return useQuery({
    ...activityRefresh(filters),
    queryKey: hubKeys.overview(filters),
    queryFn: () => getOverview(filters),
  });
}

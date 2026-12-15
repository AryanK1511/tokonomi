import { useQuery } from "@tanstack/react-query";
import type { ActivityFilters } from "./types";
import { filteredPath, getMetrics } from "./client";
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
    queryKey: hubKeys.overview(filters),
    // A rolling range ends at the time of the request, including after undoing a zoom.
    staleTime: filters.range ? 0 : 10_000,
    queryFn: () => getOverview(filters),
  });
}

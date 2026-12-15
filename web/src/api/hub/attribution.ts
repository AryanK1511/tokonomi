import { useQuery } from "@tanstack/react-query";
import type { ActivityFilters } from "./types";
import { activityRefresh, filteredPath, getMetrics } from "./client";
import type { AttributionGroupBy } from "./generated/AttributionGroupBy";
import type { AttributionResponse } from "./generated/AttributionResponse";
import { hubKeys } from "./keys";

export type { AttributionGroupBy } from "./generated/AttributionGroupBy";
export type { AttributionResponse } from "./generated/AttributionResponse";
export type { AttributionRow } from "./generated/AttributionRow";

export function getAttribution(
  groupBy: AttributionGroupBy,
  filters: ActivityFilters = {},
): Promise<AttributionResponse> {
  return getMetrics(filteredPath("/attribution", { by: groupBy, ...filters }));
}

export function useAttributionQuery(
  groupBy: AttributionGroupBy,
  filters: ActivityFilters,
  enabled = true,
) {
  return useQuery({
    ...activityRefresh(filters),
    queryKey: hubKeys.attribution({ groupBy, ...filters }),
    queryFn: () => getAttribution(groupBy, filters),
    enabled,
  });
}

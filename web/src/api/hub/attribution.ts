import { useQuery } from "@tanstack/react-query";
import { hubFetch, withFilters } from "./client";
import type { AttributionGroupBy } from "./generated/AttributionGroupBy";
import type { AttributionResponse } from "./generated/AttributionResponse";
import { hubKeys } from "./keys";

export type { AttributionGroupBy } from "./generated/AttributionGroupBy";
export type { AttributionResponse } from "./generated/AttributionResponse";
export type { AttributionRow } from "./generated/AttributionRow";

export function getAttribution(
  groupBy: AttributionGroupBy,
  range = "30d",
  filters: { tool?: string; machine_id?: string } = {},
): Promise<AttributionResponse> {
  const qs = withFilters(new URLSearchParams({ by: groupBy, range }), filters);
  return hubFetch(`/attribution?${qs}`);
}

export function useAttributionQuery(groupBy: AttributionGroupBy, range: string) {
  return useQuery({
    queryKey: hubKeys.attribution({ groupBy, range }),
    queryFn: () => getAttribution(groupBy, range),
  });
}

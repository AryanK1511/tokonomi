import { useQuery } from "@tanstack/react-query";
import { getMetrics, withFilters } from "./client";
import type { AttributionGroupBy } from "./generated/AttributionGroupBy";
import type { AttributionResponse } from "./generated/AttributionResponse";
import { hubKeys } from "./keys";

export type { AttributionGroupBy } from "./generated/AttributionGroupBy";
export type { AttributionResponse } from "./generated/AttributionResponse";
export type { AttributionRow } from "./generated/AttributionRow";

export function getAttribution(
  groupBy: AttributionGroupBy,
  range = "30d",
  filters: { tool?: string; machine_id?: string; tools?: string[] } = {},
): Promise<AttributionResponse> {
  const { tools, ...other } = filters;
  const qs = withFilters(new URLSearchParams({ by: groupBy, range }), other);
  for (const tool of tools ?? []) qs.append("tool", tool);
  return getMetrics(`/attribution?${qs}`);
}

export function useAttributionQuery(
  groupBy: AttributionGroupBy,
  range: string,
  tools: string[] = [],
) {
  return useQuery({
    queryKey: hubKeys.attribution({ groupBy, range, tools }),
    queryFn: () => getAttribution(groupBy, range, { tools }),
  });
}

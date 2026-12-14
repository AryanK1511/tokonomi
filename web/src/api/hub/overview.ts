import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { getMetrics } from "./client";
import type { OverviewResponse } from "./generated/OverviewResponse";
import { hubKeys } from "./keys";

export type { ByToolNanodollars } from "./generated/ByToolNanodollars";
export type { BurnPoint } from "./generated/BurnPoint";
export type { OverviewResponse } from "./generated/OverviewResponse";
export type { ToolRoiSummary } from "./generated/ToolRoiSummary";

export function getOverview(range = "30d", tools: string[] = []): Promise<OverviewResponse> {
  const params = new URLSearchParams({ range });
  for (const tool of tools) params.append("tool", tool);
  return getMetrics(`/overview?${params}`);
}

export function useOverviewQuery(range: string, tools: string[] = []) {
  return useQuery({
    queryKey: hubKeys.overview({ range, tools }),
    placeholderData: keepPreviousData,
    queryFn: () => getOverview(range, tools),
  });
}

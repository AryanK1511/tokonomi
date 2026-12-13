import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { hubFetch } from "./client";
import type { OverviewResponse } from "./generated/OverviewResponse";
import { hubKeys } from "./keys";

export type { BurnPoint } from "./generated/BurnPoint";
export type { OverviewResponse } from "./generated/OverviewResponse";
export type { ToolRoiSummary } from "./generated/ToolRoiSummary";

export function getOverview(range = "30d"): Promise<OverviewResponse> {
  return hubFetch(`/overview?${new URLSearchParams({ range })}`);
}

export function useOverviewQuery(range: string) {
  return useQuery({
    queryKey: hubKeys.overview({ range }),
    placeholderData: keepPreviousData,
    queryFn: () => getOverview(range),
  });
}

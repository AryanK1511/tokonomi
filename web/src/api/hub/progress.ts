import { useQuery } from "@tanstack/react-query";
import { hubFetch } from "./client";
import type { ProgressResponse } from "./generated/ProgressResponse";
import { hubKeys } from "./keys";

export type { ProgressResponse };
export type { MachineProgress } from "./generated/MachineProgress";
export type { ToolStages } from "./generated/ToolStages";
export type { StageStatus } from "./generated/StageStatus";
export type { SourceCounts } from "./generated/SourceCounts";

export function getProgress() {
  return hubFetch<ProgressResponse>("/progress");
}

export function useProgressQuery() {
  return useQuery({
    queryKey: hubKeys.progress(),
    queryFn: getProgress,
    refetchInterval: ({ state }) =>
      state.data?.machines.some(({ status, usage, capture }) =>
        status === "online" && (usage.processed < usage.total || capture.processed < capture.total),
      ) ? 1_000 : 15_000,
  });
}

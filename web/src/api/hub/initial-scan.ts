import { useQuery } from "@tanstack/react-query";
import { hubFetch } from "./client";
import type { ScanProgress } from "./generated/ScanProgress";
import { hubKeys } from "./keys";

export type { ScanProgress };

export function scanning(scan?: ScanProgress | null) {
  return scan?.status === "discovering" || scan?.status === "scanning";
}

export function useInitialScanQuery() {
  return useQuery({
    queryKey: hubKeys.initialScan(),
    queryFn: () => hubFetch<ScanProgress | null>("/initial-scan"),
    staleTime: 0,
    refetchInterval: (query) => scanning(query.state.data) ? 500 : false,
  });
}

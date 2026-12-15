import { createContext, useContext } from "react";
import { useSearchParams } from "react-router-dom";
import { useConfigQuery } from "@/api/hub/config";
import { dimensions, type ActivityFilters } from "@/api/hub/types";
import { browserTimeZone, resolveTime } from "./time";

// Resolve a rolling window once for every chart and table on a page.
export const ActivityClock = createContext(Date.now());

export function clearBucket(params: URLSearchParams) {
  for (const key of ["bucket_start_us", "frozen_since_us", "frozen_until_us", "frozen_interval"])
    params.delete(key);
  return params;
}

export function useActivity() {
  const [params, setParams] = useSearchParams();
  const config = useConfigQuery().data?.config;
  const zone =
    typeof config?.reporting_time_zone === "string" && config.reporting_time_zone
      ? config.reporting_time_zone
      : browserTimeZone();
  const now = useContext(ActivityClock);
  const filters: ActivityFilters = resolveTime(params, zone, now);
  for (const key of dimensions) {
    const selected = params.getAll(key).filter(Boolean);
    if (selected.length) filters[key] = selected;
  }
  return { params, setParams, zone, filters };
}

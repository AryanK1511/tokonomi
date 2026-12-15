export type { TokenCounts } from "./generated/TokenCounts";
export type { ToolId } from "./generated/ToolId";

export const dimensions = ["tool", "machine_id", "project", "model", "provider", "subagents"] as const;
export type Measure = "tokens" | "cost";
export type Dimension = (typeof dimensions)[number];

export type ActivityFilters = Partial<Record<Dimension, string | string[]>> & {
  range?: string;
  since_us?: number;
  until_us?: number;
  interval?: string;
  time_zone?: string;
};

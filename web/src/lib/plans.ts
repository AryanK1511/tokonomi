import type { ToolId } from "@/api/hub/types";
import { NANODOLLARS_PER_USD } from "./format";

export type ProviderId = "anthropic" | "openai" | "google";

export interface PlanOption {
  id: string;
  tool: ToolId;
  provider: ProviderId;
  providerLabel: string;
  name: string;
  monthlyUsd: number | null;
  monthlyNanodollars: number | null;
  description: string;
}

export function providerForTool(tool: ToolId): ProviderId {
  switch (tool) {
    case "claude_code":
      return "anthropic";
    case "codex":
      return "openai";
    case "antigravity":
      return "google";
  }
}

export const BUNDLED_PLAN_CATALOG: Record<ToolId, PlanOption[]> = {
  claude_code: [
    {
      id: "free",
      tool: "claude_code",
      provider: "anthropic",
      providerLabel: "Anthropic",
      name: "Claude Free / Pay-as-you-go",
      monthlyUsd: 0,
      monthlyNanodollars: 0,
      description: "No flat subscription ($0/mo)",
    },
    {
      id: "pro",
      tool: "claude_code",
      provider: "anthropic",
      providerLabel: "Anthropic",
      name: "Claude Pro",
      monthlyUsd: 20,
      monthlyNanodollars: 20_000_000_000,
      description: "Individual plan ($20/mo)",
    },
    {
      id: "max",
      tool: "claude_code",
      provider: "anthropic",
      providerLabel: "Anthropic",
      name: "Claude Max",
      monthlyUsd: 100,
      monthlyNanodollars: 100_000_000_000,
      description: "Expanded usage tier ($100/mo)",
    },
    {
      id: "ultra",
      tool: "claude_code",
      provider: "anthropic",
      providerLabel: "Anthropic",
      name: "Claude Ultra",
      monthlyUsd: 200,
      monthlyNanodollars: 200_000_000_000,
      description: "Highest individual usage tier ($200/mo)",
    },
  ],
  codex: [
    {
      id: "free",
      tool: "codex",
      provider: "openai",
      providerLabel: "OpenAI",
      name: "OpenAI Free / Pay-as-you-go",
      monthlyUsd: 0,
      monthlyNanodollars: 0,
      description: "No flat subscription ($0/mo)",
    },
    {
      id: "go",
      tool: "codex",
      provider: "openai",
      providerLabel: "OpenAI",
      name: "ChatGPT Go",
      monthlyUsd: 8,
      monthlyNanodollars: 8_000_000_000,
      description: "Entry subscription ($8/mo)",
    },
    {
      id: "plus",
      tool: "codex",
      provider: "openai",
      providerLabel: "OpenAI",
      name: "ChatGPT Plus",
      monthlyUsd: 20,
      monthlyNanodollars: 20_000_000_000,
      description: "Standard Codex subscription ($20/mo)",
    },
    {
      id: "pro_100",
      tool: "codex",
      provider: "openai",
      providerLabel: "OpenAI",
      name: "ChatGPT Pro ($100)",
      monthlyUsd: 100,
      monthlyNanodollars: 100_000_000_000,
      description: "Pro tier ($100/mo)",
    },
    {
      id: "pro_200",
      tool: "codex",
      provider: "openai",
      providerLabel: "OpenAI",
      name: "ChatGPT Pro ($200)",
      monthlyUsd: 200,
      monthlyNanodollars: 200_000_000_000,
      description: "High-throughput Pro tier ($200/mo)",
    },
    {
      id: "pro_500",
      tool: "codex",
      provider: "openai",
      providerLabel: "OpenAI",
      name: "ChatGPT Pro ($500)",
      monthlyUsd: 500,
      monthlyNanodollars: 500_000_000_000,
      description: "Max-throughput Pro tier ($500/mo)",
    },
    {
      id: "business",
      tool: "codex",
      provider: "openai",
      providerLabel: "OpenAI",
      name: "ChatGPT Business",
      monthlyUsd: 20,
      monthlyNanodollars: 20_000_000_000,
      description: "Team seat ($20/mo)",
    },
  ],
  antigravity: [
    {
      id: "free",
      tool: "antigravity",
      provider: "google",
      providerLabel: "Google",
      name: "Google Free / Pay-as-you-go",
      monthlyUsd: 0,
      monthlyNanodollars: 0,
      description: "No flat subscription ($0/mo)",
    },
    {
      id: "ai_pro",
      tool: "antigravity",
      provider: "google",
      providerLabel: "Google",
      name: "Google AI Pro",
      monthlyUsd: 19.99,
      monthlyNanodollars: 19_990_000_000,
      description: "Individual Gemini / Antigravity tier ($19.99/mo)",
    },
    {
      id: "ai_ultra_5x",
      tool: "antigravity",
      provider: "google",
      providerLabel: "Google",
      name: "Google AI Ultra 5×",
      monthlyUsd: 99.99,
      monthlyNanodollars: 99_990_000_000,
      description: "Expanded Ultra tier ($99.99/mo)",
    },
    {
      id: "ai_ultra_20x",
      tool: "antigravity",
      provider: "google",
      providerLabel: "Google",
      name: "Google AI Ultra 20×",
      monthlyUsd: 199.99,
      monthlyNanodollars: 199_990_000_000,
      description: "Max capacity Ultra tier ($199.99/mo)",
    },
    {
      id: "enterprise",
      tool: "antigravity",
      provider: "google",
      providerLabel: "Google",
      name: "Google Enterprise",
      monthlyUsd: 30,
      monthlyNanodollars: 30_000_000_000,
      description: "Workspace enterprise tier ($30/mo)",
    },
  ],
};

export function resolvePlanPriceNanodollars(
  tool: ToolId,
  planId: string,
  customMonthlyUsd?: number | null,
): number | null {
  if (customMonthlyUsd !== undefined && customMonthlyUsd !== null && customMonthlyUsd > 0) {
    return Math.round(customMonthlyUsd * NANODOLLARS_PER_USD);
  }
  const match = BUNDLED_PLAN_CATALOG[tool].find((p) => p.id === planId);
  if (!match || !match.monthlyNanodollars || match.monthlyNanodollars <= 0) {
    return null;
  }
  return match.monthlyNanodollars;
}

export function resolvePlanLabel(
  tool: ToolId,
  planId: string,
  customMonthlyUsd?: number | null,
): string {
  const match = BUNDLED_PLAN_CATALOG[tool].find((p) => p.id === planId);
  if (customMonthlyUsd !== undefined && customMonthlyUsd !== null && customMonthlyUsd > 0) {
    return match ? `${match.name} ($${customMonthlyUsd}/mo)` : `Custom ($${customMonthlyUsd}/mo)`;
  }
  return match ? match.name : planId;
}

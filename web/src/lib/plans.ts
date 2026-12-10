import type { ToolId } from "@/api/types";
import { NANODOLLARS_PER_USD } from "./format";

export interface PlanOption {
  id: string;
  tool: ToolId;
  provider: string;
  name: string;
  monthlyUsd: number | null;
  description: string;
}

export const BUNDLED_PLAN_CATALOG: Record<ToolId, PlanOption[]> = {
  claude_code: [
    {
      id: "claude_pro",
      tool: "claude_code",
      provider: "Anthropic",
      name: "Claude Pro",
      monthlyUsd: 20,
      description: "Individual plan ($20/mo)",
    },
    {
      id: "claude_max_5x",
      tool: "claude_code",
      provider: "Anthropic",
      name: "Claude Max 5×",
      monthlyUsd: 100,
      description: "Expanded usage tier ($100/mo)",
    },
    {
      id: "claude_max_20x",
      tool: "claude_code",
      provider: "Anthropic",
      name: "Claude Max 20×",
      monthlyUsd: 200,
      description: "Highest individual usage tier ($200/mo)",
    },
    {
      id: "custom",
      tool: "claude_code",
      provider: "Anthropic",
      name: "Custom / Team Override",
      monthlyUsd: null,
      description: "Specify custom monthly USD",
    },
    {
      id: "none",
      tool: "claude_code",
      provider: "Anthropic",
      name: "Pay-as-you-go / None",
      monthlyUsd: 0,
      description: "API billing only (ROI hidden)",
    },
  ],
  codex: [
    {
      id: "chatgpt_plus",
      tool: "codex",
      provider: "OpenAI",
      name: "ChatGPT Plus",
      monthlyUsd: 20,
      description: "Standard Codex subscription ($20/mo)",
    },
    {
      id: "chatgpt_pro",
      tool: "codex",
      provider: "OpenAI",
      name: "ChatGPT Pro",
      monthlyUsd: 200,
      description: "High-throughput Pro tier ($200/mo)",
    },
    {
      id: "custom",
      tool: "codex",
      provider: "OpenAI",
      name: "Custom / Team Override",
      monthlyUsd: null,
      description: "Specify custom monthly USD",
    },
    {
      id: "none",
      tool: "codex",
      provider: "OpenAI",
      name: "Pay-as-you-go / None",
      monthlyUsd: 0,
      description: "API billing only (ROI hidden)",
    },
  ],
  antigravity: [
    {
      id: "google_ai_pro",
      tool: "antigravity",
      provider: "Google",
      name: "Google AI Pro",
      monthlyUsd: 20,
      description: "Individual Gemini / Antigravity tier ($20/mo)",
    },
    {
      id: "google_ai_ultra",
      tool: "antigravity",
      provider: "Google",
      name: "Google AI Ultra",
      monthlyUsd: 250,
      description: "Max capacity Ultra tier ($250/mo)",
    },
    {
      id: "custom",
      tool: "antigravity",
      provider: "Google",
      name: "Custom / Workspace Override",
      monthlyUsd: null,
      description: "Specify custom monthly USD",
    },
    {
      id: "none",
      tool: "antigravity",
      provider: "Google",
      name: "Pay-as-you-go / None",
      monthlyUsd: 0,
      description: "API billing only (ROI hidden)",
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
  if (!match || !match.monthlyUsd || match.monthlyUsd <= 0) {
    return null;
  }
  return match.monthlyUsd * NANODOLLARS_PER_USD;
}

export function resolvePlanLabel(
  tool: ToolId,
  planId: string,
  customMonthlyUsd?: number | null,
): string {
  const match = BUNDLED_PLAN_CATALOG[tool].find((p) => p.id === planId);
  if (planId === "custom" && customMonthlyUsd && customMonthlyUsd > 0) {
    return `Custom ($${customMonthlyUsd}/mo)`;
  }
  return match ? match.name : planId;
}

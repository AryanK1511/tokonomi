import type { TokenCounts, ToolId } from "@/api/hub/types";

export const NANODOLLARS_PER_USD = 1_000_000_000;

export const TOOL_META: Record<
  ToolId,
  {
    label: string;
    shortLabel: string;
    provider: string;
    color: string;
    softBg: string;
    borderColor: string;
  }
> = {
  claude_code: {
    label: "Claude Code",
    shortLabel: "Claude",
    provider: "Anthropic",
    color: "#D97757",
    softBg: "rgba(217, 119, 87, 0.14)",
    borderColor: "rgba(217, 119, 87, 0.35)",
  },
  codex: {
    label: "OpenAI Codex",
    shortLabel: "Codex",
    provider: "OpenAI",
    color: "#10B981",
    softBg: "rgba(16, 185, 129, 0.14)",
    borderColor: "rgba(16, 185, 129, 0.35)",
  },
  antigravity: {
    label: "Antigravity",
    shortLabel: "Antigravity",
    provider: "Google",
    color: "#818CF8",
    softBg: "rgba(129, 140, 248, 0.14)",
    borderColor: "rgba(129, 140, 248, 0.35)",
  },
};

export const ALL_TOOLS: ToolId[] = ["claude_code", "codex", "antigravity"];

export function sumTokens(tokens: TokenCounts): number {
  return (
    tokens.input_tokens +
    tokens.output_tokens +
    tokens.thinking_tokens +
    tokens.cache_read_tokens +
    tokens.cache_write_5m_tokens +
    tokens.cache_write_1h_tokens
  );
}

export function formatUsdFromNanodollars(nanodollars: number, decimals = 2): string {
  const usd = nanodollars / NANODOLLARS_PER_USD;
  if (usd > 0 && usd < 0.01 && decimals === 2) {
    return `$${usd.toFixed(4)}`;
  }
  return new Intl.NumberFormat("en-US", {
    style: "currency",
    currency: "USD",
    minimumFractionDigits: decimals,
    maximumFractionDigits: decimals,
  }).format(usd);
}

export function formatRoi(roiBps: number | null): string {
  if (roiBps === null || !Number.isFinite(roiBps)) {
    return "—";
  }
  return `${(roiBps / 10_000).toFixed(2)}×`;
}

export function formatPercentFromBps(bps: number): string {
  return `${(bps / 100).toFixed(1)}%`;
}

export function formatTokens(count: number): string {
  if (count >= 1_000_000_000) {
    return `${(count / 1_000_000_000).toFixed(2)}B`;
  }
  if (count >= 1_000_000) {
    return `${(count / 1_000_000).toFixed(2)}M`;
  }
  if (count >= 1_000) {
    return `${(count / 1_000).toFixed(1)}K`;
  }
  return new Intl.NumberFormat("en-US").format(count);
}

export function formatInteger(count: number): string {
  return new Intl.NumberFormat("en-US").format(count);
}

export function formatDuration(ms: number): string {
  if (ms < 1000) {
    return `${ms}ms`;
  }
  const totalSeconds = Math.floor(ms / 1000);
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  if (hours > 0) {
    return `${hours}h ${minutes}m`;
  }
  if (minutes > 0) {
    return `${minutes}m ${seconds}s`;
  }
  return `${seconds}s`;
}

export function formatRelativeTime(isoTimestamp: string | null, nowMs = Date.now()): string {
  if (!isoTimestamp) {
    return "—";
  }
  const thenMs = Date.parse(isoTimestamp);
  if (Number.isNaN(thenMs)) {
    return isoTimestamp;
  }
  const diffSec = Math.max(0, Math.floor((nowMs - thenMs) / 1000));
  if (diffSec < 60) {
    return `${diffSec}s ago`;
  }
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) {
    return `${diffMin}m ago`;
  }
  const diffHr = Math.floor(diffMin / 60);
  if (diffHr < 24) {
    return `${diffHr}h ago`;
  }
  const diffDays = Math.floor(diffHr / 24);
  return `${diffDays}d ago`;
}

export function shortProjectName(project: string | null): string {
  if (!project) {
    return "unattributed";
  }
  const cleaned = project.replace(/\/+$/, "");
  const parts = cleaned.split("/");
  return parts.length >= 2
    ? `${parts[parts.length - 2]}/${parts[parts.length - 1]}`
    : cleaned;
}

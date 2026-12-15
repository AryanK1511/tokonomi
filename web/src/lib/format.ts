import { exactInteger, formatMoney } from "./amounts";
import type { TokenCounts } from "@/api/hub/types";

export const NANODOLLARS_PER_USD = 1_000_000_000;

export function sumTokens(tokens: TokenCounts): number | bigint {
  const total = Object.values(tokens).reduce<bigint>((n, bucket) => n + BigInt(bucket), 0n);
  // Match the saturated u64 total reported by the Hub.
  const max = 18_446_744_073_709_551_615n;
  return exactInteger(total > max ? max : total);
}

export function formatUsdFromNanodollars(nanodollars: number | bigint, compact = false): string {
  const value = BigInt(nanodollars);
  const amount = formatMoney((value < 0n ? -value : value).toString());
  const sign = value < 0n ? "-" : "";
  return (
    sign + (compact && value % BigInt(NANODOLLARS_PER_USD) === 0n ? amount.slice(0, -3) : amount)
  );
}

export function formatApiValue(nanodollars: number | bigint, unpriced: number, events: number) {
  if (unpriced > 0 && unpriced === events) return "Unavailable";
  const value = formatUsdFromNanodollars(nanodollars);
  return unpriced > 0 ? value + " (partial)" : value;
}

function scaled(value: number | bigint, unit: bigint, digits: number, ties: "up" | "even" = "up") {
  const precision = 10n ** BigInt(digits);
  const numerator = BigInt(value) * precision;
  const whole = numerator / unit;
  const twiceRemainder = (numerator % unit) * 2n;
  const roundTieUp = ties === "up" || whole % 2n === 1n;
  const rounded =
    twiceRemainder > unit || (twiceRemainder === unit && roundTieUp) ? whole + 1n : whole;
  return String(rounded / precision) + "." + String(rounded % precision).padStart(digits, "0");
}

export function formatRoi(roiBps: number | bigint | null): string {
  if (roiBps === null || (typeof roiBps === "number" && !Number.isInteger(roiBps))) return "—";
  return scaled(roiBps, 10_000n, 2, "even") + "×";
}

export function formatPercentFromBps(bps: number): string {
  return scaled(bps, 100n, 1) + "%";
}

export function formatTokens(count: number | bigint): string {
  if (count >= 1_000_000_000) return scaled(count, 1_000_000_000n, 2) + "B";
  if (count >= 1_000_000) return scaled(count, 1_000_000n, 2) + "M";
  if (count >= 1_000) return scaled(count, 1_000n, 1) + "K";
  return formatInteger(count);
}

const integer = new Intl.NumberFormat("en-US");

export function formatInteger(count: number | bigint): string {
  return integer.format(count);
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
  return parts.length >= 2 ? `${parts[parts.length - 2]}/${parts[parts.length - 1]}` : cleaned;
}

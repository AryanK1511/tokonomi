import { tools } from "./samples";

export const series = tools.slice(0, 3);
export const tokens = [7.3, 9.2, 5.2, 12.7, 10.6, 7.4, 4.5, 15, 15.7, 13, 10.8, 18.6, 15, 15.713];
export const sum = (values: number[]) => values.reduce((a, b) => a + b, 0);
export const shares = tokens.map((_, i) => {
  const claude = 0.36 + 0.05 * (i % 6);
  const codex = 0.38 - 0.035 * (i % 4);
  return [claude, codex, 1 - claude - codex];
});
const weights = tokens.map((n, i) => n * (1 + Math.sin(i * 1.7) * 0.26));
export const estimates = weights.map((n) => (n * 977.06) / sum(weights));

// Allocate the last hundredths to the largest remainders so displayed rows add up.
export function breakdown(day: number, total: number) {
  const raw = shares[day].map((x) => x * total * 100);
  const parts = raw.map(Math.floor);
  const remaining = Math.round(total * 100) - sum(parts);
  const order = [0, 1, 2].sort((a, b) => raw[b] - parts[b] - (raw[a] - parts[a]));
  for (const i of order.slice(0, remaining)) parts[i]++;
  return parts.map((n) => n / 100);
}

export const millions = (value: number) => value.toFixed(2) + "M";
export const dollars = (value: number) => "$" + value.toFixed(2);
export const date = (day: number) => "Dec " + (day + 2);

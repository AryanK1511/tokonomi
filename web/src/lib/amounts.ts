// Convert decimal form inputs without floating-point multiplication or exponent notation.
export function parseAmount(input: string, digits = 9): string | null {
  if (!/^\d+(\.\d+)?$/.test(input) || input.length > 40) return null;
  const [whole, fraction = ""] = input.split(".");
  if (fraction.length > digits) return null;
  const value = BigInt(whole + fraction.padEnd(digits, "0"));
  return value <= 18_446_744_073_709_551_615n ? value.toString() : null;
}

export function exactInteger(digits: string | bigint): number | bigint {
  const value = Number(digits);
  return Number.isSafeInteger(value) ? value : BigInt(digits);
}

export function decimalAmount(units: string, digits = 9) {
  const value = units.padStart(digits + 1, "0");
  const decimal = value.slice(-digits).replace(/0+$/, "");
  return value.slice(0, -digits) + (decimal ? "." + decimal : "");
}

export function formatMoney(nanodollars: string | null) {
  if (nanodollars == null) return "Unavailable";
  const signed = BigInt(nanodollars);
  const value = signed < 0n ? -signed : signed;
  if (value > 0n && value < 10_000_000n) return signed < 0n ? ">-$0.01" : "<$0.01";
  const cents = (value + 5_000_000n) / 10_000_000n;
  const prefix = signed < 0n ? "-$" : "$";
  return prefix + (cents / 100n).toLocaleString("en-US") + "." + String(cents % 100n).padStart(2, "0");
}

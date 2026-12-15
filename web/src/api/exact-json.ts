import json from "core-js-pure/es/json";

// Read the source literal for integers beyond the safe range of JS numbers.

export function parseExactJson(text: string): unknown {
  return json.parse(text, (key, value, { source }) => {
    if (typeof value !== "number" || source == null) return value;
    if (Number.isSafeInteger(value)) return value;
    if (/^-?\d+$/.test(source)) return BigInt(source);
    throw new SyntaxError("Expected an integer for " + key);
  });
}

export function stringifyExactJson(value: unknown): string {
  return json.stringify(value, (_, v) => (typeof v === "bigint" ? json.rawJSON(String(v)) : v), 2);
}

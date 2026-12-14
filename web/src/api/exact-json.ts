import json from "core-js-pure/es/json";

// Preserve the JSON number literal before conversion to a JS double. Config data
// is cloned by form editors, so keep editable values as strings or primitives.
export function parseExactJson(text: string): unknown {
  return parseIntegers(text, true);
}

export function parseMetricsJson(text: string): unknown {
  return parseIntegers(text, false);
}

function parseIntegers(text: string, config: boolean): unknown {
  return json.parse(text, (key, value, { source }) => {
    if (typeof value !== "number" || source == null) return value;
    if (config && key === "custom_monthly_usd") return source;
    if (Number.isSafeInteger(value)) return value;
    if (/^-?\d+$/.test(source)) return BigInt(source);
    throw new SyntaxError("Expected an integer for " + key);
  });
}

export function stringifyExactJson(value: unknown): string {
  return json.stringify(value, (_, v) => (typeof v === "bigint" ? json.rawJSON(String(v)) : v), 2);
}

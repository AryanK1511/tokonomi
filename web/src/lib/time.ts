export const intervals = ["auto", "minute", "hour", "day", "week", "month"] as const;

export const presets = {
  "15m": "Last 15 minutes",
  "1h": "Last hour",
  "24h": "Last 24 hours",
  "7d": "Last 7 days",
  "30d": "Last 30 days",
  "90d": "Last 90 days",
  today: "Today",
  yesterday: "Yesterday",
  this_week: "This week",
  this_month: "This month",
  previous_month: "Previous month",
  this_year: "This year",
  all: "All time",
} as const;

export function browserTimeZone(): string {
  return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
}

const formatters = new Map<string, Intl.DateTimeFormat>();

function formatter(zone: string, options: Intl.DateTimeFormatOptions) {
  const key = zone + JSON.stringify(options);
  let format = formatters.get(key);
  if (!format) {
    format = new Intl.DateTimeFormat("en-US", { timeZone: zone, hourCycle: "h23", ...options });
    formatters.set(key, format);
  }
  return format;
}

const clock = { hour: "2-digit", minute: "2-digit" } as const;
const date = { month: "short", day: "numeric" } as const;
const dayMs = 86_400_000;

export function localInput(ms: number, zone: string): string {
  const parts = formatter(zone, {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    ...clock,
  }).formatToParts(ms);
  const { year, month, day, hour, minute } = Object.fromEntries(
    parts.map(({ type, value }) => [type, value]),
  );
  return `${year}-${month}-${day}T${hour}:${minute}`;
}

// Try the UTC offsets on both sides of a transition. Round-tripping distinguishes
// an ordinary wall time from a skipped minute (no matches) or repeated minute (two).
function candidates(wallMs: number, zone: string) {
  const instants = [wallMs - dayMs, wallMs, wallMs + dayMs].map(
    (sample) => wallMs + sample - Date.parse(localInput(sample, zone) + "Z"),
  );
  return [...new Set(instants)].sort((a, b) => a - b);
}

export function localInstants(input: string, zone: string): number[] {
  const wallMs = Date.parse(input + "Z");
  if (!Number.isSafeInteger(wallMs * 1000)) return [];
  return candidates(wallMs, zone).filter((ms) => localInput(ms, zone) === input);
}

function calendarDay(zone: string, now: number) {
  // UTC arithmetic here advances Gregorian dates, never 24 hours in the target zone.
  const cursor = new Date(localInput(now, zone).slice(0, 10) + "T00:00Z");
  const startOfDay = () => {
    const midnight = cursor.toISOString().slice(0, 16);
    // Some zones advance their clocks at midnight. Use the first valid local time.
    const first = candidates(cursor.getTime(), zone).find((ms) => localInput(ms, zone) >= midnight);
    if (first === undefined) throw new RangeError("Invalid calendar boundary");
    return first * 1000;
  };
  return { cursor, startOfDay };
}

export function currentDay(zone: string, now: number) {
  const { cursor, startOfDay } = calendarDay(zone, now);
  const since_us = startOfDay();
  cursor.setUTCDate(cursor.getUTCDate() + 1);
  return { since_us, until_us: startOfDay() };
}

function calendarBounds(range: string, zone: string, now: number) {
  const { cursor, startOfDay } = calendarDay(zone, now);
  let until_us = now * 1000;
  if (range === "yesterday") {
    until_us = startOfDay();
    cursor.setUTCDate(cursor.getUTCDate() - 1);
  } else if (range === "this_week") {
    cursor.setUTCDate(cursor.getUTCDate() - ((cursor.getUTCDay() + 6) % 7));
  } else if (range === "this_year") {
    cursor.setUTCMonth(0, 1);
  } else if (range === "this_month" || range === "previous_month") {
    cursor.setUTCDate(1);
    if (range === "previous_month") {
      until_us = startOfDay();
      cursor.setUTCMonth(cursor.getUTCMonth() - 1);
    }
  }
  const since_us = startOfDay();
  return { since_us, until_us: Math.max(since_us + 1, until_us) };
}

export function durationUs(value: string): number | undefined {
  const match = /^(\d+(?:\.\d+)?)([mhd])$/.exec(value);
  if (!match) return;
  const unit = match[2] === "m" ? 60_000 : match[2] === "h" ? 3_600_000 : dayMs;
  const us = Math.round(Number(match[1]) * unit * 1000);
  return Number.isSafeInteger(us) && us > 0 ? us : undefined;
}

export function absoluteBounds(params: URLSearchParams, prefix = "") {
  const since = params.get(prefix + "since_us");
  const until = params.get(prefix + "until_us");
  if (!since || !until) return;
  const since_us = Number(since);
  const until_us = Number(until);
  if (Number.isSafeInteger(since_us) && Number.isSafeInteger(until_us) && since_us < until_us) {
    return { since_us, until_us };
  }
}

export type ResolvedTime = {
  since_us?: number;
  until_us?: number;
  range?: string;
  interval: (typeof intervals)[number];
  time_zone: string;
};

export function resolveTime(params: URLSearchParams, zone: string, nowMs: number): ResolvedTime {
  const common = {
    interval: intervals.find((i) => i === params.get("interval")) ?? "auto",
    time_zone: browserTimeZone(),
  };
  const frozen = params.has("bucket_start_us") ? absoluteBounds(params, "frozen_") : undefined;
  if (frozen)
    common.interval = intervals.find((i) => i === params.get("frozen_interval")) ?? common.interval;
  const fixed = frozen ?? absoluteBounds(params);
  if (fixed) return { ...common, ...fixed };
  const range = params.get("range") ?? "30d";
  if (["24h", "7d", "30d", "90d", "all"].includes(range)) return { ...common, range };
  const duration = durationUs(range);
  if (duration) {
    const until_us = nowMs * 1000;
    return { ...common, since_us: until_us - duration, until_us };
  }
  if (Object.hasOwn(presets, range)) return { ...common, ...calendarBounds(range, zone, nowMs) };
  return { ...common, range: "30d" };
}

export function formatTimestamp(iso: string, zone: string): string {
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return "—";
  return formatter(zone, {
    ...date,
    year: "numeric",
    ...clock,
    second: "2-digit",
    timeZoneName: "shortOffset",
  }).format(ms);
}

function clockWithOffset(ms: number, zone: string): Intl.DateTimeFormatOptions {
  const repeated = localInstants(localInput(ms, zone), zone).length > 1;
  return { ...clock, timeZoneName: repeated ? "shortOffset" : undefined };
}

export function axisTickFormatter(startUs: number, spanUs: number, stepUs: number, zone: string) {
  const step = stepUs / 1000;
  const longRange = spanUs > 365 * dayMs * 1000;
  const days = formatter(zone, longRange ? { month: "short", year: "2-digit" } : date);
  return (offsetUs: number) => {
    const ms = Math.floor((startUs + offsetUs) / 1000);
    const day = days.format(ms);
    if (longRange) return day;
    const sameDay = offsetUs > 0 && days.format(ms - step) === day;
    // Even ticks 24 hours apart can share a date when clocks fall back.
    if (step >= dayMs && !sameDay && days.format(ms + step) !== day) return day;
    const time = formatter(zone, {
      ...clockWithOffset(ms, zone),
      second: step < 60_000 ? "2-digit" : undefined,
    }).format(ms);
    return sameDay ? time : time + "\n" + day;
  };
}

export function formatBucket(us: number, interval: string, zone: string): string {
  const ms = Math.floor(us / 1000);
  if (interval === "month") return formatter(zone, { month: "short", year: "numeric" }).format(ms);
  if (interval !== "hour" && interval !== "minute") return formatter(zone, date).format(ms);
  return formatter(zone, { ...date, ...clockWithOffset(ms, zone) }).format(ms);
}

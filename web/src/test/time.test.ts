import { describe, expect, it } from "vitest";
import { axisTickFormatter, browserTimeZone, formatBucket, formatTimestamp, resolveTime } from "@/lib/time";

const zone = "America/Toronto";
const ms = Date.parse("2026-03-09T14:30:00Z");
const us = (iso: string) => Date.parse(iso) * 1000;
const resolve = (query: string, now = ms, reportZone = zone) =>
  resolveTime(new URLSearchParams(query), reportZone, now);

describe("reporting windows", () => {
  // Covers: R-TIME-3 R-TIME-5
  it("defaults to the Hub's 30-day range, automatic intervals and the browser zone", () => {
    expect(browserTimeZone()).toBe(Intl.DateTimeFormat().resolvedOptions().timeZone);
    expect(resolve("")).toEqual({ range: "30d", interval: "auto", time_zone: browserTimeZone() });
    for (const range of ["24h", "7d", "30d", "90d", "all"]) {
      expect(resolve(`range=${range}&interval=day`)).toEqual({
        range,
        interval: "day",
        time_zone: browserTimeZone(),
      });
    }
  });

  // Covers: R-TIME-3 R-TIME-4 R-NAV-3
  it.each([
    ["15m", 15],
    ["1h", 60],
    ["42m", 42],
    ["3h", 180],
    ["12d", 12 * 1440],
  ] as const)("keeps %s relative when restoring a URL at a different time", (range, minutes) => {
    for (const now of [ms, ms + 900_000]) {
      expect(resolve(`range=${range}`, now)).toEqual({
        since_us: (now - minutes * 60_000) * 1000,
        until_us: now * 1000,
        interval: "auto",
        time_zone: browserTimeZone(),
      });
    }
  });

  // Covers: R-TIME-3 R-TIME-5
  it("uses local calendar boundaries, Monday weeks and the actual length of each day", () => {
    const check = (range: string, start: string, end: string) => {
      expect(resolve(`range=${range}`)).toEqual({
        since_us: us(start),
        until_us: us(end),
        interval: "auto",
        time_zone: browserTimeZone(),
      });
    };
    check("today", "2026-03-09T04:00:00Z", "2026-03-09T14:30:00Z");
    check("yesterday", "2026-03-08T05:00:00Z", "2026-03-09T04:00:00Z");
    check("this_month", "2026-03-01T05:00:00Z", "2026-03-09T14:30:00Z");
    check("this_year", "2026-01-01T05:00:00Z", "2026-03-09T14:30:00Z");
    check("previous_month", "2026-02-01T05:00:00Z", "2026-03-01T05:00:00Z");
    const january = resolve("range=this_year", Date.parse("2027-01-01T03:00:00Z"));
    expect(january.since_us).toBe(us("2026-01-01T05:00:00Z"));
    const sunday = Date.parse("2026-03-08T23:30:00Z");
    expect(resolve("range=this_week", sunday).since_us).toBe(us("2026-03-02T05:00:00Z"));
    const fall = resolve("range=yesterday", Date.parse("2026-11-02T08:00:00Z"));
    expect(fall).toMatchObject({
      since_us: us("2026-11-01T04:00:00Z"),
      until_us: us("2026-11-02T05:00:00Z"),
    });
    expect(resolve("range=today", ms, "Asia/Kathmandu").since_us).toBe(us("2026-03-08T18:15:00Z"));
  });

  // Covers: R-NAV-3 R-TIME-4 R-TIME-6
  it("keeps exact absolute and frozen spike bounds until the user edits them", () => {
    const bounds = { since_us: 1710000000000001, until_us: 1710000000000007 };
    const fixed = `since_us=${bounds.since_us}&until_us=${bounds.until_us}`;
    const frozen = `range=7d&bucket_start_us=1710000000000002&frozen_since_us=${bounds.since_us}&frozen_until_us=${bounds.until_us}`;
    for (const query of [fixed, frozen]) {
      expect(resolve(`${query}&interval=hour`, ms + 1_234_567)).toEqual({
        ...bounds,
        interval: "hour",
        time_zone: browserTimeZone(),
      });
    }
  });

  // Covers: R-TIME-5 R-TIME-6
  it("labels intraday ticks and date changes in the Reporting Time Zone", () => {
    const start = us("2026-12-08T05:00:00Z");
    const hour = 3_600_000_000;
    const tick = axisTickFormatter(start, 48 * hour, 6 * hour, zone);
    expect(tick(0)).toBe("00:00\nDec 8");
    expect(tick(6 * hour)).toBe("06:00");
    expect(tick(24 * hour)).toBe("00:00\nDec 9");
    expect(axisTickFormatter(start, 72 * hour, 9 * hour, zone)(27 * hour)).toBe("03:00\nDec 9");
    expect(axisTickFormatter(start, 72 * hour, 24 * hour, zone)(24 * hour)).toBe("Dec 9");
    expect(axisTickFormatter(start, 24 * 400 * hour, 24 * 50 * hour, zone)(0)).toMatch(/^Dec .*26$/);
    expect(axisTickFormatter(start, 120_000_000, 15_000_000, zone)(15_000_000)).toBe("00:00:15");
  });

  // Covers: R-TIME-5
  it("disambiguates both occurrences of the fall-back hour by UTC offset", () => {
    const start = us("2026-11-01T04:00:00Z");
    const day = 86_400_000_000;
    const daily = axisTickFormatter(start, 3 * day, day, zone);
    expect(daily(0)).toBe("00:00\nNov 1");
    expect(daily(day)).toBe("23:00");
    for (const [iso, expected] of [
      ["2026-11-01T05:30:00Z", /GMT-0?4/],
      ["2026-11-01T06:30:00Z", /GMT-0?5/],
    ] as const) {
      for (const label of [
        formatTimestamp(iso, zone),
        formatBucket(us(iso), "hour", zone),
        axisTickFormatter(start, 8 * 3_600_000_000, 3_600_000_000, zone)(us(iso) - start),
      ]) {
        expect(label).toMatch(/1:30/);
        expect(label).toMatch(expected);
      }
    }
    expect(formatBucket(us("2026-05-01T00:00:00Z"), "month", zone)).toMatch(/Apr.*2026/);
  });
});

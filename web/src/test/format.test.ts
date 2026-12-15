import { describe, expect, it } from "vitest";
import {
  formatApiValue,
  formatDuration,
  formatPercentFromBps,
  formatTokens,
  formatUsdFromNanodollars,
  NANODOLLARS_PER_USD,
  shortProjectName,
  sumTokens,
} from "@/lib/format";

describe("format helpers", () => {
  it("formats exact nanodollar values into USD strings", () => {
    expect(formatUsdFromNanodollars(0)).toBe("$0.00");
    expect(formatUsdFromNanodollars(200 * NANODOLLARS_PER_USD)).toBe("$200.00");
    expect(formatUsdFromNanodollars(142_850_000_000)).toBe("$142.85");
    expect(formatUsdFromNanodollars(4_200_000)).toBe("<$0.01");
    expect(formatUsdFromNanodollars(1)).toBe("<$0.01");
    expect(formatUsdFromNanodollars(-1)).toBe(">-$0.01");
    expect(formatUsdFromNanodollars(-10_000_000)).toBe("-$0.01");
    expect(formatUsdFromNanodollars(9_999_999n)).toBe("<$0.01");
    expect(formatUsdFromNanodollars(10_000_000n)).toBe("$0.01");
    expect(formatUsdFromNanodollars(0n, true)).toBe("$0.00");
    expect(formatUsdFromNanodollars(500_000_000, true)).toBe("$0.50");
    expect(formatUsdFromNanodollars(20 * NANODOLLARS_PER_USD, true)).toBe("$20");
  });

  it("distinguishes partial estimates and missing prices from known zero", () => {
    expect(formatApiValue(0, 3, 3)).toBe("Unavailable");
    expect(formatApiValue(1, 1, 3)).toBe("<$0.01 (partial)");
    expect(formatApiValue(0, 0, 3)).toBe("$0.00");
  });

  it("formats percentage shares from basis points", () => {
    expect(formatPercentFromBps(8245)).toBe("82.5%");
  });

  it("sums token counts beyond the safe integer range", () => {
    expect(
      sumTokens({
        input_tokens: 9_007_199_254_740_991,
        output_tokens: 2,
        thinking_tokens: 0,
        cache_read_tokens: 0,
        cache_write_5m_tokens: 0,
        cache_write_1h_tokens: 0,
      }),
    ).toBe(9_007_199_254_740_993n);
  });

  it("formats compact tokens, durations, and project paths", () => {
    expect(formatTokens(950)).toBe("950");
    expect(formatTokens(14_250)).toBe("14.3K");
    expect(formatTokens(3_388_400)).toBe("3.39M");
    expect(formatTokens(1_500_000_000)).toBe("1.50B");

    expect(formatDuration(450)).toBe("450ms");
    expect(formatDuration(92_000)).toBe("1m 32s");
    expect(formatDuration(3_720_000)).toBe("1h 2m");

    expect(shortProjectName("/Users/aryank/dev/tokonomi/")).toBe("dev/tokonomi");
    expect(shortProjectName(null)).toBe("unattributed");
    expect(
      sumTokens({
        input_tokens: 10,
        output_tokens: 20,
        thinking_tokens: 30,
        cache_read_tokens: 40,
        cache_write_5m_tokens: 50,
        cache_write_1h_tokens: 60,
      }),
    ).toBe(210);
  });
});

import { hubFixture } from "./hub-fixture";
import { describe, expect, it } from "vitest";
import {
  formatApiValue,
  formatDuration,
  formatPercentFromBps,
  formatRoi,
  formatTokens,
  formatUsdFromNanodollars,
  NANODOLLARS_PER_USD,
  shortProjectName,
  sumTokens,
} from "@/lib/format";
import { plansForProvider } from "@/lib/plans";

describe("format helpers", () => {
  it("formats exact nanodollar values into USD strings", () => {
    expect(formatUsdFromNanodollars(0)).toBe("$0.00");
    expect(formatUsdFromNanodollars(200 * NANODOLLARS_PER_USD)).toBe("$200.00");
    expect(formatUsdFromNanodollars(142_850_000_000)).toBe("$142.85");
    expect(formatUsdFromNanodollars(4_200_000)).toBe("$0.0042");
    expect(formatUsdFromNanodollars(1)).toBe("$0.000000001");
    expect(formatUsdFromNanodollars(-1)).toBe("-$0.000000001");
    expect(formatUsdFromNanodollars(500_000_000, true)).toBe("$0.50");
    expect(formatUsdFromNanodollars(20 * NANODOLLARS_PER_USD, true)).toBe("$20");
  });

  it("distinguishes partial estimates and missing prices from known zero", () => {
    expect(formatApiValue(0, 3, 3)).toBe("Unavailable");
    expect(formatApiValue(1, 1, 3)).toBe("$0.000000001 (partial)");
    expect(formatApiValue(0, 0, 3)).toBe("$0.00");
  });

  it("formats basis point ROI and handles null unconfigured plans", () => {
    expect(formatRoi(null)).toBe("—");
    expect(formatRoi(10_000)).toBe("1.00×");
    expect(formatRoi(25_714)).toBe("2.57×");
    expect(formatPercentFromBps(8245)).toBe("82.5%");
  });

  it("rounds displayed ROI ties to even without converting the basis points to a double", () => {
    for (const bps of [35_250n, 35_250]) expect(formatRoi(bps)).toBe("3.52×");
    for (const bps of [35_350n, 35_350]) expect(formatRoi(bps)).toBe("3.54×");
    expect(formatRoi(35_251)).toBe("3.53×");
    expect(formatRoi(18_446_744_073_709_551_615n)).toBe("1844674407370955.16×");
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

describe("bundled plan catalog", () => {
  // Covers: R-VIEW-18 R-STYLE-3
  it("uses the Hub catalog for each provider and retains exact price strings", () => {
    const { plans } = hubFixture.getIntegrations();
    const price = (provider: string, id: string) =>
      plansForProvider(plans, provider).find((plan) => plan.id === id)?.monthlyUsd;
    expect(plansForProvider(plans, "anthropic")).toHaveLength(4);
    expect(price("anthropic", "ultra")).toBe("200");
    expect(price("openai", "plus")).toBe("20");
    expect(price("google", "ai_ultra_20x")).toBe("199.99");
    expect(price("anthropic", "free")).toBe("0");
    expect(price("anthropic", "missing")).toBeUndefined();
    expect(
      plansForProvider([{ provider: "m", plan: "tiny", monthly_nanodollars: 1 }], "m")[0]
        .monthlyUsd,
    ).toBe("0.000000001");
  });
});

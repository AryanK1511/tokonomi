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
import { plansForProvider, resolvePlanLabel, resolvePlanPriceNanodollars } from "@/lib/plans";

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
  it("resolves built-in plans matching spec/config.md and custom monthly USD overrides", () => {
    const { integrations, plans } = hubFixture.getIntegrations();
    const plansFor = (tool: string) =>
      plansForProvider(plans, integrations.find((i) => i.id === tool)?.subscription_provider ?? "");
    expect(plansFor("claude_code").length).toBe(4);
    expect(resolvePlanPriceNanodollars(plansFor("claude_code"), "ultra")).toBe(
      200 * NANODOLLARS_PER_USD,
    );
    expect(resolvePlanPriceNanodollars(plansFor("codex"), "plus")).toBe(20 * NANODOLLARS_PER_USD);
    expect(resolvePlanPriceNanodollars(plansFor("antigravity"), "ai_ultra_20x")).toBe(
      199_990_000_000,
    );
    expect(resolvePlanPriceNanodollars(plansFor("claude_code"), "free")).toBeNull();
    expect(resolvePlanPriceNanodollars(plansFor("claude_code"), "max", 150)).toBe(
      150 * NANODOLLARS_PER_USD,
    );
    expect(resolvePlanLabel(plansFor("claude_code"), "custom", 150)).toBe("Custom ($150/mo)");
  });
});

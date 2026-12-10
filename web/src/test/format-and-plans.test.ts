import { describe, expect, it } from "vitest";
import {
  formatDuration,
  formatPercentFromBps,
  formatRoi,
  formatTokens,
  formatUsdFromNanodollars,
  NANODOLLARS_PER_USD,
  shortProjectName,
  sumTokens,
} from "@/lib/format";
import {
  BUNDLED_PLAN_CATALOG,
  resolvePlanLabel,
  resolvePlanPriceNanodollars,
} from "@/lib/plans";

describe("format helpers", () => {
  it("formats exact nanodollar values into USD strings", () => {
    expect(formatUsdFromNanodollars(0)).toBe("$0.00");
    expect(formatUsdFromNanodollars(200 * NANODOLLARS_PER_USD)).toBe("$200.00");
    expect(formatUsdFromNanodollars(142_850_000_000)).toBe("$142.85");
    expect(formatUsdFromNanodollars(4_200_000)).toBe("$0.0042");
  });

  it("formats basis point ROI and handles null unconfigured plans", () => {
    expect(formatRoi(null)).toBe("—");
    expect(formatRoi(10_000)).toBe("1.00×");
    expect(formatRoi(25_714)).toBe("2.57×");
    expect(formatPercentFromBps(8245)).toBe("82.5%");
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
  it("resolves built-in plans and custom monthly USD overrides", () => {
    expect(BUNDLED_PLAN_CATALOG.claude_code.length).toBeGreaterThanOrEqual(4);
    expect(resolvePlanPriceNanodollars("claude_code", "claude_max_20x")).toBe(
      200 * NANODOLLARS_PER_USD,
    );
    expect(resolvePlanPriceNanodollars("codex", "chatgpt_plus")).toBe(
      20 * NANODOLLARS_PER_USD,
    );
    expect(resolvePlanPriceNanodollars("antigravity", "google_ai_ultra")).toBe(
      250 * NANODOLLARS_PER_USD,
    );
    expect(resolvePlanPriceNanodollars("claude_code", "none")).toBeNull();
    expect(resolvePlanPriceNanodollars("claude_code", "custom", 150)).toBe(
      150 * NANODOLLARS_PER_USD,
    );
    expect(resolvePlanLabel("claude_code", "custom", 150)).toBe("Custom ($150/mo)");
  });
});

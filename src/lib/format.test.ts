import { describe, expect, it } from "vitest";
import {
  buildSummaryText,
  clampUsedPct,
  evaluateFreshness,
  evaluateSeverity,
  formatShortReset,
  shouldShowExtraTokensInline,
} from "./format";
import { ProviderDetection, ProviderSnapshot } from "../types";

describe("format utilities", () => {
  const nowMs = Date.parse("2026-12-23T06:00:00Z");

  it("clamps used percentages cleanly", () => {
    expect(clampUsedPct(42.4)).toBe(42);
    expect(clampUsedPct(99.6)).toBe(100);
    expect(clampUsedPct(-5)).toBe(0);
    expect(clampUsedPct(120)).toBe(100);
    expect(clampUsedPct(Number.NaN)).toBe(0);
  });

  it("evaluates severity thresholds (75% warn, 90% critical)", () => {
    expect(evaluateSeverity(74, 75, 90)).toBe("normal");
    expect(evaluateSeverity(75, 75, 90)).toBe("warn");
    expect(evaluateSeverity(89, 75, 90)).toBe("warn");
    expect(evaluateSeverity(90, 75, 90)).toBe("critical");
    expect(evaluateSeverity(100, 75, 90)).toBe("critical");
  });

  it("formats short countdown including worst-case widths (23h59m, 12/31)", () => {
    expect(formatShortReset("2026-12-23T05:59:50Z", "--", nowMs)).toBe("now");
    expect(formatShortReset("2026-12-23T06:45:00Z", "--", nowMs)).toBe("45m");
    expect(formatShortReset("2026-12-23T10:12:00Z", "--", nowMs)).toBe("4h12m");
    expect(formatShortReset("2026-12-24T05:59:00Z", "--", nowMs)).toBe("23h59m");
    expect(formatShortReset("2026-12-31T06:00:00Z", "--", nowMs)).toMatch(/^\d{1,2}\/\d{1,2}$/);
    expect(formatShortReset(undefined, "12/31", nowMs)).toBe("12/31");
    expect(formatShortReset(undefined, "", nowMs)).toBe("--");
  });

  it("regression: formats same-day JST 7d reset (16:35 -> 19:38 JST) as 3h03m and year rollover cleanly", () => {
    const jst1635 = Date.parse("2026-12-23T16:35:00+09:00");
    expect(formatShortReset("2026-12-23T19:38:00+09:00", "--", jst1635)).toBe("3h03m");
    expect(formatShortReset("2026-12-23T16:38:00+09:00", "--", jst1635)).toBe("3m");

    const dec31 = Date.parse("2026-12-31T23:00:00+09:00");
    const jan2 = formatShortReset("2027-01-02T10:00:00+09:00", "--", dec31);
    expect(jan2).toMatch(/^1\/[12]$/);
  });

  it("detects staleness at the 4-hour boundary", () => {
    const fresh = evaluateFreshness("2026-12-23T02:01:00Z", nowMs, 4);
    expect(fresh?.isStale).toBe(false);

    const stale = evaluateFreshness("2026-12-23T02:00:00Z", nowMs, 4);
    expect(stale?.isStale).toBe(true);
    expect(stale?.ageLabel).toBe("4時間前");
  });

  it("hides Muse extra tokens inline when empty or none", () => {
    expect(shouldShowExtraTokensInline(undefined)).toBe(false);
    expect(shouldShowExtraTokensInline("")).toBe(false);
    expect(shouldShowExtraTokensInline("なし")).toBe(false);
    expect(shouldShowExtraTokensInline("None")).toBe(false);
    expect(shouldShowExtraTokensInline("0")).toBe(false);
    expect(shouldShowExtraTokensInline("1.2M")).toBe(true);
    expect(shouldShowExtraTokensInline("50万")).toBe(true);
  });

  it("builds plain-text summary without emoji", () => {
    const providers: ProviderDetection[] = [
      {
        providerId: "antigravity",
        displayName: "Antigravity",
        installed: true,
        activeNow: true,
        detectedPaths: [],
        recommendedMode: "cli",
        supportsWebviewSync: false,
        supportsLocalFetch: true,
        summary: "ok",
      },
      {
        providerId: "muse",
        displayName: "Muse",
        installed: true,
        activeNow: false,
        detectedPaths: [],
        recommendedMode: "webview",
        supportsWebviewSync: true,
        supportsLocalFetch: false,
        summary: "ok",
      },
    ];
    const snapshots: Record<string, ProviderSnapshot> = {
      antigravity: {
        providerId: "antigravity",
        displayName: "Antigravity",
        ok: true,
        sourceMode: "cli",
        updatedAt: "2026-12-23T05:50:00Z",
        metrics: [
          {
            id: "g_5h",
            shortLabel: "G 5h",
            fullLabel: "Gemini 5h",
            usedPct: 12,
            resetAt: "2026-12-23T10:12:00Z",
            resetLabel: "4h12m",
          },
        ],
        needsUserSync: false,
      },
      muse: {
        providerId: "muse",
        displayName: "Muse",
        ok: true,
        sourceMode: "webview",
        updatedAt: "2026-12-23T05:50:00Z",
        metrics: [
          {
            id: "7d",
            shortLabel: "7d",
            fullLabel: "Weekly",
            usedPct: 35,
            resetLabel: "12/31",
          },
        ],
        extraTokens: "1.2M",
        needsUserSync: false,
      },
    };

    const text = buildSummaryText(providers, snapshots, nowMs);
    expect(text).toBe("Antigravity: G 5h 12% (4h12m)\nMuse: 7d 35% (12/31) | +1.2M");
  });
});

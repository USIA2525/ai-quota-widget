import { ProviderDetection, ProviderSnapshot } from "../types";

export type Severity = "normal" | "warn" | "critical";

export const PROVIDER_ACCENTS: Record<string, string> = {
  antigravity: "#2DD4BF",
  gemini: "#60A5FA",
  muse: "#C084FC",
};

export function clampUsedPct(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(0, Math.min(100, Math.round(value)));
}

export function evaluateSeverity(
  usedPct: number,
  warnThresholdPct: number,
  criticalThresholdPct: number
): Severity {
  const clamped = clampUsedPct(usedPct);
  if (clamped >= criticalThresholdPct) return "critical";
  if (clamped >= warnThresholdPct) return "warn";
  return "normal";
}

export function severityColor(severity: Severity, accentColor: string): string {
  if (severity === "critical") return "#F87171";
  if (severity === "warn") return "#FBBF24";
  return accentColor;
}

/**
 * Formats remaining time until `resetAtIso` in ultra-compact fixed-width form:
 * - <= 0s: "now"
 * - < 1h:  "45m"
 * - < 24h: "4h12m" / "23h59m"
 * - >= 24h: "12/31"
 */
export function formatShortReset(
  resetAtIso: string | undefined,
  fallbackLabel: string,
  nowMs: number
): string {
  if (resetAtIso) {
    const targetMs = Date.parse(resetAtIso);
    if (Number.isFinite(targetMs)) {
      const diffSec = Math.floor((targetMs - nowMs) / 1000);
      if (diffSec <= 0) return "now";
      if (diffSec >= 86400) {
        const dt = new Date(targetMs);
        return `${dt.getMonth() + 1}/${dt.getDate()}`;
      }
      const hours = Math.floor(diffSec / 3600);
      const mins = Math.floor((diffSec % 3600) / 60);
      if (hours > 0) {
        return `${hours}h${String(mins).padStart(2, "0")}m`;
      }
      return `${Math.max(1, mins)}m`;
    }
  }
  const clean = fallbackLabel.trim();
  return clean.length > 0 ? clean : "--";
}

export function formatExactReset(
  resetAtIso: string | undefined,
  fallbackLabel: string
): string {
  if (resetAtIso) {
    const targetMs = Date.parse(resetAtIso);
    if (Number.isFinite(targetMs)) {
      const dt = new Date(targetMs);
      const pad = (n: number) => String(n).padStart(2, "0");
      return `${dt.getFullYear()}-${pad(dt.getMonth() + 1)}-${pad(dt.getDate())} ${pad(
        dt.getHours()
      )}:${pad(dt.getMinutes())}`;
    }
  }
  const clean = fallbackLabel.trim();
  return clean && clean !== "--" ? clean : "未使用 / 未設定";
}

export interface FreshnessInfo {
  shortTime: string;
  exactTime: string;
  ageLabel: string;
  isStale: boolean;
}

export function evaluateFreshness(
  updatedAtIso: string | undefined,
  nowMs: number,
  staleHours = 4
): FreshnessInfo | null {
  if (!updatedAtIso) return null;
  const ts = Date.parse(updatedAtIso);
  if (!Number.isFinite(ts)) return null;

  const dt = new Date(ts);
  const now = new Date(nowMs);
  const pad = (n: number) => String(n).padStart(2, "0");
  const hhmm = `${pad(dt.getHours())}:${pad(dt.getMinutes())}`;
  const sameDay =
    dt.getFullYear() === now.getFullYear() &&
    dt.getMonth() === now.getMonth() &&
    dt.getDate() === now.getDate();

  const shortTime = sameDay ? hhmm : `${dt.getMonth() + 1}/${dt.getDate()} ${hhmm}`;
  const exactTime = `${dt.getFullYear()}-${pad(dt.getMonth() + 1)}-${pad(dt.getDate())} ${hhmm}`;

  const ageMin = Math.max(0, Math.floor((nowMs - ts) / 60000));
  let ageLabel = "たった今";
  if (ageMin >= 1440) {
    ageLabel = `${Math.floor(ageMin / 1440)}日前`;
  } else if (ageMin >= 60) {
    ageLabel = `${Math.floor(ageMin / 60)}時間前`;
  } else if (ageMin >= 1) {
    ageLabel = `${ageMin}分前`;
  }

  return {
    shortTime,
    exactTime,
    ageLabel,
    isStale: ageMin >= Math.max(1, staleHours) * 60,
  };
}

/**
 * Muse extra tokens should be hidden in ultra-compact mode when empty or "なし"/"none".
 */
export function shouldShowExtraTokensInline(extraTokens?: string | null): boolean {
  if (!extraTokens) return false;
  const normalized = extraTokens.trim().toLowerCase();
  if (!normalized) return false;
  return normalized !== "なし" && normalized !== "none" && normalized !== "0";
}

export function buildSummaryText(
  visibleProviders: ProviderDetection[],
  snapshots: Record<string, ProviderSnapshot>,
  nowMs: number
): string {
  const lines: string[] = [];
  for (const det of visibleProviders) {
    const snap = snapshots[det.providerId];
    if (!snap || !snap.ok || snap.metrics.length === 0) {
      lines.push(`${det.displayName}: 未取得`);
      continue;
    }
    const parts = snap.metrics.map((m) => {
      const pct = clampUsedPct(m.usedPct);
      const reset = formatShortReset(m.resetAt, m.resetLabel, nowMs);
      return `${m.shortLabel} ${pct}% (${reset})`;
    });
    if (shouldShowExtraTokensInline(snap.extraTokens)) {
      parts.push(`+${snap.extraTokens}`);
    }
    lines.push(`${det.displayName}: ${parts.join(" | ")}`);
  }
  return lines.join("\n");
}

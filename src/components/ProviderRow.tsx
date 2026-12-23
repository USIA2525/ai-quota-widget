import React, { useState } from "react";
import {
  ProviderDetection,
  ProviderSnapshot,
  QuotaMetric,
  WindowSettings,
} from "../types";
import {
  clampUsedPct,
  evaluateFreshness,
  evaluateSeverity,
  formatExactReset,
  formatShortReset,
  PROVIDER_ACCENTS,
  Severity,
  severityColor,
  shouldShowExtraTokensInline,
} from "../lib/format";
import { BrandIcon } from "./BrandIcon";
import { Gauge } from "./Gauge";
import { UiIcon } from "./UiIcon";

interface Props {
  detection: ProviderDetection;
  snapshot?: ProviderSnapshot;
  windowSettings: WindowSettings;
  staleHours: number;
  nowMs: number;
  refreshing: boolean;
  onRefreshLocal: (providerId: string) => void;
  onOpenWebviewSync: (providerId: string) => void;
}

function worstSeverity(
  metrics: QuotaMetric[],
  warnPct: number,
  critPct: number
): Severity {
  let worst: Severity = "normal";
  for (const m of metrics) {
    const s = evaluateSeverity(m.usedPct, warnPct, critPct);
    if (s === "critical") return "critical";
    if (s === "warn") worst = "warn";
  }
  return worst;
}

export const ProviderRow: React.FC<Props> = ({
  detection,
  snapshot,
  windowSettings,
  staleHours,
  nowMs,
  refreshing,
  onRefreshLocal,
  onOpenWebviewSync,
}) => {
  const [expanded, setExpanded] = useState(false);

  const accent = PROVIDER_ACCENTS[detection.providerId] ?? "#38BDF8";
  const metrics = snapshot?.ok ? snapshot.metrics : [];
  const hasData = metrics.length > 0;
  const rowSev = hasData
    ? worstSeverity(
        metrics,
        windowSettings.warnThresholdPct,
        windowSettings.criticalThresholdPct
      )
    : "normal";

  const freshness = evaluateFreshness(snapshot?.updatedAt, nowMs, staleHours);
  const showDetail = hasData && (windowSettings.viewMode === "detail" || expanded);
  const showInlineExtra = shouldShowExtraTokensInline(snapshot?.extraTokens);
  const uiScale = windowSettings.uiScale ?? "standard";
  const brandSize = uiScale === "compact" ? 16 : uiScale === "large" ? 20 : 18;

  if (!hasData) {
    return (
      <section className="provider-row is-unfetched" aria-label={detection.displayName}>
        <div className="provider-compact-line is-static">
          <div className="provider-icon-col">
            <BrandIcon providerId={detection.providerId} size={brandSize} />
          </div>
          <div className="provider-unfetched">
            <div className="unfetched-left">
              <span className="unfetched-name">{detection.displayName}</span>
              <span className="unfetched-hint">
                {detection.supportsLocalFetch ? "未取得" : "未同期"}
              </span>
            </div>
            <div className="unfetched-actions">
              {detection.supportsLocalFetch && (
                <button
                  type="button"
                  className={`detail-action-btn ${refreshing ? "spin" : ""}`}
                  onClick={() => onRefreshLocal(detection.providerId)}
                  title="ローカル CLI から取得"
                >
                  <UiIcon name="refresh" size={11} />
                  <span>CLI</span>
                </button>
              )}
              {detection.supportsWebviewSync && (
                <button
                  type="button"
                  className="detail-action-btn primary"
                  onClick={() => onOpenWebviewSync(detection.providerId)}
                  title="内蔵 WebView で使用量画面を開いて同期"
                >
                  <UiIcon name="globe" size={11} />
                  <span>{detection.supportsLocalFetch ? "Web" : "WebView 同期"}</span>
                </button>
              )}
            </div>
          </div>
        </div>
        {snapshot?.error && (
          <div className="unfetched-error">
            <UiIcon name="alert" size={11} />
            <span>{snapshot.error}</span>
          </div>
        )}
      </section>
    );
  }

  return (
    <section
      className={`provider-row sev-${rowSev} ${showDetail ? "is-expanded" : ""}`}
      aria-label={detection.displayName}
    >
      <div
        className="provider-compact-line"
        role="button"
        tabIndex={0}
        onClick={() => setExpanded((v) => !v)}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            setExpanded((v) => !v);
          }
        }}
        title={`${detection.displayName} (クリックで詳細切替)`}
      >
        <div className="provider-icon-col">
          <BrandIcon providerId={detection.providerId} size={brandSize} />
          {(freshness?.isStale || snapshot?.needsUserSync) && (
            <span
              className="stale-dot"
              title={
                freshness?.isStale
                  ? `最終更新から${staleHours}時間以上経過 (${freshness.ageLabel})`
                  : "最新データへの同期を推奨"
              }
            />
          )}
        </div>

        <div className="metrics-compact-grid">
          {metrics.map((m) => {
            const used = clampUsedPct(m.usedPct);
            const sev = evaluateSeverity(
              used,
              windowSettings.warnThresholdPct,
              windowSettings.criticalThresholdPct
            );
            const color = severityColor(sev, accent);
            const shortReset = formatShortReset(m.resetAt, m.resetLabel, nowMs);

            return (
              <div key={m.id} className={`metric-inline sev-${sev}`}>
                <span className="m-label">{m.shortLabel}</span>
                <Gauge
                  pct={used}
                  color={color}
                  styleMode={windowSettings.gaugeStyle}
                  uiScale={uiScale}
                />
                <span className="m-pct" style={{ color: sev === "normal" ? undefined : color }}>
                  {used}%
                </span>
                <span className="m-reset">{shortReset}</span>
              </div>
            );
          })}
          {metrics.length === 1 && showInlineExtra && (
            <div className="extra-slot-inline">
              <span className="extra-badge-inline">+{snapshot?.extraTokens}</span>
            </div>
          )}
        </div>
      </div>

      {showDetail && (
        <div className="provider-detail-panel">
          <div className="detail-header">
            <div className="detail-title-group">
              <span className="detail-name">{detection.displayName}</span>
              {freshness && (
                <span className={`detail-updated ${freshness.isStale ? "is-stale" : ""}`}>
                  更新 {freshness.shortTime} ({freshness.ageLabel})
                </span>
              )}
            </div>
            <div className="detail-actions">
              {detection.supportsLocalFetch && (
                <button
                  type="button"
                  className={`detail-action-btn ${refreshing ? "spin" : ""}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    onRefreshLocal(detection.providerId);
                  }}
                  title="ローカル CLI から更新"
                >
                  <UiIcon name="refresh" size={11} />
                  <span>更新</span>
                </button>
              )}
              {detection.supportsWebviewSync && (
                <button
                  type="button"
                  className="detail-action-btn primary"
                  onClick={(e) => {
                    e.stopPropagation();
                    onOpenWebviewSync(detection.providerId);
                  }}
                  title="内蔵 WebView で使用量画面を開いて同期"
                >
                  <UiIcon name="globe" size={11} />
                  <span>WebView 同期</span>
                </button>
              )}
            </div>
          </div>

          <div className="detail-metrics-list">
            {metrics.map((m) => (
              <div key={m.id} className="detail-metric-row">
                <span className="detail-metric-label">{m.fullLabel}</span>
                <span className="detail-metric-value">
                  {clampUsedPct(m.usedPct)}% 使用
                </span>
                <span className="detail-metric-reset">
                  リセット: {formatExactReset(m.resetAt, m.resetLabel)}
                </span>
              </div>
            ))}
            {detection.providerId === "muse" && (
              <div className="detail-metric-row">
                <span className="detail-metric-label">追加トークン</span>
                <span className="detail-metric-value">
                  {shouldShowExtraTokensInline(snapshot?.extraTokens)
                    ? snapshot?.extraTokens
                    : "なし"}
                </span>
                <span className="detail-metric-reset">
                  取得元: {snapshot?.sourceMode ?? "--"}
                </span>
              </div>
            )}
          </div>

          {snapshot?.error && (
            <div className="detail-error">
              <UiIcon name="alert" size={11} />
              <span>{snapshot.error}</span>
            </div>
          )}
        </div>
      )}
    </section>
  );
};

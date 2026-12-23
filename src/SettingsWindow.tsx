import React, { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  AnchorPosition,
  PlatformInfo,
  ProviderDetection,
  ProviderSettings,
  ProviderWatcherStatus,
  SyncFrequencyProfile,
  WidgetConfig,
} from "./types";
import { BrandIcon } from "./components/BrandIcon";
import { UiIcon } from "./components/UiIcon";

function formatShortTime(iso?: string): string {
  if (!iso) return "なし";
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return "なし";
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getMonth() + 1}/${d.getDate()} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function formatCooldownStatus(iso: string | undefined, nowMs: number): string {
  if (!iso) return "待機なし (検知時即判定)";
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return "待機なし";
  const diffSec = Math.floor((ms - nowMs) / 1000);
  if (diffSec <= 0) return "許可済み (次回検知で判定)";
  const mins = Math.ceil(diffSec / 60);
  const hhmm = formatShortTime(iso);
  return `${hhmm} (残り約${mins}分)`;
}

function formatOutcomeLabel(code: string): string {
  switch (code) {
    case "succeeded":
      return "成功";
    case "cooling_down":
      return "クールダウン中";
    case "deferred":
      return "自然なためらい遅延";
    case "desynced":
      return "他プロバイダーと時間分散中";
    case "auth_required":
      return "未ログイン (要再ログイン)";
    case "timed_out":
      return "タイムアウト";
    case "skipped_manual":
      return "手動ウィンドウ優先でスキップ";
    case "in_progress":
      return "実行中...";
    case "failed":
      return "失敗";
    default:
      return "検知なし / 未実行";
  }
}

export const SettingsWindow: React.FC = () => {
  const [config, setConfig] = useState<WidgetConfig | null>(null);
  const [detections, setDetections] = useState<ProviderDetection[]>([]);
  const [diagnostics, setDiagnostics] = useState<Record<string, ProviderWatcherStatus>>({});
  const [testingProvider, setTestingProvider] = useState<Record<string, boolean>>({});
  const [platform, setPlatform] = useState<PlatformInfo | null>(null);
  const [scanning, setScanning] = useState(false);
  const [statusMessage, setStatusMessage] = useState<string>("");
  const [importProviderId, setImportProviderId] = useState<string>("gemini");
  const [importText, setImportText] = useState<string>("");
  const [nowMs, setNowMs] = useState<number>(() => Date.now());

  const loadAll = useCallback(async () => {
    setScanning(true);
    try {
      const [cfg, dets, diag, plat] = await Promise.all([
        invoke<WidgetConfig>("get_config"),
        invoke<ProviderDetection[]>("discover_providers"),
        invoke<Record<string, ProviderWatcherStatus>>("get_watcher_diagnostics"),
        invoke<PlatformInfo>("get_platform_info"),
      ]);
      setConfig(cfg);
      setDetections(dets);
      setDiagnostics(diag);
      setPlatform(plat);
      setNowMs(Date.now());
    } catch (err) {
      console.error("settings load failed:", err);
    } finally {
      setScanning(false);
    }
  }, []);

  useEffect(() => {
    void loadAll();
    const unsubs: Array<() => void> = [];
    void listen("settings-opened", () => {
      void loadAll();
    }).then((u) => unsubs.push(u));
    void listen<ProviderWatcherStatus>("watcher-status-updated", (ev) => {
      const st = ev.payload;
      setDiagnostics((prev) => ({ ...prev, [st.providerId]: st }));
      setNowMs(Date.now());
    }).then((u) => unsubs.push(u));

    const timer = window.setInterval(() => setNowMs(Date.now()), 30000);
    return () => {
      window.clearInterval(timer);
      for (const u of unsubs) u();
    };
  }, [loadAll]);

  const handleTestBackgroundSync = async (providerId: string) => {
    setTestingProvider((prev) => ({ ...prev, [providerId]: true }));
    setStatusMessage("非表示 WebView でバックグラウンド同期を試行中...");
    try {
      const res = await invoke<ProviderWatcherStatus>("trigger_background_sync_now", {
        providerId,
      });
      setDiagnostics((prev) => ({ ...prev, [providerId]: res }));
      setNowMs(Date.now());
      setStatusMessage(
        `テスト結果 (${providerId}): ${formatOutcomeLabel(res.lastBgOutcome)}`
      );
      window.setTimeout(() => setStatusMessage(""), 4000);
    } catch (err) {
      setStatusMessage(`テスト失敗: ${String(err)}`);
    } finally {
      setTestingProvider((prev) => ({ ...prev, [providerId]: false }));
    }
  };

  const persistConfig = async (next: WidgetConfig, toast?: string) => {
    setConfig(next);
    try {
      const saved = await invoke<WidgetConfig>("save_config", { config: next });
      setConfig(saved);
      if (toast) {
        setStatusMessage(toast);
        window.setTimeout(() => setStatusMessage(""), 2500);
      }
    } catch (err) {
      setStatusMessage(`保存失敗: ${String(err)}`);
    }
  };

  const updateProvider = (
    providerId: string,
    patch: Partial<ProviderSettings>
  ) => {
    if (!config) return;
    const prev: ProviderSettings = config.providers[providerId] ?? {
      enabled: null,
      customCliPath: null,
      webviewLinked: false,
      autoBackgroundSync: null,
    };
    const next: WidgetConfig = {
      ...config,
      providers: {
        ...config.providers,
        [providerId]: { ...prev, ...patch },
      },
    };
    void persistConfig(next, "設定を保存しました");
  };

  const handleManualImport = async () => {
    if (!importText.trim()) return;
    try {
      await invoke("import_provider_text", {
        providerId: importProviderId,
        rawText: importText,
      });
      setImportText("");
      setStatusMessage("使用量データを反映しました");
      window.setTimeout(() => setStatusMessage(""), 2500);
    } catch (err) {
      setStatusMessage(`解析エラー: ${String(err)}`);
    }
  };

  if (!config) {
    return <div className="settings-shell">読み込み中...</div>;
  }

  return (
    <div className="settings-shell">
      <header
        className="settings-header"
        onMouseDown={(e) => {
          if (e.button === 0) void getCurrentWindow().startDragging();
        }}
      >
        <div className="settings-title-wrap">
          <UiIcon name="settings" size={14} />
          <h1>AI Quota Widget 設定</h1>
        </div>
        <div
          className="settings-header-right"
          onMouseDown={(e) => e.stopPropagation()}
        >
          {statusMessage && <span className="settings-status">{statusMessage}</span>}
          <button
            type="button"
            className="bar-btn"
            onClick={() => void getCurrentWindow().hide()}
            title="閉じる"
          >
            <UiIcon name="close" size={13} />
          </button>
        </div>
      </header>

      <div className="settings-body">
        <section className="settings-section">
          <div className="section-head">
            <h2>プロバイダー自動検出と表示切替</h2>
            <button
              type="button"
              className={`btn-subtle ${scanning ? "spin" : ""}`}
              onClick={() => void loadAll()}
            >
              <UiIcon name="refresh" size={11} />
              <span>再スキャン</span>
            </button>
          </div>

          <div className="provider-cards">
            {detections.map((det) => {
              const pset = config.providers[det.providerId] ?? {
                enabled: null,
                customCliPath: null,
                webviewLinked: false,
                autoBackgroundSync: null,
              };
              const modeValue =
                pset.enabled === null ? "auto" : pset.enabled ? "on" : "off";
              const bgModeValue =
                pset.autoBackgroundSync === null
                  ? "inherit"
                  : pset.autoBackgroundSync
                  ? "on"
                  : "off";

              return (
                <div key={det.providerId} className="provider-config-card">
                  <div className="pc-top">
                    <div className="pc-identity">
                      <BrandIcon providerId={det.providerId} size={16} />
                      <div>
                        <div className="pc-name">
                          <span>{det.displayName}</span>
                          <span
                            className={`detect-pill ${
                              det.installed ? "detected" : "missing"
                            }`}
                          >
                            {det.installed ? "検出済" : "未検出"}
                          </span>
                          {det.activeNow && (
                            <span className="detect-pill active">稼働中</span>
                          )}
                        </div>
                        <div className="pc-summary">{det.summary}</div>
                      </div>
                    </div>

                    <div className="pc-controls">
                      <select
                        value={modeValue}
                        aria-label={`${det.displayName} 表示切替`}
                        onChange={(e) => {
                          const v = e.target.value;
                          updateProvider(det.providerId, {
                            enabled: v === "auto" ? null : v === "on",
                          });
                        }}
                      >
                        <option value="auto">自動 ({det.installed ? "ON" : "OFF"})</option>
                        <option value="on">常に表示</option>
                        <option value="off">非表示</option>
                      </select>

                      {det.supportsWebviewSync && (
                        <select
                          value={bgModeValue}
                          aria-label={`${det.displayName} 自動バックグラウンド同期`}
                          title="アプリ使用検知時の自動バックグラウンド同期"
                          onChange={(e) => {
                            const v = e.target.value;
                            updateProvider(det.providerId, {
                              autoBackgroundSync: v === "inherit" ? null : v === "on",
                            });
                          }}
                        >
                          <option value="inherit">
                            自動同期: 共通 ({config.watcher.autoBackgroundSync ? "ON" : "OFF"})
                          </option>
                          <option value="on">自動同期: ON</option>
                          <option value="off">自動同期: OFF</option>
                        </select>
                      )}

                      {det.supportsWebviewSync && (
                        <button
                          type="button"
                          className="btn-primary-sm"
                          onClick={() =>
                            void invoke("open_sync_webview", {
                              providerId: det.providerId,
                            })
                          }
                        >
                          <UiIcon name="globe" size={11} />
                          <span>WebView 同期</span>
                        </button>
                      )}
                    </div>
                  </div>

                  {det.supportsWebviewSync && (
                    <div className="pc-diag-box">
                      <div className="pc-diag-grid">
                        <span>
                          直近の検知: {formatShortTime(diagnostics[det.providerId]?.lastDetectedAt)}
                        </span>
                        <span>
                          次回許可: {formatCooldownStatus(diagnostics[det.providerId]?.nextAllowedAt, nowMs)}
                        </span>
                        <span>
                          直近の結果:{" "}
                          <strong>
                            {formatOutcomeLabel(
                              diagnostics[det.providerId]?.lastBgOutcome ?? "none"
                            )}
                          </strong>
                          {diagnostics[det.providerId]?.lastBgSyncAt
                            ? ` (${formatShortTime(diagnostics[det.providerId]?.lastBgSyncAt)})`
                            : ""}
                        </span>
                      </div>
                      {diagnostics[det.providerId]?.lastBgDetail && (
                        <div className="pc-diag-detail">
                          {diagnostics[det.providerId]?.lastBgDetail}
                        </div>
                      )}
                      <div className="pc-diag-actions">
                        <button
                          type="button"
                          className={`btn-subtle ${
                            testingProvider[det.providerId] ? "spin" : ""
                          }`}
                          disabled={!!testingProvider[det.providerId]}
                          onClick={() => void handleTestBackgroundSync(det.providerId)}
                        >
                          <UiIcon name="refresh" size={11} />
                          <span>
                            {testingProvider[det.providerId]
                              ? "試行中..."
                              : "バックグラウンド同期を今すぐ 1 回試行"}
                          </span>
                        </button>
                      </div>
                    </div>
                  )}

                  {det.providerId === "antigravity" && (
                    <div className="pc-extra-field">
                      <div className="pc-diag-detail">
                        CLI（agy）がある環境では CLI 取得を優先し、未導入環境では WebView 同期（antigravity.google.com/remote の Settings -&gt; Usage）と併用できます。
                      </div>
                      <label htmlFor="agy-cli-path">
                        カスタム CLI パス（任意: agy が PATH 外にある場合）
                      </label>
                      <input
                        id="agy-cli-path"
                        type="text"
                        placeholder="例: /usr/local/bin/agy または C:\path\to\agy.exe"
                        value={pset.customCliPath ?? ""}
                        onChange={(e) =>
                          updateProvider("antigravity", {
                            customCliPath: e.target.value || null,
                          })
                        }
                      />
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </section>

        <section className="settings-section">
          <h2>表示・ウィンドウ設定</h2>
          <div className="settings-grid">
            <label className="check-row">
              <input
                type="checkbox"
                checked={config.window.alwaysOnTop}
                onChange={(e) =>
                  void persistConfig(
                    {
                      ...config,
                      window: { ...config.window, alwaysOnTop: e.target.checked },
                    },
                    "保存しました"
                  )
                }
              />
              <span>常に最前面に表示 (Always on Top)</span>
            </label>

            <label className="check-row">
              <input
                type="checkbox"
                checked={config.window.launchAtLogin}
                onChange={(e) =>
                  void persistConfig(
                    {
                      ...config,
                      window: { ...config.window, launchAtLogin: e.target.checked },
                    },
                    "自動起動設定を更新しました"
                  )
                }
              />
              <span>OS ログイン時に自動起動</span>
            </label>

            <label className="check-row">
              <input
                type="checkbox"
                checked={config.watcher.passiveWatchEnabled}
                onChange={(e) =>
                  void persistConfig(
                    {
                      ...config,
                      watcher: {
                        ...config.watcher,
                        passiveWatchEnabled: e.target.checked,
                      },
                    },
                    "保存しました"
                  )
                }
              />
              <span>受動アクティビティ監視（多段有機クールダウン付）</span>
            </label>

            <label className="check-row">
              <input
                type="checkbox"
                checked={config.watcher.autoBackgroundSync}
                onChange={(e) =>
                  void persistConfig(
                    {
                      ...config,
                      watcher: {
                        ...config.watcher,
                        autoBackgroundSync: e.target.checked,
                      },
                    },
                    "自動バックグラウンド同期設定を保存しました"
                  )
                }
              />
              <span>アプリ使用検知時の自動バックグラウンド同期（有機クールダウン付き）</span>
            </label>

            <div className="field-row">
              <span>自動同期の頻度プロファイル</span>
              <select
                value={config.watcher.syncFrequency ?? "frequent"}
                onChange={(e) =>
                  void persistConfig(
                    {
                      ...config,
                      watcher: {
                        ...config.watcher,
                        syncFrequency: e.target.value as SyncFrequencyProfile,
                      },
                    },
                    "同期頻度プロファイルを更新しました"
                  )
                }
              >
                <option value="frequent">高頻度 (既定・目安 5〜15 分中心)</option>
                <option value="balanced">標準 (目安 10〜30 分中心)</option>
                <option value="conservative">控えめ (慎重・目安 30〜90 分中心)</option>
              </select>
            </div>
            <p className="section-note">
              固定周期ポーリングは行わず、ローカルアプリの使用検知時のみ多段ロングテール分布・反周期ガード・他プロバイダー時間分散・変化なし適応バックオフを通して非表示 WebView から 1 回同期します（自動バックグラウンド同期の既定: OFF）。
            </p>

            <div className="field-row">
              <span>初期表示モード</span>
              <select
                value={config.window.viewMode}
                onChange={(e) =>
                  void persistConfig(
                    {
                      ...config,
                      window: {
                        ...config.window,
                        viewMode: e.target.value as "ultra" | "detail",
                      },
                    },
                    "保存しました"
                  )
                }
              >
                <option value="ultra">ウルトラコンパクト</option>
                <option value="detail">詳細展開</option>
              </select>
            </div>

            <div className="field-row">
              <span>ゲージ形式</span>
              <select
                value={config.window.gaugeStyle}
                onChange={(e) =>
                  void persistConfig(
                    {
                      ...config,
                      window: {
                        ...config.window,
                        gaugeStyle: e.target.value as "ring" | "bar",
                      },
                    },
                    "保存しました"
                  )
                }
              >
                <option value="ring">小型リング</option>
                <option value="bar">極細バー</option>
              </select>
            </div>

            <div className="field-row">
              <span>ウィジェット表示サイズ</span>
              <select
                value={config.window.uiScale ?? "standard"}
                onChange={(e) =>
                  void persistConfig(
                    {
                      ...config,
                      window: {
                        ...config.window,
                        uiScale: e.target.value as "compact" | "standard" | "large",
                      },
                    },
                    "表示サイズを変更しました"
                  )
                }
              >
                <option value="compact">コンパクト (90% / 幅 318px)</option>
                <option value="standard">標準 (100% / 幅 348px)</option>
                <option value="large">大きめ (115% / 幅 396px)</option>
              </select>
            </div>

            <div className="field-row">
              <span>配置アンカー</span>
              <select
                value={config.window.anchor}
                onChange={(e) =>
                  void persistConfig(
                    {
                      ...config,
                      window: {
                        ...config.window,
                        anchor: e.target.value as AnchorPosition,
                      },
                    },
                    "保存しました"
                  )
                }
              >
                <option value="free">自由配置（前回位置を復元）</option>
                <option value="top-right">右上</option>
                <option value="top-left">左上</option>
                <option value="bottom-right">右下</option>
                <option value="bottom-left">左下</option>
              </select>
            </div>

            <div className="field-row">
              <span>背景不透明度 ({Math.round(config.window.opacity * 100)}%)</span>
              <input
                type="range"
                min={0.45}
                max={1}
                step={0.05}
                value={config.window.opacity}
                onChange={(e) =>
                  void persistConfig({
                    ...config,
                    window: { ...config.window, opacity: Number(e.target.value) },
                  })
                }
              />
            </div>

            <div className="field-row">
              <span>警告 / 上限間近の閾値 (%)</span>
              <div className="dual-number">
                <input
                  type="number"
                  min={10}
                  max={95}
                  value={config.window.warnThresholdPct}
                  onChange={(e) =>
                    void persistConfig({
                      ...config,
                      window: {
                        ...config.window,
                        warnThresholdPct: Number(e.target.value),
                      },
                    })
                  }
                />
                <span>/</span>
                <input
                  type="number"
                  min={20}
                  max={100}
                  value={config.window.criticalThresholdPct}
                  onChange={(e) =>
                    void persistConfig({
                      ...config,
                      window: {
                        ...config.window,
                        criticalThresholdPct: Number(e.target.value),
                      },
                    })
                  }
                />
              </div>
            </div>
          </div>
        </section>

        <section className="settings-section">
          <h2>手動テキスト同期（オフラインフォールバック）</h2>
          <p className="section-note">
            WebView を使わずに反映したい場合、CLI 出力または使用量画面のテキストを貼り付けてローカル解析できます。
          </p>
          <div className="import-controls">
            <select
              value={importProviderId}
              onChange={(e) => setImportProviderId(e.target.value)}
            >
              <option value="antigravity">Antigravity</option>
              <option value="gemini">Gemini</option>
              <option value="muse">Muse</option>
            </select>
            <button
              type="button"
              className="btn-primary-sm"
              onClick={() => void handleManualImport()}
            >
              解析して反映
            </button>
          </div>
          <textarea
            className="import-textarea"
            rows={3}
            placeholder="使用量画面のテキスト、または agy -p /quota の出力を貼り付け..."
            value={importText}
            onChange={(e) => setImportText(e.target.value)}
          />
        </section>

        {platform && (
          <section className="settings-section platform-footer">
            <span>
              OS: {platform.os} ({platform.sessionType} / {platform.desktopEnv})
            </span>
            <span>設定保存先: {platform.configPath}</span>
          </section>
        )}
      </div>
    </div>
  );
};

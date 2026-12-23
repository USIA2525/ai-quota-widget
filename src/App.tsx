import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import {
  ProviderDetection,
  ProviderSnapshot,
  RefreshPayload,
  WidgetConfig,
} from "./types";
import { buildSummaryText, evaluateFreshness } from "./lib/format";
import { ProviderRow } from "./components/ProviderRow";
import { UiIcon } from "./components/UiIcon";

export const App: React.FC = () => {
  const [config, setConfig] = useState<WidgetConfig | null>(null);
  const [detections, setDetections] = useState<ProviderDetection[]>([]);
  const [snapshots, setSnapshots] = useState<Record<string, ProviderSnapshot>>({});
  const [refreshingAll, setRefreshingAll] = useState(false);
  const [refreshingMap, setRefreshingMap] = useState<Record<string, boolean>>({});
  const [copied, setCopied] = useState(false);
  const [nowMs, setNowMs] = useState<number>(() => Date.now());
  const shellRef = useRef<HTMLDivElement | null>(null);
  const barRef = useRef<HTMLElement | null>(null);
  const listRef = useRef<HTMLElement | null>(null);

  // Local 30s countdown and freshness timer with zero network traffic
  useEffect(() => {
    const id = window.setInterval(() => setNowMs(Date.now()), 30000);
    return () => window.clearInterval(id);
  }, []);

  const refreshAll = useCallback(async () => {
    setRefreshingAll(true);
    try {
      const payload = await invoke<RefreshPayload>("refresh_all_providers");
      setSnapshots(payload.snapshots);
      setNowMs(Date.now());
    } catch (err) {
      console.error("refresh_all_providers failed:", err);
    } finally {
      setRefreshingAll(false);
    }
  }, []);

  const refreshSingle = useCallback(async (providerId: string) => {
    setRefreshingMap((prev) => ({ ...prev, [providerId]: true }));
    try {
      const snap = await invoke<ProviderSnapshot>("refresh_provider", { providerId });
      setSnapshots((prev) => ({ ...prev, [providerId]: snap }));
      setNowMs(Date.now());
    } catch (err) {
      console.error("refresh_provider failed:", err);
    } finally {
      setRefreshingMap((prev) => ({ ...prev, [providerId]: false }));
    }
  }, []);

  const openWebviewSync = useCallback(async (providerId: string) => {
    try {
      await invoke("open_sync_webview", { providerId });
    } catch (err) {
      console.error("open_sync_webview failed:", err);
    }
  }, []);

  const bootstrap = useCallback(async () => {
    try {
      const [cfg, dets, cached] = await Promise.all([
        invoke<WidgetConfig>("get_config"),
        invoke<ProviderDetection[]>("discover_providers"),
        invoke<Record<string, ProviderSnapshot>>("get_cached_snapshots"),
      ]);
      setConfig(cfg);
      setDetections(dets);
      setSnapshots(cached);
    } catch (err) {
      console.error("bootstrap failed:", err);
    }
  }, []);

  useEffect(() => {
    void bootstrap();
  }, [bootstrap]);

  useEffect(() => {
    const unsubs: Array<() => void> = [];
    void listen<ProviderSnapshot>("usage-updated", (ev) => {
      const snap = ev.payload;
      setSnapshots((prev) => ({ ...prev, [snap.providerId]: snap }));
      setNowMs(Date.now());
    }).then((u) => unsubs.push(u));

    void listen<WidgetConfig>("config-updated", (ev) => {
      setConfig(ev.payload);
      void invoke<ProviderDetection[]>("discover_providers").then(setDetections);
    }).then((u) => unsubs.push(u));

    void listen("tray-refresh-requested", () => {
      void refreshAll();
    }).then((u) => unsubs.push(u));

    return () => {
      for (const u of unsubs) u();
    };
  }, [refreshAll]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "r") {
        e.preventDefault();
        void refreshAll();
      } else if ((e.ctrlKey || e.metaKey) && e.key === ",") {
        e.preventDefault();
        void invoke("open_settings_window");
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [refreshAll]);

  const visibleProviders = useMemo(() => {
    if (!config) return [];
    return detections.filter((det) => {
      const override = config.providers[det.providerId]?.enabled;
      return override !== null && override !== undefined ? override : det.installed;
    });
  }, [config, detections]);

  // Auto-fit window height & width tightly to natural content height in ultra-compact mode.
  // Expands when a detail panel opens AND shrinks back cleanly when collapsed.
  useEffect(() => {
    if (!config || config.window.viewMode !== "ultra") return;
    const targetW =
      config.window.uiScale === "compact"
        ? 318
        : config.window.uiScale === "large"
        ? 396
        : 348;

    const fitWindow = async () => {
      const bar = barRef.current;
      const list = listRef.current;
      if (!bar || !list) return;
      // list has `height: max-content` in ultra mode so offsetHeight reflects true natural height
      const naturalH = bar.offsetHeight + list.offsetHeight + 16;
      const neededH = Math.min(480, Math.max(78, Math.ceil(naturalH)));
      try {
        const win = getCurrentWindow();
        const scale = await win.scaleFactor();
        const inner = await win.innerSize();
        const currentW = Math.round(inner.width / scale);
        const currentH = Math.round(inner.height / scale);
        if (Math.abs(currentH - neededH) >= 2 || Math.abs(currentW - targetW) >= 2) {
          await win.setSize(new LogicalSize(targetW, neededH));
        }
      } catch {
        // Ignore transient resize errors
      }
    };

    const raf = window.requestAnimationFrame(() => void fitWindow());
    const ro = new ResizeObserver(() => void fitWindow());
    if (listRef.current) {
      ro.observe(listRef.current);
    }
    return () => {
      window.cancelAnimationFrame(raf);
      ro.disconnect();
    };
  }, [config, visibleProviders, snapshots]);

  const latestUpdateLabel = useMemo(() => {
    let newestMs = 0;
    let newestIso: string | undefined;
    for (const det of visibleProviders) {
      const iso = snapshots[det.providerId]?.updatedAt;
      if (!iso) continue;
      const ms = Date.parse(iso);
      if (Number.isFinite(ms) && ms > newestMs) {
        newestMs = ms;
        newestIso = iso;
      }
    }
    if (!newestIso) return null;
    return evaluateFreshness(
      newestIso,
      nowMs,
      config?.watcher.staleWarningHours ?? 4
    );
  }, [visibleProviders, snapshots, nowMs, config]);

  const updateWindowSetting = async (patch: Partial<WidgetConfig["window"]>) => {
    if (!config) return;
    const next: WidgetConfig = {
      ...config,
      window: { ...config.window, ...patch },
    };
    setConfig(next);
    try {
      const saved = await invoke<WidgetConfig>("save_config", { config: next });
      setConfig(saved);
    } catch (err) {
      console.error("save_config failed:", err);
    }
  };

  const handleToggleLock = async () => {
    try {
      const updated = await invoke<WidgetConfig>("toggle_position_lock");
      setConfig(updated);
    } catch (err) {
      console.error("toggle_position_lock failed:", err);
    }
  };

  const handleCopySummary = async () => {
    const text = buildSummaryText(visibleProviders, snapshots, nowMs);
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch (err) {
      console.error("clipboard copy failed:", err);
    }
  };

  const handleStartDrag = (e: React.MouseEvent) => {
    if (e.button !== 0 || config?.window.positionLocked) return;
    void getCurrentWindow().startDragging();
  };

  if (!config) {
    return <div className="widget-shell loading-shell">読み込み中...</div>;
  }

  const uiScale = config.window.uiScale ?? "standard";

  return (
    <div
      ref={shellRef}
      className={`widget-shell mode-${config.window.viewMode} scale-${uiScale}`}
      style={{
        backgroundColor: `rgba(17, 19, 24, ${config.window.opacity})`,
      }}
    >
      <header
        ref={barRef}
        className={`widget-bar ${config.window.positionLocked ? "is-locked" : ""}`}
        onMouseDown={handleStartDrag}
      >
        <div className="bar-left">
          <span
            className="drag-grip"
            title={config.window.positionLocked ? "位置ロック中" : "ドラッグで移動"}
          >
            <UiIcon name="grip" size={12} />
          </span>
          {latestUpdateLabel && (
            <span
              className={`bar-timestamp ${latestUpdateLabel.isStale ? "is-stale" : ""}`}
              title={`最新更新: ${latestUpdateLabel.exactTime} (${latestUpdateLabel.ageLabel})`}
            >
              {latestUpdateLabel.shortTime}
            </span>
          )}
        </div>

        <div
          className="bar-actions"
          onMouseDown={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            className={`bar-btn ${refreshingAll ? "spin" : ""}`}
            onClick={() => void refreshAll()}
            title="ローカル CLI を更新 (Ctrl+R)"
          >
            <UiIcon name="refresh" size={11} />
          </button>
          <button
            type="button"
            className={`bar-btn ${copied ? "is-active" : ""}`}
            onClick={() => void handleCopySummary()}
            title={copied ? "サマリーをコピー済み" : "使用状況サマリーをコピー"}
          >
            <UiIcon name={copied ? "check" : "copy"} size={11} />
          </button>
          <button
            type="button"
            className={`bar-btn ${config.window.viewMode === "detail" ? "is-active" : ""}`}
            onClick={() =>
              void updateWindowSetting({
                viewMode: config.window.viewMode === "ultra" ? "detail" : "ultra",
              })
            }
            title={
              config.window.viewMode === "ultra"
                ? "詳細モードへ切替"
                : "ウルトラコンパクトへ切替"
            }
          >
            <UiIcon
              name={config.window.viewMode === "ultra" ? "detail" : "compact"}
              size={11}
            />
          </button>
          <button
            type="button"
            className="bar-btn"
            onClick={() =>
              void updateWindowSetting({
                gaugeStyle: config.window.gaugeStyle === "ring" ? "bar" : "ring",
              })
            }
            title={
              config.window.gaugeStyle === "ring"
                ? "極細バーへ切替"
                : "小型リングへ切替"
            }
          >
            <UiIcon name={config.window.gaugeStyle === "ring" ? "ring" : "bar"} size={11} />
          </button>
          <button
            type="button"
            className={`bar-btn ${config.window.positionLocked ? "is-active" : ""}`}
            onClick={() => void handleToggleLock()}
            title={config.window.positionLocked ? "位置ロック解除" : "現在位置にロック"}
          >
            <UiIcon name={config.window.positionLocked ? "lock" : "unlock"} size={11} />
          </button>
          <button
            type="button"
            className={`bar-btn ${config.window.alwaysOnTop ? "is-active" : ""}`}
            onClick={() =>
              void updateWindowSetting({ alwaysOnTop: !config.window.alwaysOnTop })
            }
            title={config.window.alwaysOnTop ? "最前面固定を解除" : "最前面に固定"}
          >
            <UiIcon name={config.window.alwaysOnTop ? "pin" : "pinoff"} size={11} />
          </button>
          <button
            type="button"
            className="bar-btn"
            onClick={() => void invoke("open_settings_window")}
            title="設定を開く (Ctrl+,)"
          >
            <UiIcon name="settings" size={11} />
          </button>
          <button
            type="button"
            className="bar-btn"
            onClick={() => void getCurrentWindow().hide()}
            title="トレイに格納"
          >
            <UiIcon name="close" size={11} />
          </button>
        </div>
      </header>

      <main ref={listRef} className="providers-list">
        {visibleProviders.length === 0 ? (
          <div className="empty-box">
            <span>有効なプロバイダーがありません</span>
            <button
              type="button"
              className="empty-open-btn"
              onClick={() => void invoke("open_settings_window")}
            >
              設定で有効化
            </button>
          </div>
        ) : (
          visibleProviders.map((det) => (
            <ProviderRow
              key={det.providerId}
              detection={det}
              snapshot={snapshots[det.providerId]}
              windowSettings={config.window}
              staleHours={config.watcher.staleWarningHours}
              nowMs={nowMs}
              refreshing={!!refreshingMap[det.providerId]}
              onRefreshLocal={(id) => void refreshSingle(id)}
              onOpenWebviewSync={(id) => void openWebviewSync(id)}
            />
          ))
        )}
      </main>
    </div>
  );
};

use crate::config::{save_cached_snapshots, WidgetConfig};
use crate::cooldown::{CooldownManager, GateOutcome, SyncFrequencyProfile};
use crate::providers::parser::is_timestamp_stale;
use crate::providers::{ProviderRegistry, ProviderSnapshot};
use crate::webview_sync::{
    run_background_sync_once, BgSyncCoordinator, BgSyncOutcome, BG_SYNC_TIMEOUT_SECS,
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use sysinfo::{ProcessesToUpdate, System};
use tauri::{AppHandle, Emitter};

/// Compares two snapshots to detect whether usage percentages or extra tokens changed.
pub fn snapshot_usage_changed(
    previous: Option<&ProviderSnapshot>,
    current: &ProviderSnapshot,
) -> bool {
    let Some(prev) = previous else {
        return true;
    };
    if !prev.ok || prev.metrics.len() != current.metrics.len() {
        return true;
    }
    if prev.extra_tokens != current.extra_tokens {
        return true;
    }
    for (a, b) in prev.metrics.iter().zip(current.metrics.iter()) {
        if a.id != b.id || a.used_pct.round() as i64 != b.used_pct.round() as i64 {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderWatcherStatus {
    pub provider_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_detected_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_allowed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_bg_sync_at: Option<String>,
    /// none | in_progress | succeeded | cooling_down | deferred | auth_required | timed_out | skipped_manual | failed
    pub last_bg_outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_bg_detail: Option<String>,
}

impl ProviderWatcherStatus {
    pub fn empty(provider_id: &str) -> Self {
        Self {
            provider_id: provider_id.to_string(),
            last_detected_at: None,
            next_allowed_at: None,
            last_bg_sync_at: None,
            last_bg_outcome: "none".to_string(),
            last_bg_detail: None,
        }
    }
}

pub struct WatcherDiagnosticsStore {
    entries: Mutex<HashMap<String, ProviderWatcherStatus>>,
}

impl WatcherDiagnosticsStore {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }

    pub fn snapshot_all(
        &self,
        registry: &ProviderRegistry,
        cooldown: &CooldownManager,
    ) -> HashMap<String, ProviderWatcherStatus> {
        let mut out = HashMap::new();
        let guard = self.entries.lock().ok();
        for provider in registry.all() {
            let pid = provider.id();
            let mut st = guard
                .as_ref()
                .and_then(|m| m.get(pid).cloned())
                .unwrap_or_else(|| ProviderWatcherStatus::empty(pid));
            st.next_allowed_at = cooldown
                .next_allowed_unix(pid)
                .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0))
                .map(|dt| dt.to_rfc3339());
            out.insert(pid.to_string(), st);
        }
        out
    }

    pub fn record_detected(&self, provider_id: &str, when_iso: String) {
        if let Ok(mut map) = self.entries.lock() {
            let entry = map
                .entry(provider_id.to_string())
                .or_insert_with(|| ProviderWatcherStatus::empty(provider_id));
            entry.last_detected_at = Some(when_iso);
        }
    }

    pub fn record_outcome(
        &self,
        provider_id: &str,
        outcome: &str,
        detail: Option<String>,
        sync_ts: Option<String>,
        next_allowed_unix: Option<i64>,
    ) -> Option<ProviderWatcherStatus> {
        let mut map = self.entries.lock().ok()?;
        let entry = map
            .entry(provider_id.to_string())
            .or_insert_with(|| ProviderWatcherStatus::empty(provider_id));
        entry.last_bg_outcome = outcome.to_string();
        entry.last_bg_detail = detail;
        if let Some(ts) = sync_ts {
            entry.last_bg_sync_at = Some(ts);
        }
        if let Some(unix) = next_allowed_unix {
            entry.next_allowed_at = DateTime::<Utc>::from_timestamp(unix, 0).map(|d| d.to_rfc3339());
        }
        Some(entry.clone())
    }
}

pub fn apply_bg_sync_outcome(
    app: &AppHandle,
    provider_id: &str,
    display_name: &str,
    outcome: &BgSyncOutcome,
    snapshots: &Arc<Mutex<HashMap<String, ProviderSnapshot>>>,
    diagnostics: &Arc<WatcherDiagnosticsStore>,
    cooldown: Option<&CooldownManager>,
) {
    let now = Utc::now();
    let now_iso = now.to_rfc3339();

    let (code, detail, next_unix) = match outcome {
        BgSyncOutcome::Succeeded => ("succeeded", Some("同期に成功しました".to_string()), None),
        BgSyncOutcome::AuthRequired => {
            if let Ok(mut map) = snapshots.lock() {
                let entry = map
                    .entry(provider_id.to_string())
                    .or_insert_with(|| ProviderSnapshot {
                        provider_id: provider_id.to_string(),
                        display_name: display_name.to_string(),
                        ok: false,
                        error: None,
                        source_mode: "webview".to_string(),
                        updated_at: now_iso.clone(),
                        metrics: Vec::new(),
                        extra_tokens: None,
                        needs_user_sync: true,
                        schema_version: 2,
                    });
                entry.needs_user_sync = true;
                entry.error =
                    Some("再ログインが必要です (WebView 同期からログインしてください)".to_string());
                let cloned = entry.clone();
                save_cached_snapshots(&map);
                let _ = app.emit("usage-updated", &cloned);
            }
            let backoff = cooldown.map(|c| c.set_short_backoff(provider_id, now.timestamp(), 900, 1800));
            (
                "auth_required",
                Some("未ログインのため認証ページへ遷移しました".to_string()),
                backoff,
            )
        }
        BgSyncOutcome::TimedOut { last_step } => {
            let backoff = cooldown.map(|c| c.set_short_backoff(provider_id, now.timestamp(), 900, 1800));
            let reason = match last_step {
                Some(step) => format!("タイムアウト (28秒): {}", step),
                None => "タイムアウト (28秒) 内に使用量画面を検出できませんでした".to_string(),
            };
            ("timed_out", Some(reason), backoff)
        }
        BgSyncOutcome::SkippedManualOpen => (
            "skipped_manual",
            Some("手動 WebView ウィンドウが開いているためスキップしました".to_string()),
            None,
        ),
        BgSyncOutcome::SkippedBusy => (
            "in_progress",
            Some("別のバックグラウンド同期が実行中です".to_string()),
            None,
        ),
        BgSyncOutcome::Failed(msg) => ("failed", Some(msg.clone()), None),
    };

    if let Some(st) =
        diagnostics.record_outcome(provider_id, code, detail, Some(now_iso), next_unix)
    {
        let _ = app.emit("watcher-status-updated", &st);
    }
}

/// Starts the Rust-native passive activity watcher.
/// Never polls remote endpoints on a fixed interval; only triggers local CLI fetches
/// or opt-in hidden background WebView sync when real local process activity or state file
/// mutations are observed AND the per-provider CSPRNG organic cooldown gate permits execution.
pub fn spawn_passive_watcher(
    app: AppHandle,
    config: Arc<Mutex<WidgetConfig>>,
    snapshots: Arc<Mutex<HashMap<String, ProviderSnapshot>>>,
    registry: Arc<ProviderRegistry>,
    cooldown: Arc<CooldownManager>,
    bg_sync: Arc<BgSyncCoordinator>,
    diagnostics: Arc<WatcherDiagnosticsStore>,
) {
    tauri::async_runtime::spawn(async move {
        let mut sys = System::new();
        let mut last_seen_mtime: HashMap<String, u64> = HashMap::new();
        let mut last_running: HashMap<String, bool> = HashMap::new();

        sys.refresh_processes(ProcessesToUpdate::All, true);
        for provider in registry.all() {
            let sig = provider.activity_signal(&sys);
            last_seen_mtime.insert(provider.id().to_string(), sig.latest_mtime_unix);
            last_running.insert(provider.id().to_string(), sig.process_running);
        }

        loop {
            tokio::time::sleep(Duration::from_secs(20)).await;

            let cfg = match config.lock() {
                Ok(g) => g.clone(),
                Err(_) => continue,
            };
            if !cfg.watcher.passive_watch_enabled {
                continue;
            }

            sys.refresh_processes(ProcessesToUpdate::All, true);

            for provider in registry.all() {
                let pid = provider.id();
                let settings = cfg.providers.get(pid).cloned();
                let detection = provider.detect(settings.as_ref(), &sys);
                let is_enabled = settings
                    .as_ref()
                    .and_then(|s| s.enabled)
                    .unwrap_or(detection.installed);
                if !is_enabled {
                    continue;
                }

                let sig = provider.activity_signal(&sys);
                let prev_mtime = *last_seen_mtime.get(pid).unwrap_or(&0);
                let prev_running = *last_running.get(pid).unwrap_or(&false);

                let mtime_advanced = sig.latest_mtime_unix > prev_mtime.saturating_add(5);
                let process_transition = sig.process_running != prev_running;
                let active_usage = sig.process_running || mtime_advanced || process_transition;

                last_seen_mtime.insert(pid.to_string(), sig.latest_mtime_unix);
                last_running.insert(pid.to_string(), sig.process_running);

                if !active_usage {
                    continue;
                }

                let now = Utc::now();
                let profile = SyncFrequencyProfile::from_str_or_default(&cfg.watcher.sync_frequency);
                diagnostics.record_detected(pid, now.to_rfc3339());

                // Path A: Local CLI fetch (preferred when available, e.g. Antigravity with agy CLI)
                if detection.supports_local_fetch {
                    match cooldown.try_acquire_passive(pid, now.timestamp(), profile) {
                        GateOutcome::Allowed {
                            jitter_secs,
                            next_allowed_unix,
                            ..
                        } => {
                            if let Some(st) = diagnostics.record_outcome(
                                pid,
                                "in_progress",
                                Some(format!("ローカル CLI 同期待機中 ({}秒ジッター)", jitter_secs)),
                                None,
                                Some(next_allowed_unix),
                            ) {
                                let _ = app.emit("watcher-status-updated", &st);
                            }

                            let app_clone = app.clone();
                            let snapshots_clone = Arc::clone(&snapshots);
                            let registry_clone = Arc::clone(&registry);
                            let cooldown_clone = Arc::clone(&cooldown);
                            let diag_clone = Arc::clone(&diagnostics);
                            let pid_owned = pid.to_string();
                            let settings_clone = settings.clone();

                            tauri::async_runtime::spawn(async move {
                                tokio::time::sleep(Duration::from_secs(jitter_secs)).await;

                                let fetch_res = tokio::task::spawn_blocking({
                                    let pid_inner = pid_owned.clone();
                                    move || {
                                        registry_clone
                                            .get(&pid_inner)
                                            .ok_or_else(|| "unknown provider".to_string())
                                            .and_then(|p| p.fetch_local(settings_clone.as_ref()))
                                    }
                                })
                                .await;

                                cooldown_clone.release(&pid_owned);

                                match fetch_res {
                                    Ok(Ok(snap)) => {
                                        let changed = {
                                            if let Ok(mut map) = snapshots_clone.lock() {
                                                let diff = snapshot_usage_changed(
                                                    map.get(&snap.provider_id),
                                                    &snap,
                                                );
                                                map.insert(snap.provider_id.clone(), snap.clone());
                                                save_cached_snapshots(&map);
                                                diff
                                            } else {
                                                true
                                            }
                                        };
                                        let next_unix = cooldown_clone.record_snapshot_delta(
                                            &pid_owned,
                                            changed,
                                            profile,
                                            Utc::now().timestamp(),
                                        );
                                        let _ = app_clone.emit("usage-updated", &snap);
                                        if let Some(st) = diag_clone.record_outcome(
                                            &pid_owned,
                                            "succeeded",
                                            Some("ローカル CLI から取得しました".to_string()),
                                            Some(Utc::now().to_rfc3339()),
                                            next_unix,
                                        ) {
                                            let _ = app_clone.emit("watcher-status-updated", &st);
                                        }
                                    }
                                    Ok(Err(err)) => {
                                        if let Some(st) = diag_clone.record_outcome(
                                            &pid_owned,
                                            "failed",
                                            Some(err),
                                            Some(Utc::now().to_rfc3339()),
                                            None,
                                        ) {
                                            let _ = app_clone.emit("watcher-status-updated", &st);
                                        }
                                    }
                                    Err(_) => {}
                                }
                            });
                        }
                        GateOutcome::Deferred { defer_secs } => {
                            if let Some(st) = diagnostics.record_outcome(
                                pid,
                                "deferred",
                                Some(format!("自然なためらい遅延 (約{}分後に再判定)", defer_secs.div_ceil(60))),
                                None,
                                cooldown.next_allowed_unix(pid),
                            ) {
                                let _ = app.emit("watcher-status-updated", &st);
                            }
                        }
                        GateOutcome::Desynced { wait_secs } => {
                            if let Some(st) = diagnostics.record_outcome(
                                pid,
                                "desynced",
                                Some(format!("他プロバイダーと時間分散中 (約{}秒後)", wait_secs)),
                                None,
                                cooldown.next_allowed_unix(pid),
                            ) {
                                let _ = app.emit("watcher-status-updated", &st);
                            }
                        }
                        GateOutcome::CoolingDown { remaining_secs } => {
                            let _ = diagnostics.record_outcome(
                                pid,
                                "cooling_down",
                                Some(format!("クールダウン中 (残り約{}分)", remaining_secs.div_ceil(60))),
                                None,
                                cooldown.next_allowed_unix(pid),
                            );
                        }
                        GateOutcome::InFlight => {}
                    }
                    continue;
                }

                // Path B: Opt-in silent background WebView sync (Gemini / Muse / CLI-less Antigravity)
                if detection.supports_webview_sync && cfg.is_background_sync_enabled(pid) {
                    if bg_sync.is_manual_window_actively_open(&app) {
                        let _ = diagnostics.record_outcome(
                            pid,
                            "skipped_manual",
                            Some("手動 WebView ウィンドウが開いているためスキップ".to_string()),
                            None,
                            cooldown.next_allowed_unix(pid),
                        );
                        continue;
                    }
                    let Some(spec) = provider.webview_sync_spec() else {
                        continue;
                    };

                    match cooldown.try_acquire_passive(pid, now.timestamp(), profile) {
                        GateOutcome::Allowed {
                            jitter_secs,
                            next_allowed_unix,
                            ..
                        } => {
                            if let Some(st) = diagnostics.record_outcome(
                                pid,
                                "in_progress",
                                Some(format!(
                                    "非表示 WebView 同期を実行中 ({}秒ジッター後)",
                                    jitter_secs
                                )),
                                None,
                                Some(next_allowed_unix),
                            ) {
                                let _ = app.emit("watcher-status-updated", &st);
                            }

                            let app_clone = app.clone();
                            let snapshots_clone = Arc::clone(&snapshots);
                            let cooldown_clone = Arc::clone(&cooldown);
                            let bg_sync_clone = Arc::clone(&bg_sync);
                            let diag_clone = Arc::clone(&diagnostics);
                            let pid_owned = pid.to_string();
                            let display_name = provider.display_name().to_string();

                            tauri::async_runtime::spawn(async move {
                                tokio::time::sleep(Duration::from_secs(jitter_secs)).await;

                                let outcome = run_background_sync_once(
                                    app_clone.clone(),
                                    spec,
                                    bg_sync_clone,
                                    Duration::from_secs(BG_SYNC_TIMEOUT_SECS),
                                    false,
                                )
                                .await;

                                cooldown_clone.release(&pid_owned);
                                apply_bg_sync_outcome(
                                    &app_clone,
                                    &pid_owned,
                                    &display_name,
                                    &outcome,
                                    &snapshots_clone,
                                    &diag_clone,
                                    Some(&cooldown_clone),
                                );
                            });
                        }
                        GateOutcome::Deferred { defer_secs } => {
                            if let Some(st) = diagnostics.record_outcome(
                                pid,
                                "deferred",
                                Some(format!("自然なためらい遅延 (約{}分後に再判定)", defer_secs.div_ceil(60))),
                                None,
                                cooldown.next_allowed_unix(pid),
                            ) {
                                let _ = app.emit("watcher-status-updated", &st);
                            }
                        }
                        GateOutcome::Desynced { wait_secs } => {
                            if let Some(st) = diagnostics.record_outcome(
                                pid,
                                "desynced",
                                Some(format!("他プロバイダーと時間分散中 (約{}秒後)", wait_secs)),
                                None,
                                cooldown.next_allowed_unix(pid),
                            ) {
                                let _ = app.emit("watcher-status-updated", &st);
                            }
                        }
                        GateOutcome::CoolingDown { remaining_secs } => {
                            let _ = diagnostics.record_outcome(
                                pid,
                                "cooling_down",
                                Some(format!("クールダウン中 (残り約{}分)", remaining_secs.div_ceil(60))),
                                None,
                                cooldown.next_allowed_unix(pid),
                            );
                        }
                        GateOutcome::InFlight => {}
                    }
                    continue;
                }

                // Path C: Background sync disabled -> never open WebView; only update stale indicator
                if detection.supports_webview_sync {
                    let stale_hours = cfg.watcher.stale_warning_hours as i64;
                    if let Ok(mut map) = snapshots.lock() {
                        if let Some(existing) = map.get_mut(pid) {
                            let stale =
                                is_timestamp_stale(&existing.updated_at, Utc::now(), stale_hours);
                            if stale && !existing.needs_user_sync {
                                existing.needs_user_sync = true;
                                let cloned = existing.clone();
                                save_cached_snapshots(&map);
                                let _ = app.emit("usage-updated", &cloned);
                            }
                        }
                    }
                }
            }
        }
    });
}

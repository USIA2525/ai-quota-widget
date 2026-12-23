mod config;
mod cooldown;
mod keyring_store;
mod platform;
mod providers;
mod watcher;
mod webview_sync;

use config::{
    load_cached_snapshots, load_or_create_config, save_cached_snapshots, save_config_to_disk,
    ProviderSettings, WidgetConfig,
};
use cooldown::{CooldownManager, GateOutcome, SyncFrequencyProfile};
use platform::{
    apply_view_mode_width, apply_window_anchor, detect_platform, persist_window_position,
    persist_window_size, restore_window_size, sync_autostart, PlatformInfo,
};
use providers::{ProviderDetection, ProviderRegistry, ProviderSnapshot};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use sysinfo::{ProcessesToUpdate, System};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, State, WebviewWindow, WindowEvent,
};
use watcher::{
    apply_bg_sync_outcome, snapshot_usage_changed, ProviderWatcherStatus, WatcherDiagnosticsStore,
};
use webview_sync::{
    open_provider_sync_window, run_background_sync_once, validate_sync_webview_origin,
    BgSyncCoordinator, BgSyncEvent, BG_SYNC_TIMEOUT_SECS, BG_SYNC_WEBVIEW_LABEL,
    SYNC_WEBVIEW_LABEL,
};

struct AppState {
    config: Arc<Mutex<WidgetConfig>>,
    snapshots: Arc<Mutex<HashMap<String, ProviderSnapshot>>>,
    registry: Arc<ProviderRegistry>,
    cooldown: Arc<CooldownManager>,
    bg_sync: Arc<BgSyncCoordinator>,
    diagnostics: Arc<WatcherDiagnosticsStore>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RefreshPayload {
    snapshots: HashMap<String, ProviderSnapshot>,
}

/// Defense-in-depth window label guard ensuring isolated `sync-webview` can never invoke
/// privileged desktop commands even if capability rules were misconfigured.
fn ensure_local_window(window: &WebviewWindow) -> Result<(), String> {
    let label = window.label();
    if label == "main" || label == "settings" {
        Ok(())
    } else {
        Err("command is not permitted from this window".to_string())
    }
}

fn show_settings_window(app: &AppHandle) -> Result<(), String> {
    let win = app
        .get_webview_window("settings")
        .ok_or_else(|| "settings window not found".to_string())?;
    let _ = win.unminimize();
    let _ = win.center();
    let _ = win.show();
    let _ = win.set_focus();
    let _ = app.emit("settings-opened", ());
    Ok(())
}

#[tauri::command]
fn get_config(window: WebviewWindow, state: State<AppState>) -> Result<WidgetConfig, String> {
    ensure_local_window(&window)?;
    let guard = state.config.lock().map_err(|e| e.to_string())?;
    Ok(guard.clone())
}

#[tauri::command]
fn save_config(
    window: WebviewWindow,
    app: AppHandle,
    state: State<AppState>,
    config: WidgetConfig,
) -> Result<WidgetConfig, String> {
    ensure_local_window(&window)?;
    let clean = config::sanitize_config(config);
    save_config_to_disk(&clean)?;
    let _ = sync_autostart(clean.window.launch_at_login);

    if let Some(main_win) = app.get_webview_window("main") {
        let _ = main_win.set_always_on_top(clean.window.always_on_top);
        apply_view_mode_width(&main_win, &clean.window.view_mode, &clean.window.ui_scale);
        apply_window_anchor(&main_win, &clean.window);
    }

    let profile = SyncFrequencyProfile::from_str_or_default(&clean.watcher.sync_frequency);
    let clamped = state
        .cooldown
        .clamp_to_profile(profile, chrono::Utc::now().timestamp());

    {
        let mut guard = state.config.lock().map_err(|e| e.to_string())?;
        *guard = clean.clone();
    }
    let _ = app.emit("config-updated", &clean);

    if clamped > 0 {
        let diag_map = state
            .diagnostics
            .snapshot_all(&state.registry, &state.cooldown);
        for st in diag_map.values() {
            let _ = app.emit("watcher-status-updated", st);
        }
    }
    Ok(clean)
}

#[tauri::command]
fn get_platform_info(window: WebviewWindow) -> Result<PlatformInfo, String> {
    ensure_local_window(&window)?;
    Ok(detect_platform())
}

#[tauri::command]
fn open_settings_window(window: WebviewWindow, app: AppHandle) -> Result<(), String> {
    ensure_local_window(&window)?;
    show_settings_window(&app)
}

#[tauri::command]
fn toggle_position_lock(
    window: WebviewWindow,
    app: AppHandle,
    state: State<AppState>,
) -> Result<WidgetConfig, String> {
    ensure_local_window(&window)?;
    let mut cfg = {
        let guard = state.config.lock().map_err(|e| e.to_string())?;
        guard.clone()
    };

    let next_locked = !cfg.window.position_locked;
    cfg.window.position_locked = next_locked;

    if next_locked {
        if let Some(main_win) = app.get_webview_window("main") {
            if let Ok(pos) = main_win.outer_position() {
                cfg.window.anchor = "custom".to_string();
                cfg.window.custom_x = pos.x;
                cfg.window.custom_y = pos.y;
                persist_window_position(pos.x, pos.y);
            }
        }
    } else if cfg.window.anchor == "custom" {
        cfg.window.anchor = "free".to_string();
    }

    save_config_to_disk(&cfg)?;
    {
        let mut guard = state.config.lock().map_err(|e| e.to_string())?;
        *guard = cfg.clone();
    }
    let _ = app.emit("config-updated", &cfg);
    Ok(cfg)
}

#[tauri::command]
async fn discover_providers(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Vec<ProviderDetection>, String> {
    ensure_local_window(&window)?;
    let cfg = state.config.lock().map_err(|e| e.to_string())?.clone();
    let registry = Arc::clone(&state.registry);

    tokio::task::spawn_blocking(move || {
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::All, true);
        registry
            .all()
            .iter()
            .map(|p| p.detect(cfg.providers.get(p.id()), &sys))
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_cached_snapshots(
    window: WebviewWindow,
    state: State<AppState>,
) -> Result<HashMap<String, ProviderSnapshot>, String> {
    ensure_local_window(&window)?;
    let guard = state.snapshots.lock().map_err(|e| e.to_string())?;
    Ok(guard.clone())
}

#[tauri::command]
async fn refresh_provider(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<ProviderSnapshot, String> {
    ensure_local_window(&window)?;

    let cfg = state.config.lock().map_err(|e| e.to_string())?.clone();
    let settings = cfg.providers.get(&provider_id).cloned();

    let now_unix = chrono::Utc::now().timestamp();
    let profile = SyncFrequencyProfile::from_str_or_default(&cfg.watcher.sync_frequency);
    match state
        .cooldown
        .try_acquire_manual(&provider_id, now_unix, profile)
    {
        GateOutcome::Allowed { .. } => {}
        GateOutcome::InFlight => {
            if let Some(cached) = state
                .snapshots
                .lock()
                .ok()
                .and_then(|m| m.get(&provider_id).cloned())
            {
                return Ok(cached);
            }
            return Err("refresh already in progress".to_string());
        }
        GateOutcome::CoolingDown { remaining_secs } => {
            if let Some(cached) = state
                .snapshots
                .lock()
                .ok()
                .and_then(|m| m.get(&provider_id).cloned())
            {
                return Ok(cached);
            }
            return Err(format!(
                "duplicate refresh guard active ({}s remaining)",
                remaining_secs
            ));
        }
        GateOutcome::Deferred { .. } | GateOutcome::Desynced { .. } => {}
    }

    let registry = Arc::clone(&state.registry);
    let pid_clone = provider_id.clone();
    let result = tokio::task::spawn_blocking(move || {
        let provider = registry
            .get(&pid_clone)
            .ok_or_else(|| format!("unknown provider: {}", pid_clone))?;
        provider.fetch_local(settings.as_ref())
    })
    .await
    .map_err(|e| e.to_string())?;

    state.cooldown.release(&provider_id);

    match result {
        Ok(snap) => {
            if let Ok(mut map) = state.snapshots.lock() {
                map.insert(snap.provider_id.clone(), snap.clone());
                save_cached_snapshots(&map);
            }
            let _ = app.emit("usage-updated", &snap);
            Ok(snap)
        }
        Err(err) => {
            // Preserve existing metrics if present while surfacing a clean status error
            let fallback = {
                let mut map = state.snapshots.lock().map_err(|e| e.to_string())?;
                if let Some(existing) = map.get_mut(&provider_id) {
                    existing.error = Some(err.clone());
                    existing.clone()
                } else {
                    let display_name = state
                        .registry
                        .get(&provider_id)
                        .map(|p| p.display_name().to_string())
                        .unwrap_or_else(|| provider_id.clone());
                    ProviderSnapshot {
                        provider_id: provider_id.clone(),
                        display_name,
                        ok: false,
                        error: Some(err),
                        source_mode: "none".to_string(),
                        updated_at: chrono::Utc::now().to_rfc3339(),
                        metrics: Vec::new(),
                        extra_tokens: None,
                        needs_user_sync: false,
                        schema_version: 2,
                    }
                }
            };
            Ok(fallback)
        }
    }
}

#[tauri::command]
async fn refresh_all_providers(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<RefreshPayload, String> {
    ensure_local_window(&window)?;
    let cfg = state.config.lock().map_err(|e| e.to_string())?.clone();
    let registry = Arc::clone(&state.registry);

    let detections = tokio::task::spawn_blocking({
        let cfg_clone = cfg.clone();
        let reg_clone = Arc::clone(&registry);
        move || {
            let mut sys = System::new();
            sys.refresh_processes(ProcessesToUpdate::All, true);
            reg_clone
                .all()
                .iter()
                .map(|p| p.detect(cfg_clone.providers.get(p.id()), &sys))
                .collect::<Vec<_>>()
        }
    })
    .await
    .map_err(|e| e.to_string())?;

    for det in detections {
        let enabled = cfg
            .providers
            .get(&det.provider_id)
            .and_then(|s| s.enabled)
            .unwrap_or(det.installed);
        if !enabled || !det.supports_local_fetch {
            continue;
        }
        let _ = refresh_provider(window.clone(), app.clone(), state.clone(), det.provider_id).await;
    }

    let snaps = state.snapshots.lock().map_err(|e| e.to_string())?.clone();
    Ok(RefreshPayload { snapshots: snaps })
}

#[tauri::command]
fn import_provider_text(
    window: WebviewWindow,
    app: AppHandle,
    state: State<AppState>,
    provider_id: String,
    raw_text: String,
) -> Result<ProviderSnapshot, String> {
    ensure_local_window(&window)?;
    let provider = state
        .registry
        .get(&provider_id)
        .ok_or_else(|| format!("unknown provider: {}", provider_id))?;

    let mut snap = provider.parse_manual_text(&raw_text)?;
    snap.source_mode = "manual".to_string();

    let changed = {
        let mut map = state.snapshots.lock().map_err(|e| e.to_string())?;
        let diff = snapshot_usage_changed(map.get(&snap.provider_id), &snap);
        map.insert(snap.provider_id.clone(), snap.clone());
        save_cached_snapshots(&map);
        diff
    };

    let profile = state
        .config
        .lock()
        .map(|c| SyncFrequencyProfile::from_str_or_default(&c.watcher.sync_frequency))
        .unwrap_or(SyncFrequencyProfile::Frequent);
    let _ = state.cooldown.record_snapshot_delta(
        &provider_id,
        changed,
        profile,
        chrono::Utc::now().timestamp(),
    );
    let _ = app.emit("usage-updated", &snap);
    Ok(snap)
}

#[tauri::command]
async fn open_sync_webview(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<(), String> {
    ensure_local_window(&window)?;
    let spec = {
        let provider = state
            .registry
            .get(&provider_id)
            .ok_or_else(|| format!("unknown provider: {}", provider_id))?;
        provider
            .webview_sync_spec()
            .ok_or_else(|| format!("provider '{}' does not use WebView sync", provider_id))?
    };

    let bg_sync = Arc::clone(&state.bg_sync);
    tokio::task::spawn_blocking(move || open_provider_sync_window(&app, &spec, &bg_sync))
        .await
        .map_err(|e| format!("failed to join sync WebView task: {}", e))?
}

#[tauri::command]
async fn close_sync_webview(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    ensure_local_window(&window)?;
    if let Some(sync_win) = app.get_webview_window(SYNC_WEBVIEW_LABEL) {
        let _ = sync_win.close();
    }
    state.bg_sync.set_manual_open(false);
    Ok(())
}

/// The ONLY command accessible from the isolated `sync-webview` / `bg-sync-webview` windows.
/// Verifies both window label and actual live HTTPS origin before parsing text in Rust.
#[tauri::command]
fn submit_webview_snapshot(
    window: WebviewWindow,
    app: AppHandle,
    state: State<AppState>,
    provider_id: String,
    raw_text: String,
) -> Result<(), String> {
    let label = window.label();
    let is_bg = label == BG_SYNC_WEBVIEW_LABEL;
    if label != SYNC_WEBVIEW_LABEL && !is_bg {
        return Err("submit_webview_snapshot may only be called from sync-webview".to_string());
    }
    let live_url = window
        .url()
        .map_err(|e| format!("failed to inspect sync WebView URL: {}", e))?;
    validate_sync_webview_origin(&provider_id, &live_url)?;

    if raw_text.len() > 65_536 {
        return Err("payload exceeds maximum allowed size".to_string());
    }

    let provider = state
        .registry
        .get(&provider_id)
        .ok_or_else(|| format!("unknown provider: {}", provider_id))?;
    let mut snap = provider.parse_webview_text(&raw_text)?;
    snap.source_mode = if is_bg {
        "webview_bg".to_string()
    } else {
        "webview".to_string()
    };
    snap.needs_user_sync = false;
    snap.error = None;
    snap.schema_version = 2;

    let changed = {
        let mut map = state.snapshots.lock().map_err(|e| e.to_string())?;
        let diff = snapshot_usage_changed(map.get(&snap.provider_id), &snap);
        map.insert(snap.provider_id.clone(), snap.clone());
        save_cached_snapshots(&map);
        diff
    };

    let profile = state
        .config
        .lock()
        .map(|c| SyncFrequencyProfile::from_str_or_default(&c.watcher.sync_frequency))
        .unwrap_or(SyncFrequencyProfile::Frequent);
    let _ = state.cooldown.record_snapshot_delta(
        &provider_id,
        changed,
        profile,
        chrono::Utc::now().timestamp(),
    );

    // Mark provider as WebView-linked so future auto-discovery retains it cleanly
    {
        if let Ok(mut cfg) = state.config.lock() {
            let entry = cfg
                .providers
                .entry(provider_id.clone())
                .or_insert_with(ProviderSettings::default);
            if !entry.webview_linked {
                entry.webview_linked = true;
                let _ = save_config_to_disk(&cfg);
                let _ = app.emit("config-updated", &*cfg);
            }
        }
    }

    let _ = app.emit("usage-updated", &snap);

    if is_bg {
        state.bg_sync.notify(&provider_id, BgSyncEvent::Succeeded);
        let _ = window.close();
    }
    Ok(())
}

#[tauri::command]
fn get_watcher_diagnostics(
    window: WebviewWindow,
    state: State<AppState>,
) -> Result<HashMap<String, ProviderWatcherStatus>, String> {
    ensure_local_window(&window)?;
    Ok(state
        .diagnostics
        .snapshot_all(&state.registry, &state.cooldown))
}

#[tauri::command]
async fn trigger_background_sync_now(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<ProviderWatcherStatus, String> {
    ensure_local_window(&window)?;

    let (spec, display_name) = {
        let provider = state
            .registry
            .get(&provider_id)
            .ok_or_else(|| format!("unknown provider: {}", provider_id))?;
        let spec = provider
            .webview_sync_spec()
            .ok_or_else(|| format!("provider '{}' does not support WebView sync", provider_id))?;
        (spec, provider.display_name().to_string())
    };

    if let Some(st) = state.diagnostics.record_outcome(
        &provider_id,
        "in_progress",
        Some("手動テストによる非表示 WebView 同期を実行中...".to_string()),
        None,
        state.cooldown.next_allowed_unix(&provider_id),
    ) {
        let _ = app.emit("watcher-status-updated", &st);
    }

    let outcome = run_background_sync_once(
        app.clone(),
        spec,
        Arc::clone(&state.bg_sync),
        std::time::Duration::from_secs(BG_SYNC_TIMEOUT_SECS),
        true,
    )
    .await;

    apply_bg_sync_outcome(
        &app,
        &provider_id,
        &display_name,
        &outcome,
        &state.snapshots,
        &state.diagnostics,
        None,
    );

    let all = state
        .diagnostics
        .snapshot_all(&state.registry, &state.cooldown);
    Ok(all
        .get(&provider_id)
        .cloned()
        .unwrap_or_else(|| ProviderWatcherStatus::empty(&provider_id)))
}

#[tauri::command]
fn set_provider_secret(
    window: WebviewWindow,
    key: String,
    value: String,
) -> Result<(), String> {
    ensure_local_window(&window)?;
    keyring_store::store_secret(&key, &value)
}

#[tauri::command]
fn has_provider_secret(window: WebviewWindow, key: String) -> Result<bool, String> {
    ensure_local_window(&window)?;
    keyring_store::has_secret(&key)
}

#[tauri::command]
fn delete_provider_secret(window: WebviewWindow, key: String) -> Result<(), String> {
    ensure_local_window(&window)?;
    keyring_store::delete_secret(&key)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let initial_cfg = load_or_create_config();
    let initial_snapshots = load_cached_snapshots();

    let shared_cfg = Arc::new(Mutex::new(initial_cfg.clone()));
    let shared_snapshots = Arc::new(Mutex::new(initial_snapshots));
    let shared_registry = Arc::new(ProviderRegistry::with_builtin());
    let shared_cooldown = Arc::new(CooldownManager::load_default());
    let initial_profile =
        SyncFrequencyProfile::from_str_or_default(&initial_cfg.watcher.sync_frequency);
    let _ = shared_cooldown.clamp_to_profile(initial_profile, chrono::Utc::now().timestamp());
    let shared_bg_sync = Arc::new(BgSyncCoordinator::new());
    let shared_diagnostics = Arc::new(WatcherDiagnosticsStore::new());

    let app_state = AppState {
        config: Arc::clone(&shared_cfg),
        snapshots: Arc::clone(&shared_snapshots),
        registry: Arc::clone(&shared_registry),
        cooldown: Arc::clone(&shared_cooldown),
        bg_sync: Arc::clone(&shared_bg_sync),
        diagnostics: Arc::clone(&shared_diagnostics),
    };

    tauri::Builder::default()
        .manage(app_state)
        .setup(move |app| {
            let _ = sync_autostart(initial_cfg.window.launch_at_login);

            if let Some(main_win) = app.get_webview_window("main") {
                restore_window_size(
                    &main_win,
                    &initial_cfg.window.view_mode,
                    &initial_cfg.window.ui_scale,
                );
                let _ = main_win.set_always_on_top(initial_cfg.window.always_on_top);
                apply_window_anchor(&main_win, &initial_cfg.window);

                let cfg_for_events = Arc::clone(&shared_cfg);
                let win_clone = main_win.clone();
                main_win.on_window_event(move |event| match event {
                    WindowEvent::Moved(pos) => {
                        let locked = cfg_for_events
                            .lock()
                            .map(|c| c.window.position_locked)
                            .unwrap_or(false);
                        if !locked {
                            persist_window_position(pos.x, pos.y);
                        }
                    }
                    WindowEvent::Resized(size) => {
                        persist_window_size(size.width, size.height);
                    }
                    WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        let _ = win_clone.hide();
                    }
                    _ => {}
                });
            }

            if let Some(settings_win) = app.get_webview_window("settings") {
                let sw_clone = settings_win.clone();
                settings_win.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        let _ = sw_clone.hide();
                    }
                });
            }

            let show_item = MenuItem::with_id(app, "toggle", "表示 / 非表示", true, None::<&str>)?;
            let refresh_item =
                MenuItem::with_id(app, "refresh", "ローカルプロバイダーを更新", true, None::<&str>)?;
            let settings_item = MenuItem::with_id(app, "settings", "設定", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "終了", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &refresh_item, &settings_item, &quit_item])?;

            let mut tray_builder = TrayIconBuilder::new()
                .menu(&menu)
                .tooltip("AI Quota Widget")
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "toggle" => {
                        if let Some(win) = app.get_webview_window("main") {
                            if win.is_visible().unwrap_or(false) {
                                let _ = win.hide();
                            } else {
                                let _ = win.show();
                                let _ = win.set_focus();
                            }
                        }
                    }
                    "refresh" => {
                        let _ = app.emit("tray-refresh-requested", ());
                    }
                    "settings" => {
                        let _ = show_settings_window(app);
                    }
                    "quit" => {
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        if let Some(win) = app.get_webview_window("main") {
                            if win.is_visible().unwrap_or(false) {
                                let _ = win.hide();
                            } else {
                                let _ = win.show();
                                let _ = win.set_focus();
                            }
                        }
                    }
                });

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            let _ = tray_builder.build(app)?;

            watcher::spawn_passive_watcher(
                app.handle().clone(),
                Arc::clone(&shared_cfg),
                Arc::clone(&shared_snapshots),
                Arc::clone(&shared_registry),
                Arc::clone(&shared_cooldown),
                Arc::clone(&shared_bg_sync),
                Arc::clone(&shared_diagnostics),
            );

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_config,
            save_config,
            get_platform_info,
            open_settings_window,
            toggle_position_lock,
            discover_providers,
            get_cached_snapshots,
            refresh_all_providers,
            refresh_provider,
            import_provider_text,
            open_sync_webview,
            close_sync_webview,
            submit_webview_snapshot,
            get_watcher_diagnostics,
            trigger_background_sync_now,
            set_provider_secret,
            has_provider_secret,
            delete_provider_secret,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

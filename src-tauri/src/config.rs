use crate::providers::ProviderSnapshot;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

const APP_DIR_NAME: &str = "ai-quota-widget";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowSettings {
    #[serde(default = "default_true")]
    pub always_on_top: bool,
    #[serde(default)]
    pub launch_at_login: bool,
    #[serde(default)]
    pub position_locked: bool,
    #[serde(default = "default_anchor")]
    pub anchor: String,
    #[serde(default)]
    pub custom_x: i32,
    #[serde(default)]
    pub custom_y: i32,
    #[serde(default = "default_margin")]
    pub margin_px: i32,
    #[serde(default = "default_opacity")]
    pub opacity: f64,
    #[serde(default = "default_view_mode")]
    pub view_mode: String,
    #[serde(default = "default_gauge_style")]
    pub gauge_style: String,
    #[serde(default = "default_ui_scale")]
    pub ui_scale: String,
    #[serde(default = "default_warn_pct")]
    pub warn_threshold_pct: f64,
    #[serde(default = "default_crit_pct")]
    pub critical_threshold_pct: f64,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self {
            always_on_top: true,
            launch_at_login: false,
            position_locked: false,
            anchor: default_anchor(),
            custom_x: 0,
            custom_y: 0,
            margin_px: default_margin(),
            opacity: default_opacity(),
            view_mode: default_view_mode(),
            gauge_style: default_gauge_style(),
            ui_scale: default_ui_scale(),
            warn_threshold_pct: default_warn_pct(),
            critical_threshold_pct: default_crit_pct(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSettings {
    /// None follows auto-discovery; Some(true/false) explicitly overrides visibility.
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub custom_cli_path: Option<String>,
    #[serde(default)]
    pub webview_linked: bool,
    /// None follows global `watcher.auto_background_sync`; Some(true/false) overrides per provider.
    #[serde(default)]
    pub auto_background_sync: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatcherSettings {
    #[serde(default = "default_true")]
    pub passive_watch_enabled: bool,
    /// Opt-in background WebView sync on local app activity (default: false for OSS safety).
    #[serde(default)]
    pub auto_background_sync: bool,
    /// Organic cooldown profile: "frequent" (5-15m), "balanced" (10-30m), "conservative" (30-90m).
    #[serde(default = "default_sync_frequency")]
    pub sync_frequency: String,
    #[serde(default = "default_stale_hours")]
    pub stale_warning_hours: u64,
}

impl Default for WatcherSettings {
    fn default() -> Self {
        Self {
            passive_watch_enabled: true,
            auto_background_sync: false,
            sync_frequency: default_sync_frequency(),
            stale_warning_hours: default_stale_hours(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetConfig {
    #[serde(default)]
    pub window: WindowSettings,
    #[serde(default)]
    pub providers: HashMap<String, ProviderSettings>,
    #[serde(default)]
    pub watcher: WatcherSettings,
}

impl WidgetConfig {
    pub fn is_background_sync_enabled(&self, provider_id: &str) -> bool {
        if let Some(override_val) = self
            .providers
            .get(provider_id)
            .and_then(|p| p.auto_background_sync)
        {
            return override_val;
        }
        self.watcher.auto_background_sync
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowState {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

fn default_true() -> bool {
    true
}

fn default_anchor() -> String {
    "free".to_string()
}

fn default_margin() -> i32 {
    16
}

fn default_opacity() -> f64 {
    0.92
}

fn default_view_mode() -> String {
    "ultra".to_string()
}

fn default_gauge_style() -> String {
    "ring".to_string()
}

fn default_ui_scale() -> String {
    "standard".to_string()
}

fn default_warn_pct() -> f64 {
    75.0
}

fn default_crit_pct() -> f64 {
    90.0
}

fn default_stale_hours() -> u64 {
    4
}

fn default_sync_frequency() -> String {
    "frequent".to_string()
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_DIR_NAME)
}

pub fn config_file_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn window_state_path() -> PathBuf {
    config_dir().join("window_state.json")
}

pub fn snapshots_cache_path() -> PathBuf {
    config_dir().join("snapshots_cache.json")
}

pub fn cooldown_state_path() -> PathBuf {
    config_dir().join("cooldown_state.json")
}

#[cfg(unix)]
pub fn set_owner_only_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
pub fn set_owner_only_permissions(_path: &Path) {}

pub fn write_private_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("failed to create config dir: {}", e))?;
    }
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_string_pretty(value)
        .map_err(|e| format!("failed to serialize json: {}", e))?;
    fs::write(&tmp, body).map_err(|e| format!("failed to write temp file: {}", e))?;
    set_owner_only_permissions(&tmp);
    fs::rename(&tmp, path).map_err(|e| format!("failed to finalize json file: {}", e))?;
    set_owner_only_permissions(path);
    Ok(())
}

pub fn sanitize_config(mut cfg: WidgetConfig) -> WidgetConfig {
    cfg.window.opacity = cfg.window.opacity.clamp(0.45, 1.0);
    cfg.window.margin_px = cfg.window.margin_px.clamp(0, 128);
    if cfg.window.view_mode != "ultra" && cfg.window.view_mode != "detail" {
        cfg.window.view_mode = "ultra".to_string();
    }
    if cfg.window.gauge_style != "ring" && cfg.window.gauge_style != "bar" {
        cfg.window.gauge_style = "ring".to_string();
    }
    if cfg.window.ui_scale != "compact"
        && cfg.window.ui_scale != "standard"
        && cfg.window.ui_scale != "large"
    {
        cfg.window.ui_scale = "standard".to_string();
    }
    cfg.window.warn_threshold_pct = cfg.window.warn_threshold_pct.clamp(10.0, 99.0);
    cfg.window.critical_threshold_pct = cfg
        .window
        .critical_threshold_pct
        .clamp(cfg.window.warn_threshold_pct, 100.0);
    cfg.watcher.stale_warning_hours = cfg.watcher.stale_warning_hours.clamp(1, 72);
    if cfg.watcher.sync_frequency != "frequent"
        && cfg.watcher.sync_frequency != "balanced"
        && cfg.watcher.sync_frequency != "conservative"
    {
        cfg.watcher.sync_frequency = default_sync_frequency();
    }
    cfg
}

pub fn load_or_create_config() -> WidgetConfig {
    let path = config_file_path();
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(cfg) = serde_json::from_str::<WidgetConfig>(&raw) {
            return sanitize_config(cfg);
        }
    }
    let cfg = WidgetConfig::default();
    let _ = save_config_to_disk(&cfg);
    cfg
}

pub fn save_config_to_disk(cfg: &WidgetConfig) -> Result<(), String> {
    let clean = sanitize_config(cfg.clone());
    write_private_json(&config_file_path(), &clean)
}

pub fn load_window_state() -> WindowState {
    fs::read_to_string(window_state_path())
        .ok()
        .and_then(|raw| serde_json::from_str::<WindowState>(&raw).ok())
        .unwrap_or_default()
}

pub fn save_window_state(state: &WindowState) {
    let _ = write_private_json(&window_state_path(), state);
}

/// Returns true if a cached snapshot is an invalid empty placeholder
/// (e.g. a legacy unverified false-positive all-0% snapshot with no reset timestamps).
pub fn is_invalid_empty_snapshot(snap: &ProviderSnapshot) -> bool {
    if !snap.ok {
        return false;
    }
    if snap.metrics.is_empty() {
        return true;
    }
    let all_zero_no_reset = snap.metrics.iter().all(|m| {
        m.used_pct <= 0.0
            && m.reset_at.is_none()
            && (m.reset_label.is_empty() || m.reset_label == "--")
    });
    if all_zero_no_reset
        && snap.schema_version < 2
        && snap.source_mode != "cli"
        && snap.source_mode != "cli_compat"
    {
        return true;
    }
    false
}

pub fn sanitize_cached_snapshots(map: &mut HashMap<String, ProviderSnapshot>) -> bool {
    let before = map.len();
    map.retain(|_, snap| !is_invalid_empty_snapshot(snap));
    map.len() != before
}

pub fn load_cached_snapshots() -> HashMap<String, ProviderSnapshot> {
    let mut map = fs::read_to_string(snapshots_cache_path())
        .ok()
        .and_then(|raw| serde_json::from_str::<HashMap<String, ProviderSnapshot>>(&raw).ok())
        .unwrap_or_default();
    if sanitize_cached_snapshots(&mut map) {
        save_cached_snapshots(&map);
    }
    map
}

pub fn save_cached_snapshots(snapshots: &HashMap<String, ProviderSnapshot>) {
    let _ = write_private_json(&snapshots_cache_path(), snapshots);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::QuotaMetric;

    #[test]
    fn discards_false_positive_all_zero_webview_cache_but_keeps_valid_data() {
        let mut map = HashMap::new();
        map.insert(
            "antigravity".to_string(),
            ProviderSnapshot {
                provider_id: "antigravity".into(),
                display_name: "Antigravity".into(),
                ok: true,
                error: None,
                source_mode: "webview_bg".into(),
                updated_at: "2026-12-23T08:00:00Z".into(),
                metrics: vec![QuotaMetric {
                    id: "g_5h".into(),
                    short_label: "G 5h".into(),
                    full_label: "Gemini 5h".into(),
                    used_pct: 0.0,
                    reset_at: None,
                    reset_label: "--".into(),
                }],
                extra_tokens: None,
                needs_user_sync: false,
                schema_version: 0,
            },
        );
        map.insert(
            "gemini".to_string(),
            ProviderSnapshot {
                provider_id: "gemini".into(),
                display_name: "Gemini".into(),
                ok: true,
                error: None,
                source_mode: "webview_bg".into(),
                updated_at: "2026-12-23T08:00:00Z".into(),
                metrics: vec![QuotaMetric {
                    id: "5h".into(),
                    short_label: "5h".into(),
                    full_label: "5h".into(),
                    used_pct: 20.0,
                    reset_at: Some("2026-12-23T11:00:00Z".into()),
                    reset_label: "3h00m".into(),
                }],
                extra_tokens: None,
                needs_user_sync: false,
                schema_version: 2,
            },
        );

        let changed = sanitize_cached_snapshots(&mut map);
        assert!(changed);
        assert!(!map.contains_key("antigravity"));
        assert!(map.contains_key("gemini"));
    }
}

use crate::config::ProviderSettings;
use crate::providers::parser::parse_muse_usage_text;
use crate::providers::{
    any_process_matching, find_executable, latest_dir_mtime, ActivitySignal, ProviderDetection,
    ProviderSnapshot, UsageProvider, WebViewSyncSpec,
};
use chrono::Utc;
use std::path::PathBuf;
use sysinfo::System;

pub struct MuseProvider;

impl MuseProvider {
    fn state_dirs() -> Vec<PathBuf> {
        let mut list = Vec::new();
        if let Some(cfg) = dirs::config_dir() {
            list.push(cfg.join("muse"));
            list.push(cfg.join("Muse"));
        }
        if let Some(local) = dirs::data_local_dir() {
            list.push(local.join("Programs").join("muse"));
            list.push(local.join("Muse"));
        }
        list
    }

    fn resolve_cli() -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        let names = ["muse.exe", "muse.cmd"];
        #[cfg(not(target_os = "windows"))]
        let names = ["muse"];

        find_executable(&names, &[])
    }
}

impl UsageProvider for MuseProvider {
    fn id(&self) -> &'static str {
        "muse"
    }

    fn display_name(&self) -> &'static str {
        "Muse"
    }

    fn detect(&self, settings: Option<&ProviderSettings>, sys: &System) -> ProviderDetection {
        let mut detected_paths = Vec::new();
        if let Some(cli) = Self::resolve_cli() {
            detected_paths.push(cli.display().to_string());
        }
        for dir in Self::state_dirs() {
            if dir.is_dir() {
                detected_paths.push(dir.display().to_string());
            }
        }

        let active_now = any_process_matching(sys, &["muse"]);
        let linked = settings.map(|s| s.webview_linked).unwrap_or(false);
        let installed = !detected_paths.is_empty() || active_now || linked;

        let summary = if linked {
            "Linked via built-in WebView session".to_string()
        } else if installed {
            "Muse local installation detected (sync via built-in WebView)".to_string()
        } else {
            "Web service (enable in Settings and use built-in WebView Sync)".to_string()
        };

        ProviderDetection {
            provider_id: self.id().to_string(),
            display_name: self.display_name().to_string(),
            installed,
            active_now,
            detected_paths,
            recommended_mode: "webview".to_string(),
            supports_webview_sync: true,
            supports_local_fetch: false,
            summary,
        }
    }

    fn activity_signal(&self, sys: &System) -> ActivitySignal {
        ActivitySignal {
            process_running: any_process_matching(sys, &["muse"]),
            latest_mtime_unix: latest_dir_mtime(&Self::state_dirs(), 3),
        }
    }

    fn fetch_local(&self, _settings: Option<&ProviderSettings>) -> Result<ProviderSnapshot, String> {
        Err(
            "Muse quota is read via the built-in WebView Sync or manual paste."
                .to_string(),
        )
    }

    fn parse_manual_text(&self, text: &str) -> Result<ProviderSnapshot, String> {
        let now = Utc::now();
        let (metrics, extra_tokens) = parse_muse_usage_text(text, now)?;
        Ok(ProviderSnapshot {
            provider_id: self.id().to_string(),
            display_name: self.display_name().to_string(),
            ok: true,
            error: None,
            source_mode: "webview".to_string(),
            updated_at: now.to_rfc3339(),
            metrics,
            extra_tokens,
            needs_user_sync: false,
            schema_version: 2,
        })
    }

    fn webview_sync_spec(&self) -> Option<WebViewSyncSpec> {
        Some(WebViewSyncSpec {
            provider_id: "muse",
            display_name: "Muse",
            target_url: "https://muse.ai/",
            background_url: "https://muse.ai/",
        })
    }
}

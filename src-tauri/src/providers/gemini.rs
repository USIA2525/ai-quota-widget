use crate::config::ProviderSettings;
use crate::providers::parser::parse_gemini_usage_text;
use crate::providers::{
    any_process_matching, find_executable, latest_dir_mtime, ActivitySignal, ProviderDetection,
    ProviderSnapshot, UsageProvider, WebViewSyncSpec,
};
use chrono::Utc;
use std::path::PathBuf;
use sysinfo::System;

pub struct GeminiProvider;

impl GeminiProvider {
    fn state_dirs() -> Vec<PathBuf> {
        let mut list = Vec::new();
        if let Some(home) = dirs::home_dir() {
            // Avoid `~/.gemini/antigravity` cross-triggering Gemini by checking Gemini-specific subpaths
            list.push(home.join(".gemini").join("tmp"));
            list.push(home.join(".config").join("gemini"));
        }
        if let Some(cfg) = dirs::config_dir() {
            list.push(cfg.join("gemini"));
            list.push(cfg.join("Gemini"));
        }
        if let Some(local) = dirs::data_local_dir() {
            list.push(local.join("Google").join("Gemini"));
        }
        list
    }

    fn desktop_app_paths() -> Vec<PathBuf> {
        let mut found = Vec::new();
        if let Some(local) = dirs::data_local_dir() {
            let win_exe = local.join("Google").join("Gemini").join("Gemini.exe");
            if win_exe.is_file() {
                found.push(win_exe);
            }
        }
        #[cfg(target_os = "macos")]
        {
            let app = PathBuf::from("/Applications/Gemini.app");
            if app.exists() {
                found.push(app);
            }
        }
        found
    }

    fn resolve_cli() -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        let names = ["gemini.exe", "gemini.cmd", "gemini.ps1"];
        #[cfg(not(target_os = "windows"))]
        let names = ["gemini"];

        find_executable(&names, &[])
    }
}

impl UsageProvider for GeminiProvider {
    fn id(&self) -> &'static str {
        "gemini"
    }

    fn display_name(&self) -> &'static str {
        "Gemini"
    }

    fn detect(&self, settings: Option<&ProviderSettings>, sys: &System) -> ProviderDetection {
        let mut detected_paths = Vec::new();
        for p in Self::desktop_app_paths() {
            detected_paths.push(p.display().to_string());
        }
        if let Some(cli) = Self::resolve_cli() {
            detected_paths.push(cli.display().to_string());
        }
        for dir in Self::state_dirs() {
            if dir.is_dir() {
                detected_paths.push(dir.display().to_string());
            }
        }

        let active_now = any_process_matching(sys, &["gemini"]);
        let linked = settings.map(|s| s.webview_linked).unwrap_or(false);
        let installed = !detected_paths.is_empty() || active_now || linked;

        let summary = if !Self::desktop_app_paths().is_empty() {
            "Gemini desktop app detected (sync via built-in WebView)".to_string()
        } else if Self::resolve_cli().is_some() {
            "Gemini CLI detected (sync via built-in WebView)".to_string()
        } else if installed {
            "Gemini local data detected (sync via built-in WebView)".to_string()
        } else {
            "Not detected on this PC (can be enabled manually)".to_string()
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
            process_running: any_process_matching(
                sys,
                &["gemini", "geminiapplauncher", "geminiconnector"],
            ),
            latest_mtime_unix: latest_dir_mtime(&Self::state_dirs(), 3),
        }
    }

    fn fetch_local(&self, _settings: Option<&ProviderSettings>) -> Result<ProviderSnapshot, String> {
        Err(
            "Gemini desktop/CLI does not expose quota percentages in local files. Use the built-in WebView Sync or manual paste."
                .to_string(),
        )
    }

    fn parse_manual_text(&self, text: &str) -> Result<ProviderSnapshot, String> {
        let now = Utc::now();
        let metrics = parse_gemini_usage_text(text, now)?;
        Ok(ProviderSnapshot {
            provider_id: self.id().to_string(),
            display_name: self.display_name().to_string(),
            ok: true,
            error: None,
            source_mode: "webview".to_string(),
            updated_at: now.to_rfc3339(),
            metrics,
            extra_tokens: None,
            needs_user_sync: false,
            schema_version: 2,
        })
    }

    fn webview_sync_spec(&self) -> Option<WebViewSyncSpec> {
        Some(WebViewSyncSpec {
            provider_id: "gemini",
            display_name: "Gemini",
            target_url: "https://gemini.google.com/usage",
            background_url: "https://gemini.google.com/usage",
        })
    }
}

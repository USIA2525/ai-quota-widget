use crate::config::ProviderSettings;
use crate::providers::parser::{
    parse_antigravity_compat_json, parse_antigravity_quota_text, parse_antigravity_webview_text,
};
use crate::providers::{
    any_process_matching, background_command, find_executable, latest_dir_mtime, ActivitySignal,
    ProviderDetection, ProviderSnapshot, UsageProvider, WebViewSyncSpec,
};
use chrono::Utc;
use std::path::PathBuf;
use sysinfo::System;

pub struct AntigravityProvider;

impl AntigravityProvider {
    fn state_dirs() -> Vec<PathBuf> {
        let mut list = Vec::new();
        if let Some(home) = dirs::home_dir() {
            list.push(home.join(".antigravity"));
            list.push(home.join(".gemini").join("antigravity"));
            list.push(home.join(".config").join("antigravity"));
            list.push(home.join(".local").join("share").join("antigravity"));
            list.push(home.join(".cache").join("antigravity"));
        }
        if let Some(cfg) = dirs::config_dir() {
            list.push(cfg.join("Antigravity"));
            list.push(cfg.join("antigravity"));
        }
        if let Some(local) = dirs::data_local_dir() {
            list.push(local.join("Programs").join("antigravity"));
        }
        list
    }

    fn resolve_primary_cli(settings: Option<&ProviderSettings>) -> Option<PathBuf> {
        if let Some(custom) = settings.and_then(|s| s.custom_cli_path.as_deref()) {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                let p = PathBuf::from(trimmed);
                if p.is_file() {
                    return Some(p);
                }
            }
        }

        let mut extra = Vec::new();
        if let Some(home) = dirs::home_dir() {
            extra.push(home.join(".local").join("bin").join("agy"));
            extra.push(home.join(".local").join("bin").join("agy.exe"));
            extra.push(home.join(".antigravity").join("bin").join("agy"));
            extra.push(home.join(".antigravity").join("bin").join("agy.exe"));
            extra.push(home.join(".gemini").join("antigravity").join("bin").join("agy.exe"));
            extra.push(home.join(".gemini").join("antigravity").join("bin").join("agy.cmd"));
            extra.push(home.join("scoop").join("shims").join("agy.exe"));
            extra.push(home.join("scoop").join("shims").join("agy.cmd"));
        }
        if let Some(cfg) = dirs::config_dir() {
            extra.push(cfg.join("npm").join("agy.cmd"));
            extra.push(cfg.join("npm").join("agy.ps1"));
        }
        if let Some(local) = dirs::data_local_dir() {
            for folder in ["antigravity", "Antigravity"] {
                let base = local.join("Programs").join(folder);
                extra.push(base.join("bin").join("agy.exe"));
                extra.push(base.join("bin").join("agy.cmd"));
                extra.push(base.join("resources").join("bin").join("agy.exe"));
                extra.push(base.join("resources").join("bin").join("agy.cmd"));
                extra.push(base.join("resources").join("app").join("bin").join("agy.exe"));
                extra.push(base.join("resources").join("app").join("bin").join("agy.cmd"));
            }
        }
        #[cfg(unix)]
        {
            extra.push(PathBuf::from("/usr/local/bin/agy"));
            extra.push(PathBuf::from("/opt/homebrew/bin/agy"));
        }

        #[cfg(target_os = "windows")]
        let names = ["agy.exe", "agy.cmd", "agy.bat", "agy"];
        #[cfg(not(target_os = "windows"))]
        let names = ["agy"];

        find_executable(&names, &extra)
    }

    fn resolve_compat_cli() -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        let names = [
            "agy-quota.exe",
            "agy-quota.cmd",
            "antigravity-usage.exe",
            "antigravity-usage.cmd",
        ];
        #[cfg(not(target_os = "windows"))]
        let names = ["agy-quota", "antigravity-usage"];

        find_executable(&names, &[])
    }

    fn desktop_app_paths() -> Vec<PathBuf> {
        let mut found = Vec::new();
        if let Some(local) = dirs::data_local_dir() {
            let win_exe = local
                .join("Programs")
                .join("antigravity")
                .join("Antigravity.exe");
            if win_exe.is_file() {
                found.push(win_exe);
            }
        }
        #[cfg(target_os = "macos")]
        {
            let app = PathBuf::from("/Applications/Antigravity.app");
            if app.exists() {
                found.push(app);
            }
        }
        found
    }
}

impl UsageProvider for AntigravityProvider {
    fn id(&self) -> &'static str {
        "antigravity"
    }

    fn display_name(&self) -> &'static str {
        "Antigravity"
    }

    fn detect(&self, settings: Option<&ProviderSettings>, sys: &System) -> ProviderDetection {
        let mut detected_paths = Vec::new();
        let primary_cli = Self::resolve_primary_cli(settings);
        let compat_cli = Self::resolve_compat_cli();

        if let Some(ref p) = primary_cli {
            detected_paths.push(p.display().to_string());
        }
        if let Some(ref p) = compat_cli {
            detected_paths.push(p.display().to_string());
        }
        for p in Self::desktop_app_paths() {
            detected_paths.push(p.display().to_string());
        }
        for dir in Self::state_dirs() {
            if dir.is_dir() {
                detected_paths.push(dir.display().to_string());
            }
        }

        let active_now = any_process_matching(sys, &["antigravity", "agy"]);
        let linked = settings.map(|s| s.webview_linked).unwrap_or(false);
        let installed = !detected_paths.is_empty() || active_now || linked;
        let supports_local_fetch = primary_cli.is_some() || compat_cli.is_some();

        let (recommended_mode, summary) = if primary_cli.is_some() {
            (
                "cli".to_string(),
                "agy CLI detected (CLI preferred; WebView sync also available)".to_string(),
            )
        } else if compat_cli.is_some() {
            (
                "cli_compat".to_string(),
                "Compatible quota CLI detected (WebView sync also available)".to_string(),
            )
        } else if installed {
            (
                "webview".to_string(),
                "Desktop app detected (WebView sync ready; agy CLI optional)".to_string(),
            )
        } else {
            (
                "webview".to_string(),
                "WebView sync available (or install agy CLI / set custom CLI path)".to_string(),
            )
        };

        ProviderDetection {
            provider_id: self.id().to_string(),
            display_name: self.display_name().to_string(),
            installed,
            active_now,
            detected_paths,
            recommended_mode,
            supports_webview_sync: true,
            supports_local_fetch,
            summary,
        }
    }

    fn activity_signal(&self, sys: &System) -> ActivitySignal {
        let process_running = any_process_matching(sys, &["antigravity", "agy"]);
        let latest_mtime_unix = latest_dir_mtime(&Self::state_dirs(), 3);
        ActivitySignal {
            process_running,
            latest_mtime_unix,
        }
    }

    fn fetch_local(&self, settings: Option<&ProviderSettings>) -> Result<ProviderSnapshot, String> {
        let now = Utc::now();

        if let Some(cli) = Self::resolve_primary_cli(settings) {
            // Try `agy -p /quota` first, then `agy usage --json` as fallback for newer CLI builds.
            if let Ok(output) = background_command(&cli).args(["-p", "/quota"]).output() {
                let combined = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                if let Ok(metrics) = parse_antigravity_quota_text(&combined, now) {
                    return Ok(ProviderSnapshot {
                        provider_id: self.id().to_string(),
                        display_name: self.display_name().to_string(),
                        ok: true,
                        error: None,
                        source_mode: "cli".to_string(),
                        updated_at: now.to_rfc3339(),
                        metrics,
                        extra_tokens: None,
                        needs_user_sync: false,
                        schema_version: 2,
                    });
                }
            }

            if let Ok(output) = background_command(&cli).args(["usage", "--json"]).output() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                if let Ok(metrics) = parse_antigravity_compat_json(&stdout, now) {
                    return Ok(ProviderSnapshot {
                        provider_id: self.id().to_string(),
                        display_name: self.display_name().to_string(),
                        ok: true,
                        error: None,
                        source_mode: "cli".to_string(),
                        updated_at: now.to_rfc3339(),
                        metrics,
                        extra_tokens: None,
                        needs_user_sync: false,
                        schema_version: 2,
                    });
                }
            }

            if let Ok(output) = background_command(&cli).args(["usage"]).output() {
                let combined = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                if let Ok(metrics) = parse_antigravity_quota_text(&combined, now) {
                    return Ok(ProviderSnapshot {
                        provider_id: self.id().to_string(),
                        display_name: self.display_name().to_string(),
                        ok: true,
                        error: None,
                        source_mode: "cli".to_string(),
                        updated_at: now.to_rfc3339(),
                        metrics,
                        extra_tokens: None,
                        needs_user_sync: false,
                        schema_version: 2,
                    });
                }
            }

            return Err(
                "could not extract Antigravity quota from agy CLI output. Check agy login status."
                    .to_string(),
            );
        }

        if let Some(compat) = Self::resolve_compat_cli() {
            let output = background_command(&compat)
                .arg("--json")
                .output()
                .map_err(|e| format!("failed to execute compatible quota CLI: {}", e))?;

            let stdout = String::from_utf8_lossy(&output.stdout);
            let metrics = parse_antigravity_compat_json(&stdout, now)?;
            return Ok(ProviderSnapshot {
                provider_id: self.id().to_string(),
                display_name: self.display_name().to_string(),
                ok: true,
                error: None,
                source_mode: "cli_compat".to_string(),
                updated_at: now.to_rfc3339(),
                metrics,
                extra_tokens: None,
                needs_user_sync: false,
                schema_version: 2,
            });
        }

        Err(
            "Antigravity CLI (agy) was not found. Use WebView Sync or configure a custom CLI path in Settings."
                .to_string(),
        )
    }

    fn parse_manual_text(&self, text: &str) -> Result<ProviderSnapshot, String> {
        let now = Utc::now();
        let trimmed = text.trim();
        let metrics = if trimmed.starts_with('{') {
            parse_antigravity_compat_json(trimmed, now)?
        } else {
            parse_antigravity_quota_text(trimmed, now)?
        };

        Ok(ProviderSnapshot {
            provider_id: self.id().to_string(),
            display_name: self.display_name().to_string(),
            ok: true,
            error: None,
            source_mode: "manual".to_string(),
            updated_at: now.to_rfc3339(),
            metrics,
            extra_tokens: None,
            needs_user_sync: false,
            schema_version: 2,
        })
    }

    fn parse_webview_text(&self, text: &str) -> Result<ProviderSnapshot, String> {
        let now = Utc::now();
        let metrics = parse_antigravity_webview_text(text, now)?;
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
            provider_id: "antigravity",
            display_name: "Antigravity",
            target_url: "https://antigravity.google.com/remote",
            background_url: "https://antigravity.google.com/remote",
        })
    }
}

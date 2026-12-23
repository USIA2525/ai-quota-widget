pub mod antigravity;
pub mod gemini;
pub mod muse;
pub mod parser;

use crate::config::ProviderSettings;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;
use sysinfo::System;
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaMetric {
    pub id: String,
    pub short_label: String,
    pub full_label: String,
    pub used_pct: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_at: Option<String>,
    pub reset_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSnapshot {
    pub provider_id: String,
    pub display_name: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub source_mode: String,
    pub updated_at: String,
    pub metrics: Vec<QuotaMetric>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_tokens: Option<String>,
    #[serde(default)]
    pub needs_user_sync: bool,
    /// Snapshot verification schema version (2 = passed strict quota validation).
    #[serde(default)]
    pub schema_version: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderDetection {
    pub provider_id: String,
    pub display_name: String,
    pub installed: bool,
    pub active_now: bool,
    pub detected_paths: Vec<String>,
    pub recommended_mode: String,
    pub supports_webview_sync: bool,
    pub supports_local_fetch: bool,
    pub summary: String,
}

#[derive(Debug, Clone, Default)]
pub struct ActivitySignal {
    pub process_running: bool,
    pub latest_mtime_unix: u64,
}

#[derive(Debug, Clone)]
pub struct WebViewSyncSpec {
    pub provider_id: &'static str,
    pub display_name: &'static str,
    pub target_url: &'static str,
    pub background_url: &'static str,
}

/// Extensible plugin trait for all local AI usage providers.
/// Adding a new AI tool only requires implementing this trait and registering it in `ProviderRegistry`.
pub trait UsageProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn detect(&self, settings: Option<&ProviderSettings>, sys: &System) -> ProviderDetection;
    fn activity_signal(&self, sys: &System) -> ActivitySignal;
    fn fetch_local(&self, settings: Option<&ProviderSettings>) -> Result<ProviderSnapshot, String>;
    fn parse_manual_text(&self, text: &str) -> Result<ProviderSnapshot, String>;
    fn parse_webview_text(&self, text: &str) -> Result<ProviderSnapshot, String> {
        self.parse_manual_text(text)
    }
    fn webview_sync_spec(&self) -> Option<WebViewSyncSpec> {
        None
    }
}

pub struct ProviderRegistry {
    providers: Vec<Box<dyn UsageProvider>>,
}

impl ProviderRegistry {
    pub fn with_builtin() -> Self {
        let mut reg = Self {
            providers: Vec::new(),
        };
        reg.register(Box::new(antigravity::AntigravityProvider));
        reg.register(Box::new(gemini::GeminiProvider));
        reg.register(Box::new(muse::MuseProvider));
        reg
    }

    pub fn register(&mut self, provider: Box<dyn UsageProvider>) {
        self.providers.push(provider);
    }

    pub fn all(&self) -> &[Box<dyn UsageProvider>] {
        &self.providers
    }

    pub fn get(&self, id: &str) -> Option<&dyn UsageProvider> {
        self.providers
            .iter()
            .find(|p| p.id() == id)
            .map(|p| p.as_ref())
    }
}

/// Constructs a `Command` configured to never flash a console window on Windows.
pub fn background_command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Searches `PATH` plus OS-standard candidate directories for an executable name.
pub fn find_executable(names: &[&str], extra_candidates: &[PathBuf]) -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    for candidate in extra_candidates {
        if candidate.is_file() {
            return Some(candidate.clone());
        }
    }

    None
}

/// Computes the newest file mtime (in UNIX seconds) across candidate local state directories.
pub fn latest_dir_mtime(dirs_to_scan: &[PathBuf], max_depth: usize) -> u64 {
    let mut max_ts = 0u64;
    for dir in dirs_to_scan {
        if !dir.is_dir() {
            continue;
        }
        for entry in WalkDir::new(dir).max_depth(max_depth).into_iter().flatten() {
            if !entry.file_type().is_file() {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                if let Ok(modified) = meta.modified() {
                    if let Ok(dur) = modified.duration_since(UNIX_EPOCH) {
                        max_ts = max_ts.max(dur.as_secs());
                    }
                }
            }
        }
    }
    max_ts
}

/// Checks if any running OS process matches one of the lowercase keywords.
pub fn any_process_matching(sys: &System, keywords: &[&str]) -> bool {
    sys.processes().values().any(|proc_info| {
        let name = proc_info.name().to_string_lossy().to_ascii_lowercase();
        keywords.iter().any(|kw| name == *kw || name.contains(kw))
    })
}

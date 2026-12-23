use crate::config::{
    config_file_path, load_window_state, save_window_state, WindowSettings,
};
use serde::Serialize;
use tauri::{LogicalSize, PhysicalPosition, PhysicalSize, Position, Size, WebviewWindow};

const COMPACT_DEFAULT_HEIGHT: f64 = 176.0;

pub fn target_width_for_scale(ui_scale: &str) -> (f64, f64) {
    match ui_scale {
        "compact" => (318.0, 310.0),
        "large" => (396.0, 384.0),
        _ => (348.0, 336.0),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformInfo {
    pub os: String,
    pub session_type: String,
    pub desktop_env: String,
    pub config_path: String,
    pub position_restore_supported: bool,
}

pub fn detect_platform() -> PlatformInfo {
    let os = std::env::consts::OS.to_string();
    let session_type = if cfg!(target_os = "linux") {
        std::env::var("XDG_SESSION_TYPE")
            .unwrap_or_else(|_| {
                if std::env::var("WAYLAND_DISPLAY").is_ok() {
                    "wayland".into()
                } else {
                    "x11".into()
                }
            })
            .to_lowercase()
    } else if cfg!(target_os = "windows") {
        "win32".into()
    } else if cfg!(target_os = "macos") {
        "quartz".into()
    } else {
        "native".into()
    };

    let desktop_env = if cfg!(target_os = "linux") {
        std::env::var("XDG_CURRENT_DESKTOP")
            .or_else(|_| std::env::var("DESKTOP_SESSION"))
            .unwrap_or_else(|_| "Linux Desktop".into())
    } else if cfg!(target_os = "windows") {
        "Windows Desktop".into()
    } else if cfg!(target_os = "macos") {
        "macOS Desktop".into()
    } else {
        "Desktop".into()
    };

    let position_restore_supported = !(cfg!(target_os = "linux") && session_type == "wayland");

    PlatformInfo {
        os,
        session_type,
        desktop_env,
        config_path: config_file_path().display().to_string(),
        position_restore_supported,
    }
}

pub fn restore_window_size(window: &WebviewWindow, view_mode: &str, ui_scale: &str) {
    let state = load_window_state();
    let scale = window.scale_factor().unwrap_or(1.0).max(0.5);
    let (target_w, min_w) = target_width_for_scale(ui_scale);
    if let (Some(w), Some(h)) = (state.width, state.height) {
        let mut logical_w = (w as f64) / scale;
        let logical_h = ((h as f64) / scale).max(76.0);
        if view_mode == "ultra" {
            logical_w = target_w;
        } else {
            logical_w = logical_w.max(min_w);
        }
        let _ = window.set_size(Size::Logical(LogicalSize::new(logical_w, logical_h)));
    } else if view_mode == "ultra" {
        let _ = window.set_size(Size::Logical(LogicalSize::new(
            target_w,
            COMPACT_DEFAULT_HEIGHT,
        )));
    }
}

pub fn apply_view_mode_width(window: &WebviewWindow, view_mode: &str, ui_scale: &str) {
    let (target_w, min_w) = target_width_for_scale(ui_scale);
    let scale = window.scale_factor().unwrap_or(1.0).max(0.5);
    if let Ok(size) = window.inner_size() {
        let logical_w = (size.width as f64) / scale;
        let logical_h = ((size.height as f64) / scale).max(76.0);
        if view_mode == "ultra" {
            if (logical_w - target_w).abs() > 2.0 {
                let _ = window.set_size(Size::Logical(LogicalSize::new(target_w, logical_h)));
            }
        } else if logical_w < min_w {
            let _ = window.set_size(Size::Logical(LogicalSize::new(target_w, logical_h)));
        }
    }
}

fn clamp_to_available_monitors(
    window: &WebviewWindow,
    pos: PhysicalPosition<i32>,
) -> PhysicalPosition<i32> {
    let monitors = window.available_monitors().unwrap_or_default();
    if monitors.is_empty() {
        return pos;
    }

    let win_size = window
        .outer_size()
        .unwrap_or(PhysicalSize::new(328, 176));
    let ww = win_size.width as i32;
    let wh = win_size.height as i32;

    let cx = pos.x + ww / 2;
    let cy = pos.y + wh / 2;
    for mon in &monitors {
        let mp = mon.position();
        let ms = mon.size();
        let min_x = mp.x;
        let min_y = mp.y;
        let max_x = mp.x + ms.width as i32;
        let max_y = mp.y + ms.height as i32;
        if cx >= min_x && cx <= max_x && cy >= min_y && cy <= max_y {
            let clamped_x = pos.x.clamp(min_x, (max_x - ww).max(min_x));
            let clamped_y = pos.y.clamp(min_y, (max_y - wh).max(min_y));
            return PhysicalPosition::new(clamped_x, clamped_y);
        }
    }

    if let Some(mon) = window
        .primary_monitor()
        .ok()
        .flatten()
        .or_else(|| monitors.into_iter().next())
    {
        let mp = mon.position();
        let ms = mon.size();
        let x = mp.x + ms.width as i32 - ww - 16;
        let y = mp.y + 16;
        return PhysicalPosition::new(x.max(mp.x), y.max(mp.y));
    }

    pos
}

pub fn apply_window_anchor(window: &WebviewWindow, settings: &WindowSettings) {
    let info = detect_platform();
    if !info.position_restore_supported {
        return;
    }

    let margin = settings.margin_px.max(0);
    let target = match settings.anchor.as_str() {
        "custom" => Some(PhysicalPosition::new(settings.custom_x, settings.custom_y)),
        "free" => {
            let state = load_window_state();
            match (state.x, state.y) {
                (Some(x), Some(y)) => Some(PhysicalPosition::new(x, y)),
                _ => None,
            }
        }
        anchor @ ("top-left" | "top-right" | "bottom-left" | "bottom-right") => {
            let monitor = window
                .current_monitor()
                .ok()
                .flatten()
                .or_else(|| window.primary_monitor().ok().flatten());
            let win_size = window.outer_size().ok();
            if let (Some(mon), Some(wsize)) = (monitor, win_size) {
                let mpos = mon.position();
                let msize = mon.size();
                let mw = msize.width as i32;
                let mh = msize.height as i32;
                let ww = wsize.width as i32;
                let wh = wsize.height as i32;

                let (x, y) = match anchor {
                    "top-left" => (mpos.x + margin, mpos.y + margin),
                    "top-right" => (mpos.x + mw - ww - margin, mpos.y + margin),
                    "bottom-left" => (mpos.x + margin, mpos.y + mh - wh - margin),
                    _ => (mpos.x + mw - ww - margin, mpos.y + mh - wh - margin),
                };
                Some(PhysicalPosition::new(x, y))
            } else {
                None
            }
        }
        _ => None,
    };

    if let Some(pos) = target {
        let safe_pos = clamp_to_available_monitors(window, pos);
        let _ = window.set_position(Position::Physical(safe_pos));
    }
}

pub fn persist_window_position(x: i32, y: i32) {
    let info = detect_platform();
    if !info.position_restore_supported {
        return;
    }
    let mut state = load_window_state();
    state.x = Some(x);
    state.y = Some(y);
    save_window_state(&state);
}

pub fn persist_window_size(width: u32, height: u32) {
    if width < 260 || height < 68 {
        return;
    }
    let mut state = load_window_state();
    state.width = Some(width);
    state.height = Some(height);
    save_window_state(&state);
}

#[cfg(target_os = "windows")]
pub fn sync_autostart(enabled: bool) -> Result<(), String> {
    use winreg::enums::*;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (run_key, _) = hkcu
        .create_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Run")
        .map_err(|e| e.to_string())?;

    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let val = format!("\"{}\"", exe.display());
        run_key
            .set_value("AIQuotaWidget", &val)
            .map_err(|e| e.to_string())?;
    } else {
        let _ = run_key.delete_value("AIQuotaWidget");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn sync_autostart(enabled: bool) -> Result<(), String> {
    let base = dirs::config_dir().ok_or_else(|| "config_dir unavailable".to_string())?;
    let autostart_dir = base.join("autostart");
    let desktop_file = autostart_dir.join("ai-quota-widget.desktop");

    if enabled {
        std::fs::create_dir_all(&autostart_dir).map_err(|e| e.to_string())?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=AI Quota Widget\nExec=\"{}\"\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
            exe.display()
        );
        std::fs::write(&desktop_file, content).map_err(|e| e.to_string())?;
    } else if desktop_file.exists() {
        let _ = std::fs::remove_file(&desktop_file);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn sync_autostart(enabled: bool) -> Result<(), String> {
    let home = dirs::home_dir().ok_or_else(|| "home_dir unavailable".to_string())?;
    let agents_dir = home.join("Library").join("LaunchAgents");
    let plist_file = agents_dir.join("io.github.ai-quota-widget.plist");

    if enabled {
        std::fs::create_dir_all(&agents_dir).map_err(|e| e.to_string())?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let content = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>io.github.ai-quota-widget</string>
  <key>ProgramArguments</key>
  <array>
    <string>{}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
</dict>
</plist>
"#,
            exe.display()
        );
        std::fs::write(&plist_file, content).map_err(|e| e.to_string())?;
    } else if plist_file.exists() {
        let _ = std::fs::remove_file(&plist_file);
    }
    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
pub fn sync_autostart(_enabled: bool) -> Result<(), String> {
    Ok(())
}

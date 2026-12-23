fn main() {
    let app_manifest = tauri_build::AppManifest::new().commands(&[
        "get_config",
        "save_config",
        "get_platform_info",
        "open_settings_window",
        "toggle_position_lock",
        "discover_providers",
        "get_cached_snapshots",
        "refresh_all_providers",
        "refresh_provider",
        "import_provider_text",
        "open_sync_webview",
        "close_sync_webview",
        "submit_webview_snapshot",
        "get_watcher_diagnostics",
        "trigger_background_sync_now",
        "set_provider_secret",
        "has_provider_secret",
        "delete_provider_secret",
    ]);

    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(app_manifest))
        .expect("failed to build tauri application");
}

//! OpenPrompt (aipub-agent): capture IDE prompts into per-project collections.
//!
//! Modules:
//! - [`capture`] — primary engine: watch Cursor/Claude/Antigravity transcripts (all OSes)
//! - [`mcp`] — optional MCP server (`--mcp`)
//! - [`enhance`] / [`platform`] — tray Enhance (AX / UI Automation / AT-SPI)
//! - [`store`] / [`tray`] / [`commands`] — app data + UI bridge

mod capture;
mod commands;
mod context;
mod db;
mod enhance;
mod mcp;
mod paths;
mod platform;
mod store;
mod track;
mod tray;

use serde_json::json;
use tauri::Manager;

use store::{read_store, write_store};

pub(crate) fn show_main_window(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // IDE-spawned MCP mode: talk JSON-RPC on stdio, never start the GUI.
    if std::env::args().any(|a| a == "--mcp") {
        mcp::serve_stdio();
        return;
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_google_auth::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .invoke_handler(tauri::generate_handler![
            commands::get_store,
            commands::get_prompts,
            commands::create_project,
            commands::rename_project,
            commands::set_favorite,
            commands::delete_project,
            commands::set_active_project,
            commands::set_project_folders,
            commands::scan_project,
            commands::get_changes,
            commands::revert_prompt,
            commands::set_project_context,
            commands::get_context,
            commands::add_context_files,
            commands::remove_context_files,
            commands::sync_context,
            commands::context_bundle,
            commands::sync_ide_context,
            commands::set_settings,
            commands::mcp_command,
            commands::platform,
            commands::ax_trusted,
            commands::open_accessibility_settings,
            commands::restart_app
        ])
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    let background = read_store()["settings"]["background"]
                        .as_bool()
                        .unwrap_or(true);
                    if background {
                        api.prevent_close();
                        let _ = window.hide();
                    } else {
                        window.app_handle().exit(0);
                    }
                }
            }
        })
        .setup(|app| {
            let menu = tray::build_menu(app.handle())?;
            // monochrome mark; template = macOS tints it for light/dark menu bars
            let tray_icon =
                tauri::image::Image::from_bytes(include_bytes!("../../public/menu-bar.png"))
                    .expect("tray icon");
            let tray_b = tauri::tray::TrayIconBuilder::with_id("tray")
                .menu(&menu)
                .icon(tray_icon)
                .icon_as_template(true)
                .show_menu_on_left_click(true)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => show_main_window(app),
                    "quit" => app.exit(0),
                    "noproj" => {}
                    "enhance" => enhance::run(app.clone()),
                    id => {
                        let mut store = read_store();
                        store["activeProjectId"] = json!(id);
                        let _ = write_store(&store);
                        tray::refresh(app);
                    }
                });
            tray_b.build(app)?;
            tray::refresh(app.handle());
            tray::spawn_store_watcher(app.handle().clone());

            // primary capture: IDE transcript files (macOS / Windows / Linux)
            capture::seed_offsets_to_eof();
            capture::spawn();

            // file-change scanning: its own thread, never the main one
            commands::spawn_scan_loop();

            // macOS Enhance helper (no-op on Windows/Linux)
            platform::spawn_helpers(app.handle().clone());

            {
                use tauri_plugin_autostart::ManagerExt;
                let launcher = app.autolaunch();
                if read_store()["settings"]["autostart"]
                    .as_bool()
                    .unwrap_or(false)
                {
                    let _ = launcher.enable();
                } else {
                    let _ = launcher.disable();
                }
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen {
                has_visible_windows: false,
                ..
            } = event
            {
                show_main_window(app);
            }
        });
}

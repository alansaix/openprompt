//! AIPUB Agent: captures IDE prompts into per-project collections.
//! Two capture engines, both toggleable in Settings:
//!   - mac.rs — macOS accessibility (zero per-IDE setup, this Mac only)
//!   - mcp.rs — MCP server any IDE spawns via `aipub-agent --mcp` (all OSes)
//! store.rs owns the shared JSON store, tray.rs the menu-bar project picker,
//! commands.rs the dashboard's tauri commands.

mod commands;
#[cfg(target_os = "macos")]
mod mac;
mod mcp;
mod store;
mod tray;

use serde_json::json;
use tauri::Manager;

use store::{read_store, write_store};

fn show_main_window(app: &tauri::AppHandle) {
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
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .invoke_handler(tauri::generate_handler![
            commands::get_store,
            commands::create_project,
            commands::delete_project,
            commands::set_active_project,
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
                        // keep capturing; the app lives in the menu bar (quit there)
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
            let mut tray_b = tauri::tray::TrayIconBuilder::with_id("tray")
                .menu(&menu)
                .show_menu_on_left_click(true)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => show_main_window(app),
                    "quit" => app.exit(0),
                    "noproj" => {}
                    id => {
                        let mut store = read_store();
                        store["activeProjectId"] = json!(id);
                        let _ = write_store(&store);
                        tray::refresh(app);
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray_b = tray_b.icon(icon.clone());
            }
            tray_b.build(app)?;
            tray::refresh(app.handle());
            tray::spawn_store_watcher(app.handle().clone());

            // the AX capture engine (its own thread; checks the Settings
            // toggle at capture time, so no restart needed to flip it)
            #[cfg(target_os = "macos")]
            mac::spawn_watcher(app.handle().clone());

            // honor the saved run-on-boot setting
            {
                use tauri_plugin_autostart::ManagerExt;
                let launcher = app.autolaunch();
                if read_store()["settings"]["autostart"].as_bool().unwrap_or(false) {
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
            // dock icon click while the window is hidden (background mode)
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

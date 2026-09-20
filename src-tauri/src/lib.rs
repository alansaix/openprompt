//! OpenPrompt: capture IDE prompts into per-project collections.

mod a2a;
mod account;
mod acp;
mod agents;
mod auth;
mod capture;
mod commands;
mod context;
mod db;
mod enhance;
mod gateway;
mod git;
mod github;
mod gitignore;
mod hosted;
mod licenses;
mod live;
mod notch;
mod openprompt_agent;
mod paths;
mod permissions;
mod platform;
mod proc;
mod router;
mod rtk;
mod secrets;
mod session;
mod store;
mod track;
mod tray;

use tauri::Manager;

use store::read_store;

/// `<exe> --openprompt-claude-hook <state>` is a Claude Code hook, not the app.
pub use notch::hooks::{run_hook as run_claude_hook, FLAG as CLAUDE_HOOK_FLAG};

pub(crate) fn show_main_window(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Pull OPENPROMPT_API_BASE (etc.) from the project `.env` - Vite won't.
    paths::load_dotenv();

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ));
    // registers the panel store to_panel() writes into (see setup below)
    #[cfg(target_os = "macos")]
    let builder = builder.plugin(tauri_nspanel::init());
    builder
        .invoke_handler(tauri::generate_handler![
            commands::auth_status,
            commands::auth_sign_in,
            commands::auth_cancel_sign_in,
            commands::auth_sign_out,
            commands::account_state,
            commands::account_sync,
            commands::auth_cancelled_message,
            commands::get_store,
            commands::permission_status,
            commands::permission_grant,
            commands::permission_revoke,
            commands::get_prompts,
            commands::list_notes,
            commands::get_note,
            commands::create_note,
            commands::save_note,
            commands::rename_note,
            commands::delete_note,
            commands::create_project,
            commands::rename_project,
            commands::set_favorite,
            commands::delete_prompts,
            commands::delete_project,
            commands::set_project_active,
            commands::set_project_folders,
            commands::scan_project,
            commands::get_changes,
            commands::revert_prompt,
            commands::revert_change,
            commands::git_project,
            commands::git_info,
            commands::git_log,
            commands::git_branches,
            commands::git_file_diff,
            commands::git_commit_file_diff,
            commands::git_action,
            commands::git_compare,
            commands::reveal_path,
            commands::open_path,
            commands::editors,
            commands::github_status,
            commands::github_connect,
            commands::github_disconnect,
            commands::github_device_authorize,
            commands::github_device_poll,
            commands::github_clone,
            commands::git_init_repository,
            commands::git_init_existing,
            commands::git_repository_options,
            commands::open_url,
            commands::acp_status,
            commands::acp_bind,
            commands::acp_unbind,
            commands::acp_set_model,
            commands::agent_mode_status,
            commands::agent_run_task,
            commands::agent_session_prompt,
            commands::agent_session_list,
            commands::agent_session_get,
            commands::agent_session_set_mode,
            commands::agent_session_set_cli,
            commands::agent_classify_goal,
            commands::agent_cancel_task,
            commands::agent_cancel_enhance,
            commands::agent_clear_context,
            commands::agent_delete_context_task,
            commands::agent_rename_context_task,
            commands::agent_get_context_task,
            commands::agent_new_chat,
            commands::agent_resume_chat,
            commands::agent_enhance_draft,
            commands::list_team_agents,
            commands::save_team_agent,
            commands::enhance_team_agent,
            commands::a2a_endpoints,
            commands::delete_team_agent,
            commands::openprompt_agent_config,
            commands::openprompt_agent_set_model,
            commands::rtk_status,
            commands::rtk_enable,
            commands::rtk_disable,
            commands::suggest_commit,
            commands::set_project_context,
            commands::get_context,
            commands::add_context_files,
            commands::remove_context_files,
            commands::sync_context,
            commands::context_bundle,
            commands::sync_ide_context,
            commands::set_settings,
            commands::platform,
            commands::detect_ides,
            commands::complete_onboarding,
            commands::legal_accepted,
            commands::ax_trusted,
            commands::open_accessibility_settings,
            commands::vscode_a11y_status,
            commands::vscode_set_a11y,
            commands::restart_app,
            commands::enhance_status,
            commands::enhance_trigger,
            commands::enhance_cancel,
            commands::enhance_popup_hide,
            notch::notch_state,
            notch::notch_get_config,
            notch::notch_set_config,
            notch::notch_set_hot,
            notch::notch_refresh,
            notch::notch_dismiss,
            notch::notch_hooks_installed,
            notch::notch_set_hooks,
            notch::notch_open,
            notch::notch_menu,
            notch::notch_drag_begin,
            notch::notch_drag_end,
        ])
        .on_window_event(|window, event| {
            if window.label() == "enhance-popup" {
                if let tauri::WindowEvent::Focused(false) = event {
                    let _ = window.hide();
                }
                return;
            }
            if window.label() == "main" {
                // Theme picks the mark's colour, display scale its size.
                if matches!(
                    event,
                    tauri::WindowEvent::ThemeChanged(_)
                        | tauri::WindowEvent::ScaleFactorChanged { .. }
                ) {
                    tray::apply_icon(window.app_handle());
                }
                if let tauri::WindowEvent::Focused(true) = event {
                    // Coming back: mint now so a dashboard downgrade is visible.
                    std::thread::spawn(|| {
                        if crate::auth::id_token().is_some() {
                            let _ = crate::account::snapshot(true);
                        }
                    });
                }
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
            permissions::backfill_cli_grants();
            let menu = tray::build_menu(app.handle())?;
            // macOS: black template (system tints it). Windows/Linux: a white
            // mark on a dark bar, a black mark on a light one — template is
            // ignored there, so a black PNG stays black.
            let tray_b = tauri::tray::TrayIconBuilder::with_id("tray")
                .menu(&menu)
                .icon(tray::icon_for(app.handle()))
                .icon_as_template(tray::icon_as_template())
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => show_main_window(app),
                    "settings" => notch::notch_open(app.clone(), None, Some("plan".into())),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        rect,
                        ..
                    } = event
                    {
                        tray::on_left_click(tray.app_handle(), &rect);
                    }
                });
            tray_b.build(app)?;
            tray::refresh(app.handle());

            // The title bar already names the app, and the 16px logo beside it
            // was too small to read. The taskbar keeps the icon.
            #[cfg(windows)]
            if let Some(main) = app.get_webview_window("main") {
                platform::windows::hide_title_bar_icon(&main);
            }

            // Plan/quota: mint on a timer so a downgrade is visible without Settings.
            account::spawn_sync_loop(app.handle().clone());

            // Ranking is BM25 + recency; reclaim the old embedding-model download.
            let _ = std::fs::remove_dir_all(paths::app_data_dir().join("models"));

            // Enhance popup must appear over fullscreen apps.
            #[cfg(target_os = "macos")]
            #[allow(deprecated)] // the plugin re-exports the old cocoa crate
            if let Some(popup) = app.get_webview_window("enhance-popup") {
                use tauri_nspanel::cocoa::appkit::NSWindowCollectionBehavior;
                use tauri_nspanel::WebviewWindowExt;
                let panel = popup.to_panel()?;
                #[allow(non_upper_case_globals)]
                const NSWindowStyleMaskNonactivatingPanel: i32 = 1 << 7;
                panel.set_style_mask(NSWindowStyleMaskNonactivatingPanel);
                panel.set_level(25); // NSStatusWindowLevel - above fullscreen apps
                panel.set_collection_behaviour(
                    NSWindowCollectionBehavior::NSWindowCollectionBehaviorCanJoinAllSpaces
                        | NSWindowCollectionBehavior::NSWindowCollectionBehaviorFullScreenAuxiliary,
                );
            }

            // Usage notch: rings and session states pinned to the screen edge.
            notch::setup(app.handle());

            // primary capture: IDE transcript files (macOS / Windows / Linux)
            capture::seed_offsets_to_eof();
            capture::spawn();

            // file-change scanning: its own thread, never the main one
            commands::spawn_scan_loop();

            // A token revoked while closed should read as disconnected.
            std::thread::spawn(github::revalidate);

            // Report project count if already signed in.
            std::thread::spawn(|| {
                let n = read_store()["projects"]
                    .as_array()
                    .map(|p| p.len())
                    .unwrap_or(0);
                account::report_projects(n);
            });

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
        .run(|_app, _event| {
            if let tauri::RunEvent::Exit = _event {
                notch::hooks::stop();
            }
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen {
                has_visible_windows: false,
                ..
            } = _event
            {
                show_main_window(_app);
            }
        });
}

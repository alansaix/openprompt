//! OpenPrompt: capture IDE prompts into per-project collections.

mod a2a;
mod account;
mod acp;
mod agents;
mod auth;
mod capture;
mod claude_desktop;
mod commands;
mod context;
mod db;
mod enhance;
mod gateway;
mod git;
mod github;
mod gitignore;
mod hosted;
mod identity;
mod licenses;
mod live;
mod mcp;
mod notch;
mod paths;
mod permissions;
mod platform;
mod policy;
mod proc;
mod prompt_git;
mod pty;
mod rtk;
mod secrets;
mod session;
mod store;
mod track;
mod tray;
mod usage;
mod usage_sync;

use tauri::Manager;

use store::read_store;

/// `<exe> --openprompt-claude-hook <state>` is a Claude Code hook, not the app.
pub use notch::hooks::{run_hook as run_claude_hook, FLAG as CLAUDE_HOOK_FLAG};

/// `<exe> --openprompt-mcp` is the project-index MCP server an agent started, not the app.
pub use mcp::{run as run_mcp_server, FLAG as MCP_FLAG};

pub(crate) fn show_main_window(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        // Showing the window is when the frame paints its caption icon again.
        #[cfg(windows)]
        platform::windows::hide_title_bar_icon(&w);
    }
}

/// True while the main window is up: not hidden to the tray, not minimized.
/// Checks that start other programs only to refresh what a view shows wait for
/// this, so an app sitting in the tray starts nothing on a timer.
pub(crate) fn main_window_on_screen() -> bool {
    let Some(w) = notch::app().and_then(|a| a.get_webview_window("main")) else {
        return false;
    };
    w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Before any CLI spawn. Connect and the later health checks start agy
    // and git, and those start more programs. Each of those opened a Terminal
    // window. Children are started on a pseudoconsole, which has none.
    proc::prepare_hidden_console();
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
            commands::team_rules,
            commands::team_check_folders,
            commands::get_store,
            commands::store_revision,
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
            commands::project_identity,
            commands::project_matches,
            commands::link_project,
            commands::unlink_project,
            commands::scan_project,
            commands::rescan_captures,
            commands::get_changes,
            commands::sync_changes,
            commands::revert_prompt,
            commands::revert_change,
            commands::get_usage,
            commands::usage_sync_status,
            commands::usage_sync_set,
            commands::usage_sync_now,
            commands::usage_reset,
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
            commands::terminal_open,
            commands::terminal_write,
            commands::terminal_resize,
            commands::terminal_close,
            commands::ide_index_status,
            commands::ide_index_set,
            commands::acp_bind,
            commands::acp_install,
            commands::acp_uninstall,
            commands::acp_unbind,
            commands::acp_set_model,
            commands::agent_mode_status,
            commands::agent_session_prompt,
            commands::agent_session_get,
            commands::agent_session_set_mode,
            commands::agent_session_set_cli,
            commands::agent_cancel_task,
            commands::agent_cancel_enhance,
            commands::agent_clear_context,
            commands::agent_delete_context_task,
            commands::agent_rename_context_task,
            commands::agent_new_chat,
            commands::agent_enhance_draft,
            commands::list_team_agents,
            commands::save_team_agent,
            commands::enhance_team_agent,
            commands::a2a_endpoints,
            commands::delete_team_agent,
            commands::rtk_status,
            commands::rtk_enable,
            commands::rtk_disable,
            commands::suggest_commit,
            commands::set_project_context,
            commands::get_context,
            commands::index_details,
            commands::add_context_files,
            commands::remove_context_files,
            commands::sync_context,
            commands::set_settings,
            commands::platform,
            commands::detect_ides,
            commands::complete_onboarding,
            commands::legal_accepted,
            commands::ax_trusted,
            commands::open_accessibility_settings,
            commands::restart_app,
            commands::enhance_status,
            commands::enhance_trigger,
            commands::enhance_cancel,
            notch::notch_state,
            notch::notch_ready,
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
        .on_page_load(|webview, payload| {
            // A reload drops every terminal tab; the programs behind them go too.
            if webview.label() == "main"
                && payload.event() == tauri::webview::PageLoadEvent::Started
            {
                pty::close_all();
            }
        })
        .on_window_event(|window, event| {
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
                    #[cfg(windows)]
                    if let Some(main) = window.app_handle().get_webview_window("main") {
                        platform::windows::hide_title_bar_icon(&main);
                    }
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
            // macOS: black template (system tints it). Windows: the app icon.
            // Linux: a white mark on a dark bar, a black mark on a light one.
            let tray_b = tauri::tray::TrayIconBuilder::with_id("tray")
                .menu(&menu)
                .icon(tray::icon_for(app.handle()))
                .icon_as_template(tray::icon_as_template())
                .show_menu_on_left_click(true)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => show_main_window(app),
                    "settings" => notch::notch_open(app.clone(), None, Some("plan".into())),
                    "quit" => app.exit(0),
                    _ => {}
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

            // Usage notch: rings and session states pinned to the screen edge.
            notch::setup(app.handle());

            // primary capture: IDE transcript files (macOS / Windows / Linux)
            capture::seed_offsets_to_eof();
            capture::spawn();

            // The project index as an MCP server in every installed IDE (Settings switch).
            std::thread::spawn(mcp::install::ensure);

            // file-change scanning: its own thread, never the main one
            commands::spawn_scan_loop();

            // Every project's account-wide id, and its folders' repository ids,
            // before anything syncs them (`identity.rs`).
            std::thread::spawn(|| {
                identity::ensure_all();
                // Usage-tab numbers to openprompt.tech (Settings → App), counts only.
                usage_sync::spawn();
            });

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
                pty::close_all();
                // Undo the busy-cursor swap if a spawn burst was still in flight.
                proc::restore_appstarting_cursor();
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

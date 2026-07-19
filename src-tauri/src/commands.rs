//! Tauri commands invoked from the dashboard webview.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::store::{now_ms, read_store, write_store};

#[tauri::command]
pub fn get_store() -> Value {
    read_store()
}

/// Keep in sync with MAX_PROJECT_NAME_LEN in the dashboard (nav-main.tsx).
const MAX_PROJECT_NAME_LEN: usize = 40;

#[tauri::command]
pub fn create_project(name: String) -> Result<Value, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("Project name is empty".into());
    }
    if name.chars().count() > MAX_PROJECT_NAME_LEN {
        return Err(format!(
            "Project name must be {MAX_PROJECT_NAME_LEN} characters or fewer"
        ));
    }
    let mut store = read_store();
    let projects = store["projects"].as_array_mut().ok_or("corrupt store")?;
    if projects
        .iter()
        .any(|p| p["name"].as_str() == Some(name.as_str()))
    {
        return Err(format!("Project \"{name}\" already exists"));
    }
    let id = now_ms().to_string();
    projects.push(json!({
        "id": id,
        "name": name,
        "createdAt": now_ms(),
        "prompts": []
    }));
    // freshly created projects become active immediately so the first prompt
    // isn't dropped with "No active project"
    store["activeProjectId"] = json!(id);
    write_store(&store)?;
    Ok(store)
}

#[tauri::command]
pub fn delete_project(id: String) -> Result<Value, String> {
    let mut store = read_store();
    store["projects"]
        .as_array_mut()
        .ok_or("corrupt store")?
        .retain(|p| p["id"].as_str() != Some(id.as_str()));
    if store["activeProjectId"].as_str() == Some(id.as_str()) {
        store["activeProjectId"] = Value::Null;
    }
    write_store(&store)?;
    Ok(store)
}

#[tauri::command]
pub fn set_active_project(id: String) -> Result<Value, String> {
    let mut store = read_store();
    store["activeProjectId"] = json!(id);
    write_store(&store)?;
    Ok(store)
}

#[tauri::command]
pub fn set_settings(
    app: tauri::AppHandle,
    autostart: bool,
    background: bool,
    sources: Option<HashMap<String, bool>>,
    engines: Option<HashMap<String, bool>>,
) -> Result<Value, String> {
    let mut store = read_store();
    store["settings"] = json!({
        "autostart": autostart,
        "background": background,
        // per-IDE capture toggles; a missing key means "on"
        "sources": sources.unwrap_or_default(),
        // capture-engine toggles (ax = macOS accessibility, mcp = MCP server);
        // a missing key means "on"
        "engines": engines.unwrap_or_default()
    });
    write_store(&store)?;
    use tauri_plugin_autostart::ManagerExt;
    let launcher = app.autolaunch();
    if autostart {
        launcher.enable().map_err(|e| e.to_string())?;
    } else {
        let _ = launcher.disable(); // fine if it was never registered
    }
    Ok(store)
}

/// Absolute path to invoke this binary as an MCP server - shown in Settings so
/// users can paste it into each IDE's MCP config.
#[tauri::command]
pub fn mcp_command() -> String {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "aipub-agent".into())
}

/// "macos" / "windows" / "linux" - the frontend hides macOS-only UI elsewhere.
#[tauri::command]
pub fn platform() -> String {
    std::env::consts::OS.into()
}

/// Whether the app has the macOS Accessibility permission the AX engine needs.
#[tauri::command]
pub fn ax_trusted() -> bool {
    #[cfg(target_os = "macos")]
    {
        crate::mac::ax::is_trusted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Opens Privacy & Security → Accessibility (the app-toggle list), and prompts
/// macOS so this process can appear in that list.
#[tauri::command]
pub fn open_accessibility_settings(app: tauri::AppHandle) {
    crate::show_main_window(&app);
    #[cfg(target_os = "macos")]
    {
        // Shows the system sheet ("Open System Settings") and registers us with TCC.
        crate::mac::ax::prompt_for_trust();
        // macOS 13+ / Tahoe: must use PrivacySecurity.extension - the old
        // preference.security URL can land on the wrong page with no app list.
        // Opening twice is a known workaround when the first navigation sticks
        // on the Privacy & Security root.
        std::thread::spawn(|| {
            const URL: &str =
                "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Accessibility";
            let open = || {
                let _ = std::process::Command::new("open").arg(URL).status();
            };
            open();
            std::thread::sleep(std::time::Duration::from_millis(900));
            open();
        });
    }
}

/// Fallback for when the silent auto-restart didn't kick in (e.g. dev builds).
#[tauri::command]
pub fn restart_app(app: tauri::AppHandle) {
    app.restart();
}

//! Tauri commands invoked from the dashboard webview.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::store::{now_ms, project_path, read_store, write_store};

#[tauri::command]
pub fn get_store() -> Value {
    let mut store = read_store();
    // auto-scan the recently used workspace folders (throttled — the UI polls
    // get_store every 2s) so file changes show up without a manual refresh
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static LAST_SCAN: AtomicU64 = AtomicU64::new(0);
    let now = now_ms();
    if now.saturating_sub(LAST_SCAN.load(Relaxed)) > 15_000 {
        LAST_SCAN.store(now, Relaxed);
        if let Ok(conn) = crate::db::open() {
            for f in recent_folders(&conn, &store) {
                let _ = crate::track::scan(&conn, &f);
            }
        }
    }
    // attach each project's prompts from SQLite; the UI (and export) sees the
    // newest 1000 per project — raise the cap or paginate if that ever hurts
    if let Ok(conn) = crate::db::open() {
        for p in store["projects"].as_array_mut().into_iter().flatten() {
            if let Some(id) = p["id"].as_str().map(str::to_string) {
                p["prompts"] = json!(crate::db::recent_prompts(&conn, &id, 1000));
            }
        }
    }
    store
}

/// The folders worth auto-scanning: the ones the last few prompts came from
/// (auto-detected from IDE transcripts) plus the active project's manual path.
fn recent_folders(conn: &rusqlite::Connection, store: &Value) -> Vec<String> {
    let mut folders: Vec<String> = conn
        .prepare(
            "SELECT folder FROM prompts WHERE folder IS NOT NULL
             GROUP BY folder ORDER BY MAX(at) DESC LIMIT 3",
        )
        .and_then(|mut st| {
            let rows = st.query_map([], |r| r.get(0))?;
            rows.collect()
        })
        .unwrap_or_default();
    if let Some(active) = store["activeProjectId"].as_str() {
        if let Some(p) = project_path(store, active) {
            if !folders.contains(&p) {
                folders.push(p);
            }
        }
    }
    folders
}

/// "Load older" pagination: one keyset page of prompts older than the cursor.
/// `project_id` None = all projects. Page size fixed at 200.
#[tauri::command]
pub fn get_prompts(project_id: Option<String>, before_at: i64, before_id: i64) -> Vec<Value> {
    crate::db::open()
        .map(|c| crate::db::prompts_page(&c, project_id.as_deref(), before_at, before_id, 200))
        .unwrap_or_default()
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
    Ok(get_store())
}

#[tauri::command]
pub fn rename_project(id: String, name: String) -> Result<Value, String> {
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
        .any(|p| p["name"].as_str() == Some(name.as_str()) && p["id"].as_str() != Some(id.as_str()))
    {
        return Err(format!("Project \"{name}\" already exists"));
    }
    let proj = projects
        .iter_mut()
        .find(|p| p["id"].as_str() == Some(id.as_str()))
        .ok_or("Project not found")?;
    proj["name"] = json!(name);
    write_store(&store)?; // tray picks the new name up via the mtime watcher
    Ok(get_store())
}

#[tauri::command]
pub fn set_favorite(id: String, favorite: bool) -> Result<Value, String> {
    let prompt_id: i64 = id.parse().map_err(|_| "Bad prompt id".to_string())?;
    let conn = crate::db::open()?;
    crate::db::set_favorite(&conn, prompt_id, favorite)?;
    Ok(get_store())
}

#[tauri::command]
pub fn delete_project(id: String) -> Result<Value, String> {
    let mut store = read_store();
    store["projects"]
        .as_array_mut()
        .ok_or("corrupt store")?
        .retain(|p| p["id"].as_str() != Some(id.as_str()));
    if let Ok(conn) = crate::db::open() {
        crate::db::delete_project_prompts(&conn, &id);
    }
    if store["activeProjectId"].as_str() == Some(id.as_str()) {
        store["activeProjectId"] = Value::Null;
    }
    write_store(&store)?;
    Ok(get_store())
}

#[tauri::command]
pub fn set_active_project(id: String) -> Result<Value, String> {
    let mut store = read_store();
    store["activeProjectId"] = json!(id);
    write_store(&store)?;
    Ok(get_store())
}

/// Link (or clear, with an empty path) the folder whose file changes get
/// tracked per prompt. Linking seeds the baseline snapshot immediately.
#[tauri::command]
pub fn set_project_path(id: String, path: String) -> Result<Value, String> {
    let path = path.trim().to_string();
    if !path.is_empty() && !std::path::Path::new(&path).is_dir() {
        return Err(format!("Folder not found: {path}"));
    }
    let mut store = read_store();
    let proj = store["projects"]
        .as_array_mut()
        .ok_or("corrupt store")?
        .iter_mut()
        .find(|p| p["id"].as_str() == Some(id.as_str()))
        .ok_or("Project not found")?;
    proj["path"] = json!(path);
    write_store(&store)?;
    if !path.is_empty() {
        let conn = crate::db::open()?;
        crate::track::scan(&conn, &path)?;
    }
    Ok(get_store())
}

/// Manual "check for file changes now" (the capture path and get_store also
/// scan on their own). Scans every recently used workspace folder.
#[tauri::command]
pub fn scan_project(id: String) -> Result<Value, String> {
    let _ = id; // folders are global now — auto-detected per prompt
    let store = read_store();
    let conn = crate::db::open()?;
    let folders = recent_folders(&conn, &store);
    if folders.is_empty() {
        return Err(
            "No folder known yet — send a prompt from your IDE (Cursor/Claude), or set one via the project's Track folder… menu".into(),
        );
    }
    for f in folders {
        let _ = crate::track::scan(&conn, &f);
    }
    Ok(get_store())
}

/// File changes attributed to one prompt, for the diff view.
#[tauri::command]
pub fn get_changes(prompt_id: String) -> Result<Vec<Value>, String> {
    let id: i64 = prompt_id.parse().map_err(|_| "Bad prompt id".to_string())?;
    Ok(crate::track::changes_for_prompt(&crate::db::open()?, id))
}

/// Revert one prompt's file changes; returns {reverted: [...], skipped: [...]}
/// where skipped files were modified again since (left untouched).
#[tauri::command]
pub fn revert_prompt(id: String) -> Result<Value, String> {
    let prompt_id: i64 = id.parse().map_err(|_| "Bad prompt id".to_string())?;
    let conn = crate::db::open()?;
    // the prompt's own captured folder; project path covers pre-folder rows
    let (project_id, folder): (String, Option<String>) = conn
        .query_row(
            "SELECT project_id, folder FROM prompts WHERE id = ?1",
            [prompt_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| "Prompt not found".to_string())?;
    let folder = folder
        .or_else(|| project_path(&read_store(), &project_id))
        .ok_or("No folder known for this prompt")?;
    crate::track::revert_prompt(&conn, &folder, prompt_id)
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
        // capture-engine toggles:
        //   disk / ax — missing key means on
        //   mcp — missing key means off (opt-in)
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
        crate::platform::macos::ax::is_trusted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Opens Privacy & Security → Accessibility (macOS only; no-op elsewhere).
#[tauri::command]
pub fn open_accessibility_settings(app: tauri::AppHandle) {
    crate::show_main_window(&app);
    #[cfg(target_os = "macos")]
    {
        crate::platform::macos::ax::prompt_for_trust();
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

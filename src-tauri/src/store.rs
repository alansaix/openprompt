//! The shared JSON store (`~/.aipub-agent/store.json`) for projects /
//! settings / activeProjectId, plus the one capture path all engines
//! (capture transcripts, mcp, macOS enhance) append through. Prompt rows
//! themselves live in SQLite ([`crate::db`]).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::paths::app_data_dir;

pub fn store_path() -> PathBuf {
    app_data_dir().join("store.json")
}

pub fn read_store() -> Value {
    std::fs::read_to_string(store_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({ "projects": [] }))
}

pub fn write_store(v: &Value) -> Result<(), String> {
    let p = store_path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let body = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    // atomic: write to a temp file then rename over the real one, so a process
    // killed mid-write can never truncate the store into an empty/corrupt file
    // (which read_store's fallback would then persist as data loss).
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, &body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

/// The project's tracked folder, if one is set and non-empty.
pub fn project_path(store: &Value, project_id: &str) -> Option<String> {
    store["projects"]
        .as_array()?
        .iter()
        .find(|p| p["id"].as_str() == Some(project_id))?["path"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Append a captured prompt to the active project, honoring the per-source
/// Settings toggle (missing key = on). Shared by all capture engines; the
/// GUI tray syncs via the store-mtime watcher in tray.rs.
pub fn capture_prompt(text: &str, source: &str) -> Result<(), String> {
    capture_prompt_deduped(text, source, None, None)
}

/// Like [`capture_prompt`], but `dedupe_id` (e.g. transcript path + line hash)
/// uniquely identifies one chat turn so parallel chats with the same wording
/// are kept, while true double-delivery of the same event is dropped.
/// `folder` is the IDE workspace the prompt was typed in, when the transcript
/// reveals it; the active project's manually set path is the fallback.
pub fn capture_prompt_deduped(
    text: &str,
    source: &str,
    dedupe_id: Option<&str>,
    folder: Option<&str>,
) -> Result<(), String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(());
    }
    let mut store = read_store();
    if store["settings"]["sources"][source].as_bool() == Some(false) {
        return Ok(()); // this source is turned off
    }
    let mut active = store["activeProjectId"].as_str().unwrap_or("").to_string();
    let active_ok = !active.is_empty()
        && store["projects"]
            .as_array()
            .is_some_and(|a| a.iter().any(|p| p["id"].as_str() == Some(active.as_str())));
    // recover instead of failing the mandatory MCP save_prompt call: a brand-
    // new project is often created then used before the UI "Set active" click
    if !active_ok {
        let Some(id) = store["projects"]
            .as_array()
            .and_then(|a| a.last())
            .and_then(|p| p["id"].as_str())
            .map(str::to_string)
        else {
            return Err("No active project - pick one from the Openprompt menu-bar icon".into());
        };
        active = id;
        store["activeProjectId"] = json!(&active);
    }
    let conn = crate::db::open()?;
    let folder = folder
        .map(str::to_string)
        .or_else(|| project_path(&store, &active));
    // edits sitting on disk were caused by the *previous* prompt of this
    // folder — attribute them before this one becomes the newest (track.rs)
    if let Some(f) = &folder {
        let _ = crate::track::scan(&conn, f);
    }
    crate::db::insert(
        &conn,
        &active,
        text,
        source,
        now_ms(),
        dedupe_id,
        folder.as_deref(),
    )?;
    if !active_ok {
        write_store(&store)?; // persist the recovered activeProjectId
    }
    Ok(())
}

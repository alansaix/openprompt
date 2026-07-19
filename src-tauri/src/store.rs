//! The single shared JSON store (`~/.aipub-agent/store.json`) and the one
//! capture path both engines (mac.rs AX + mcp.rs server) append through.
// ponytail: single JSON file, last-writer-wins.
// Move to SQLite if concurrent writes ever become a real problem.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

pub fn store_path() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
        .join(".aipub-agent")
        .join("store.json")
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

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Append a captured prompt to the active project, honoring the per-source
/// Settings toggle (missing key = on). Shared by both capture engines; the
/// GUI tray syncs via the store-mtime watcher in tray.rs.
pub fn capture_prompt(text: &str, source: &str) -> Result<(), String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(());
    }
    let mut store = read_store();
    if store["settings"]["sources"][source].as_bool() == Some(false) {
        return Ok(()); // this source is turned off
    }
    let active = store["activeProjectId"].as_str().unwrap_or("").to_string();
    if active.is_empty()
        || !store["projects"]
            .as_array()
            .is_some_and(|a| a.iter().any(|p| p["id"].as_str() == Some(active.as_str())))
    {
        return Err("No active project — pick one from the 📁 menu-bar item".into());
    }
    // drop an identical text captured within the last 10s: models sometimes
    // double-call save_prompt, and with both engines on the AX capture and the
    // MCP capture of the same prompt would otherwise both land
    let dup = store["projects"].as_array().is_some_and(|a| {
        a.iter()
            .flat_map(|p| p["prompts"].as_array().into_iter().flatten())
            .any(|pr| {
                pr["text"] == text
                    && now_ms().saturating_sub(pr["at"].as_u64().unwrap_or(0)) < 10_000
            })
    });
    if dup {
        return Ok(());
    }
    append_prompt(&mut store, &active, text, source)?;
    write_store(&store)
}

pub fn append_prompt(
    store: &mut Value,
    project_id: &str,
    text: &str,
    source: &str,
) -> Result<(), String> {
    let projects = store["projects"].as_array_mut().ok_or("corrupt store")?;
    let proj = projects
        .iter_mut()
        .find(|p| p["id"].as_str() == Some(project_id))
        .ok_or("Project not found")?;
    proj["prompts"]
        .as_array_mut()
        .ok_or("corrupt store")?
        .push(json!({
            "id": now_ms().to_string(),
            "text": text,
            "source": source,
            "at": now_ms()
        }));
    Ok(())
}

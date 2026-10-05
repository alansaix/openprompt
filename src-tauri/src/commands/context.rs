//! Per-project instructions and file index; progress via `context-index` events.

use serde_json::{json, Value};

use crate::store::read_store;

use super::{projects::get_store, INDEXING};

/// Custom instructions and context / index switches. Each field is optional.
#[tauri::command]
pub fn set_project_context(
    id: String,
    instructions: Option<String>,
    enabled: Option<bool>,
    index_on: Option<bool>,
) -> Result<Value, String> {
    crate::store::update(|store| {
        let proj = store["projects"]
            .as_array_mut()
            .ok_or("corrupt store")?
            .iter_mut()
            .find(|p| p["id"].as_str() == Some(id.as_str()))
            .ok_or("Project not found")?;
        if let Some(text) = instructions {
            proj["instructions"] = json!(text.trim());
        }
        if let Some(on) = enabled {
            proj["contextOn"] = json!(on);
        }
        if let Some(on) = index_on {
            proj["indexOn"] = json!(on);
        }
        Ok(())
    })?;
    Ok(get_store(None))
}

/// The project's context as the panel shows it.
#[tauri::command(async)]
pub fn get_context(project_id: String) -> Result<Value, String> {
    let store = read_store();
    let (instructions, enabled) = crate::context::settings(&store, &project_id);
    let index_on = crate::context::index_on(&store, &project_id);
    let conn = crate::db::open()?;
    let mut out = crate::context::summary(&conn, &store, &project_id);
    out["instructions"] = json!(instructions);
    out["enabled"] = json!(enabled);
    out["indexOn"] = json!(index_on);
    Ok(out)
}

/// What the index holds, repository by repository, for the Index page.
#[tauri::command(async)]
pub fn index_details(project_id: String) -> Result<Value, String> {
    let store = read_store();
    let conn = crate::db::open()?;
    Ok(crate::context::details(&conn, &store, &project_id, true))
}

/// What an agent asking the index about `query` would get, and its cost.
#[tauri::command(async)]
pub fn index_preview(project_id: String, query: String) -> Result<Value, String> {
    crate::context::preview(&project_id, &query)
}

/// Add index roots and rebuild in the background (`context-index` events).
#[tauri::command]
pub fn add_context_files(
    app: tauri::AppHandle,
    project_id: String,
    paths: Vec<String>,
) -> Result<Value, String> {
    // Project indexing is available on Free and Pro (see pricing).
    start_index_job(app, project_id, IndexAction::Add(paths))
}

/// Remove user path roots. `clear: true` wipes now; else rebuilds in the background.
#[tauri::command]
pub fn remove_context_files(
    app: tauri::AppHandle,
    project_id: String,
    paths: Vec<String>,
    clear: Option<bool>,
) -> Result<Value, String> {
    if clear == Some(true) {
        let n = crate::context::clear(&crate::db::open()?, &project_id)?;
        // Same click also clears any context file an earlier version wrote.
        let removed = crate::context::remove_leftovers(&project_id).len();
        return Ok(json!({ "cleared": n, "removed": removed, "started": false }));
    }
    start_index_job(app, project_id, IndexAction::Remove(paths))
}

/// Rebuild the index in the background. Progress via `context-index` events.
#[tauri::command]
pub fn sync_context(app: tauri::AppHandle, project_id: String) -> Result<Value, String> {
    start_index_job(app, project_id, IndexAction::Sync)
}

/// The project's context as markdown.
#[tauri::command(async)]
pub fn context_bundle(project_id: String) -> Result<String, String> {
    crate::context::bundle(&project_id)
}

// -- background index jobs (don't block the UI) --

enum IndexAction {
    Sync,
    Add(Vec<String>),
    Remove(Vec<String>),
}

fn start_index_job(
    app: tauri::AppHandle,
    project_id: String,
    action: IndexAction,
) -> Result<Value, String> {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    use tauri::Emitter;

    if INDEXING.swap(true, Ordering::SeqCst) {
        return Err("Indexing is already running in the background.".into());
    }

    std::thread::spawn(move || {
        let pid = project_id.clone();
        let mut last_emit = Instant::now() - Duration::from_secs(1);
        let mut send = |mut p: Value| {
            let phase = p["phase"].as_str().unwrap_or("");
            // final "done" is emitted once below with the full result
            if phase == "done" {
                return;
            }
            let now = Instant::now();
            // hard cap UI traffic - Channel floods were freezing the webview
            if now.duration_since(last_emit) < Duration::from_millis(300) {
                return;
            }
            last_emit = now;
            p["projectId"] = json!(&pid);
            let _ = app.emit("context-index", p);
        };

        let result = (|| -> Result<Value, String> {
            match action {
                IndexAction::Sync => {
                    let mut out =
                        crate::context::reindex(&crate::db::open()?, &project_id, Some(&mut send))?;
                    // Nothing is written into the folders any more; Sync takes out
                    // what earlier versions left there.
                    let gone = crate::context::remove_leftovers(&project_id);
                    if !gone.is_empty() {
                        out["removed"] = json!(gone);
                    }
                    Ok(out)
                }
                IndexAction::Add(paths) => crate::context::add_paths(
                    &crate::db::open()?,
                    &project_id,
                    &paths,
                    Some(&mut send),
                ),
                IndexAction::Remove(paths) => crate::context::remove_paths(
                    &crate::db::open()?,
                    &project_id,
                    &paths,
                    Some(&mut send),
                ),
            }
        })();

        INDEXING.store(false, Ordering::SeqCst);

        match result {
            Ok(mut r) => {
                r["phase"] = json!("done");
                r["projectId"] = json!(project_id);
                let _ = app.emit("context-index", r);
            }
            Err(e) => {
                let _ = app.emit(
                    "context-index",
                    json!({
                        "phase": "error",
                        "projectId": project_id,
                        "error": e,
                    }),
                );
            }
        }
    });

    Ok(json!({ "started": true }))
}

/// The project index MCP server: the switch, and which installed IDEs have it.
#[tauri::command(async)]
pub fn ide_index_status() -> Value {
    crate::mcp::install::status()
}

/// Register (or remove) the project index MCP server in every installed IDE.
#[tauri::command(async)]
pub fn ide_index_set(on: bool) -> Result<Value, String> {
    if on {
        crate::policy::check(crate::policy::Rule::ConnectApps)?;
    }
    crate::mcp::install::set(on)
}

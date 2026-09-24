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
    // Write the context file into the project's folders; the UI then applies it.
    repo_files: Option<bool>,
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
        if let Some(on) = repo_files {
            proj["contextFileOn"] = json!(on);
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
    out["repoFiles"] = json!(crate::context::repo_files_on(&store, &project_id));
    // Whether the IDEs get this context from the MCP server instead.
    out["ideIndex"] = json!(crate::mcp::install::enabled_in(&store));
    Ok(out)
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
        // Same click also takes OpenPrompt.context.mdc out of the project folders.
        let written = crate::context::sync_ide_files(&project_id, false)
            .ok()
            .and_then(|v| v["written"].as_array().map(|a| a.len()))
            .unwrap_or(0);
        return Ok(json!({ "cleared": n, "written": written, "started": false }));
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

/// Write or remove `OpenPrompt.context.mdc` in the project's folder.
#[tauri::command]
pub async fn sync_ide_context(project_id: String, write: bool) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || crate::context::sync_ide_files(&project_id, write))
        .await
        .map_err(|e| e.to_string())?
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
                    // The folders get the context file only if the project wants it
                    // there; otherwise Sync takes out any left from before.
                    if let Ok(w) = crate::context::apply_repo_files(&project_id) {
                        out["contextFile"] = w;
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
    crate::mcp::install::set(on)
}

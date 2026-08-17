//! Project CRUD and prompt/file-change reads.

use serde_json::{json, Value};

use crate::store::{now_ms, project_path, read_store};

use super::{log_line, scan::mark_dirty};

/// `(async)` matters here: a plain `#[tauri::command]` runs on the **main
#[tauri::command(async)]
pub fn get_store() -> Value {
    let mut store = read_store();
    // Which projects the plan no longer covers, resolved once for the whole
    // list so the UI never has to ask separately - or forget to.
    let locked = crate::store::locked_project_ids(&store, crate::account::lock_limit());
    // Attach each project's newest prompts from SQLite.
    if let Ok(conn) = crate::db::open() {
        for p in store["projects"].as_array_mut().into_iter().flatten() {
            if let Some(id) = p["id"].as_str().map(str::to_string) {
                p["prompts"] = json!(crate::db::recent_prompts(&conn, &id, 200));
            }
        }
    }
    for p in store["projects"].as_array_mut().into_iter().flatten() {
        let over = p["id"].as_str().is_some_and(|id| locked.iter().any(|l| l == id));
        p["locked"] = json!(over);
    }
    store
}

/// Reject folders that don't exist, and normalize away trailing slashes so prefix matching in [`crate::store::project_for_folder`] is exact.
fn clean_folders(folders: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = vec![];
    for f in folders {
        let f = f.trim().trim_end_matches('/').trim_end_matches('\\');
        if f.is_empty() {
            continue;
        }
        let p = std::path::Path::new(f);
        if !p.is_dir() {
            return Err(format!("Folder not found: {f}"));
        }
        // canonicalize so /tmp and /private/tmp can't split one folder in two
        let c = p
            .canonicalize()
            .map(|c| c.to_string_lossy().into_owned())
            .unwrap_or_else(|_| f.to_string());
        if !out.contains(&c) {
            out.push(c);
        }
    }
    Ok(out)
}

/// Every folder any project watches - the scan set. A project is its folders, so there is no separate notion of "recently used" any more.
fn watched_folders(store: &Value) -> Vec<String> {
    crate::store::all_watched_folders(store)
        .into_iter()
        .map(|(f, _)| f)
        .collect()
}

/// "Load older" pagination: one keyset page of prompts older than the cursor. `project_id` None = all projects. Page size fixed at 200.
#[tauri::command(async)]
pub fn get_prompts(project_id: Option<String>, before_at: i64, before_id: i64) -> Vec<Value> {
    crate::db::open()
        .map(|c| crate::db::prompts_page(&c, project_id.as_deref(), before_at, before_id, 200))
        .unwrap_or_default()
}

/// Keep in sync with MAX_PROJECT_NAME_LEN / MAX_PROJECT_FOLDERS in nav-main.tsx.
const MAX_PROJECT_NAME_LEN: usize = 40;

const MAX_PROJECT_FOLDERS: usize = 5;

/// A project is a name plus the folders it watches - at least one, because the folders are what route prompts and file changes to it.
#[tauri::command(async)]
pub fn create_project(name: String, folders: Vec<String>) -> Result<Value, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("Project name is empty".into());
    }
    if name.chars().count() > MAX_PROJECT_NAME_LEN {
        return Err(format!(
            "Project name must be {MAX_PROJECT_NAME_LEN} characters or fewer"
        ));
    }
    let folders = clean_folders(&folders)?;
    if folders.is_empty() {
        return Err("Add at least one project folder - prompts are matched to a project by the folder they were typed in".into());
    }
    if folders.len() > MAX_PROJECT_FOLDERS {
        return Err(format!(
            "A project can have at most {MAX_PROJECT_FOLDERS} folders"
        ));
    }
    crate::account::sync();
    let id = crate::store::update(|store| {
    if let Some(clash) = folder_owner(store, &folders, "") {
        return Err(clash);
    }
    let projects = store["projects"].as_array_mut().ok_or("corrupt store")?;
    // Free plans cap the number of projects. Checked here rather than in the
    // UI because this command is also reachable from the MCP server, and a
    // limit only the dashboard knows about is not a limit.
    if let Some(limit) = crate::account::project_limit() {
        if projects.len() as u64 >= limit {
            return Err(format!(
                "Your plan keeps up to {limit} projects, and you have {}. \
                 Delete one you're finished with, or upgrade to Pro for unlimited projects.",
                projects.len()
            ));
        }
    }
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
        "folders": folders,
        // every project is monitored from the moment it exists; pausing is an explicit choice, not something a new project has to be promoted out of
        "active": true,
        "prompts": []
    }));
    Ok(id)
    })?;
    if let Ok(conn) = crate::db::open() {
        for f in crate::store::project_folders(&read_store(), &id) {
            let _ = crate::track::scan(&conn, &f); // seed the change baseline
        }
    }
    // Choosing these folders *is* the grant to watch and change them - the
    // dialog says so before this runs. Recording it here is what makes the
    // permission visible and revocable in Settings rather than implicit.
    let _ = crate::permissions::grant(&format!("folders:{id}"));
    mark_dirty(&id); // index it and write its context file without being asked
    report_project_count();
    Ok(get_store())
}

/// Tell the website how many projects exist, so the dashboard can show "3 of 5"
fn report_project_count() {
    let n = read_store()["projects"]
        .as_array()
        .map(|p| p.len())
        .unwrap_or(0);
    std::thread::spawn(move || crate::account::report_projects(n));
}

/// Two projects watching the same folder would make routing ambiguous, so the second one is refused. `skip_id` is the project being edited.
fn folder_owner(store: &Value, folders: &[String], skip_id: &str) -> Option<String> {
    for f in folders {
        let owner = crate::store::project_for_folder(store, f)?;
        if owner == skip_id {
            continue;
        }
        let name = store["projects"]
            .as_array()?
            .iter()
            .find(|p| p["id"].as_str() == Some(owner.as_str()))?["name"]
            .as_str()
            .unwrap_or("another project");
        return Some(format!("\"{f}\" is already watched by \"{name}\""));
    }
    None
}

/// Replace the folders a project watches.
#[tauri::command(async)]
pub fn set_project_folders(id: String, folders: Vec<String>) -> Result<Value, String> {
    let folders = clean_folders(&folders)?;
    if folders.is_empty() {
        return Err("A project needs at least one folder".into());
    }
    if folders.len() > MAX_PROJECT_FOLDERS {
        return Err(format!(
            "A project can have at most {MAX_PROJECT_FOLDERS} folders"
        ));
    }
    crate::store::update(|store| {
        if let Some(clash) = folder_owner(&store, &folders, &id) {
            return Err(clash);
        }
        // folders being dropped: take our generated files back out of them before
        // we forget they were ever ours. Their baselines go on the next GC pass.
        for gone in crate::store::project_folders(&store, &id)
            .iter()
            .filter(|f| !folders.contains(f))
        {
            crate::context::remove_context_file(std::path::Path::new(gone));
        }
        let proj = store["projects"]
            .as_array_mut()
            .ok_or("corrupt store")?
            .iter_mut()
            .find(|p| p["id"].as_str() == Some(id.as_str()))
            .ok_or("Project not found")?;
        proj["folders"] = json!(folders);
        proj.as_object_mut().map(|o| o.remove("path")); // superseded
        Ok(())
    })?;
    if let Ok(conn) = crate::db::open() {
        for f in &folders {
            let _ = crate::track::scan(&conn, f);
        }
    }
    mark_dirty(&id); // the folder set changed, so the index and context did too
    Ok(get_store())
}

#[tauri::command(async)]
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
    crate::store::update(|store| {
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
        Ok(())
    })?; // tray picks the new name up via the mtime watcher
    Ok(get_store())
}

#[tauri::command(async)]
pub fn set_favorite(id: String, favorite: bool) -> Result<Value, String> {
    let prompt_id: i64 = id.parse().map_err(|_| "Bad prompt id".to_string())?;
    let conn = crate::db::open()?;
    crate::db::set_favorite(&conn, prompt_id, favorite)?;
    Ok(get_store())
}

/// Delete a project and everything it owns: its prompts, file-change history,
#[tauri::command(async)]
pub fn delete_project(id: String) -> Result<Value, String> {
    // A project's permissions die with it, so a later project cannot inherit
    // them by reusing an id.
    crate::permissions::forget_project(&id);
    crate::store::update(|store| {
        let folders = crate::store::project_folders(&store, &id);
        // take our generated files back out of the user's repo
        let _ = crate::context::sync_ide_files(&id, false);

        store["projects"]
            .as_array_mut()
            .ok_or("corrupt store")?
            .retain(|p| p["id"].as_str() != Some(id.as_str()));
        if let Ok(conn) = crate::db::open() {
            let rows = crate::db::delete_project_data(&conn, &id, &folders);
            log_line(&format!(
                "deleted project {id}: {rows} rows, {} folders",
                folders.len()
            ));
        }
        Ok(())
    })?;
    report_project_count(); // freeing a slot should show on the dashboard too
    Ok(get_store())
}

/// What a user is told when they reach for a project their plan no longer covers.
fn over_limit_message(store: &Value) -> String {
    let count = store["projects"].as_array().map(Vec::len).unwrap_or(0);
    let limit = crate::account::lock_limit().unwrap_or(0) as usize;
    let over = count.saturating_sub(limit);
    format!(
        "This project is locked: your plan keeps {limit} projects and you have {count}. \
         Nothing has been deleted - delete {over} project{} to unlock the rest, \
         or upgrade to Pro for unlimited projects.",
        if over == 1 { "" } else { "s" }
    )
}

/// Pause or resume monitoring for one project.
#[tauri::command(async)]
pub fn set_project_active(id: String, active: bool) -> Result<Value, String> {
    crate::account::sync();
    crate::store::update(|store| {
        // Resuming a locked project would be a way round the cap, so it is refused
        // rather than silently ignored. Pausing one is still allowed - that is the
        // user tidying up, and it is what they may be about to delete.
        if active && crate::store::is_locked(&store, &id) {
            return Err(over_limit_message(&store));
        }
        let proj = store["projects"]
            .as_array_mut()
            .ok_or("corrupt store")?
            .iter_mut()
            .find(|p| p["id"].as_str() == Some(id.as_str()))
            .ok_or("Project not found")?;
        proj["active"] = json!(active);
        Ok(())
    })?;
    if active {
        if let Ok(conn) = crate::db::open() {
            for f in crate::store::project_folders(&read_store(), &id) {
                let _ = crate::track::scan(&conn, &f);
            }
        }
        mark_dirty(&id); // catch up on whatever happened while it was paused
    }
    Ok(get_store())
}

/// Manual "check for file changes now" - the capture path and the background
#[tauri::command(async)]
pub fn scan_project(id: String) -> Result<Value, String> {
    let store = read_store();
    let conn = crate::db::open()?;
    let folders = match crate::store::project_folders(&store, &id) {
        f if !f.is_empty() => f,
        _ => watched_folders(&store),
    };
    if folders.is_empty() {
        return Err("No project folders to scan - add a folder to a project first.".into());
    }
    for f in folders {
        let _ = crate::track::scan(&conn, &f);
    }
    Ok(get_store())
}

/// File changes attributed to one prompt, for the diff view.
#[tauri::command(async)]
pub fn get_changes(prompt_id: String) -> Result<Vec<Value>, String> {
    let id: i64 = prompt_id.parse().map_err(|_| "Bad prompt id".to_string())?;
    let conn = crate::db::open()?;
    let folder: Option<Option<String>> = conn
        .query_row("SELECT folder FROM prompts WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .ok();
    if let Some(Some(f)) = folder {
        let _ = crate::track::scan(&conn, &f);
    }
    Ok(crate::track::changes_for_prompt(&conn, id))
}

/// Revert one prompt's file changes; returns {reverted: [...], skipped: [...]} where skipped files were modified again since (left untouched).
#[tauri::command(async)]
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
    crate::permissions::require(
        &format!("folders:{project_id}"),
        "restore files in this project's folders",
    )?;
    let folder = folder
        .or_else(|| project_path(&read_store(), &project_id))
        .ok_or("No folder known for this prompt")?;
    crate::track::revert_prompt(&conn, &folder, prompt_id)
}

/// Revert a single file of one prompt - the per-file discard in the diff view. Returns the same {reverted, skipped} shape as `revert_prompt`.
#[tauri::command(async)]
pub fn revert_change(change_id: String) -> Result<Value, String> {
    let cid: i64 = change_id.parse().map_err(|_| "Bad change id".to_string())?;
    let conn = crate::db::open()?;
    let (prompt_id, change_folder): (i64, Option<String>) = conn
        .query_row(
            "SELECT prompt_id, folder FROM changes WHERE id = ?1",
            [cid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| "Change not found".to_string())?;
    if let Ok(owner) = conn.query_row::<String, _, _>(
        "SELECT project_id FROM prompts WHERE id = ?1",
        [prompt_id],
        |r| r.get(0),
    ) {
        crate::permissions::require(
            &format!("folders:{owner}"),
            "restore files in this project's folders",
        )?;
    }
    // rows written before the folder column existed fall back like revert_prompt
    let folder = match change_folder {
        Some(f) => f,
        None => {
            let (project_id, prompt_folder): (String, Option<String>) = conn
                .query_row(
                    "SELECT project_id, folder FROM prompts WHERE id = ?1",
                    [prompt_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(|_| "Prompt not found".to_string())?;
            prompt_folder
                .or_else(|| project_path(&read_store(), &project_id))
                .ok_or("No folder known for this change")?
        }
    };
    crate::track::revert_change(&conn, &folder, cid)
}

// -- git (see git.rs) --

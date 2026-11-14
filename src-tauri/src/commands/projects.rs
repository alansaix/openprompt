//! Project CRUD and prompt/file-change reads.

use serde_json::{json, Value};

use crate::store::{now_ms, project_path, read_store};

use super::{log_line, scan::mark_dirty};

/// Load the store. `async` so this does not block the main thread.
///
/// Prompt text is attached only for `for_project`. The window polls this, and
/// shipping every project's prompts on each poll is what kept the webview large.
#[tauri::command(async)]
pub fn get_store(for_project: Option<String>) -> Value {
    let mut store = read_store();
    let locked = crate::store::locked_project_ids(&store, crate::account::lock_limit());
    let want = for_project.filter(|id| !id.is_empty());
    for p in store["projects"].as_array_mut().into_iter().flatten() {
        if let Some(obj) = p.as_object_mut() {
            obj.remove("prompts");
        }
    }
    if let Some(id) = want.as_deref() {
        if let Ok(conn) = crate::db::open() {
            if let Some(p) = store["projects"]
                .as_array_mut()
                .into_iter()
                .flatten()
                .find(|p| p["id"].as_str() == Some(id))
            {
                p["prompts"] = json!(crate::db::recent_prompts(&conn, id, 200));
            }
        }
    }
    for p in store["projects"].as_array_mut().into_iter().flatten() {
        let over = p["id"]
            .as_str()
            .is_some_and(|id| locked.iter().any(|l| l == id));
        p["locked"] = json!(over);
    }
    store["repos"] = json!(crate::store::repo_list(&store));
    store
}

/// Add a repository to the list. It is a folder to work in with git; nothing
/// in it is monitored until a project takes it.
#[tauri::command(async)]
pub fn add_repo(folder: String) -> Result<Value, String> {
    let folder = clean_folders(&[folder])?.pop().ok_or("Choose a folder")?;
    crate::store::update(|store| {
        let mut list = crate::store::repo_list(store);
        if !list.contains(&folder) {
            list.push(folder);
        }
        store["repos"] = json!(list);
        Ok(())
    })?;
    Ok(get_store(None))
}

/// Take a repository off the list. The folder on disk is not touched. One a
/// project monitors stays until it is taken out of that project.
#[tauri::command(async)]
pub fn remove_repo(folder: String) -> Result<Value, String> {
    crate::store::update(|store| {
        let owner = store["projects"].as_array().and_then(|a| {
            a.iter().find(|p| {
                p["id"]
                    .as_str()
                    .is_some_and(|id| crate::store::project_folders(store, id).contains(&folder))
            })
        });
        if let Some(p) = owner {
            return Err(format!(
                "\"{}\" monitors this repository. Remove it from the project first.",
                p["name"].as_str().unwrap_or("A project")
            ));
        }
        let list: Vec<String> = crate::store::repo_list(store)
            .into_iter()
            .filter(|f| f != &folder)
            .collect();
        store["repos"] = json!(list);
        Ok(())
    })?;
    Ok(get_store(None))
}

/// A small stamp for the open project. The window calls `get_store` only when
/// this changes, instead of copying prompt text into the page every two seconds.
#[tauri::command(async)]
pub fn store_revision(for_project: Option<String>) -> String {
    let mtime = std::fs::metadata(crate::store::store_path())
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let id = for_project.unwrap_or_default();
    let stats = crate::db::open()
        .ok()
        .and_then(|conn| crate::db::prompt_stamp(&conn, &id).ok())
        .unwrap_or_else(|| "0:0:0:0:0:0".into());
    format!("{mtime}|{stats}|{}", crate::account::cached_at())
}

/// Reject missing folders and strip trailing slashes for prefix matching.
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
        // canonicalize so /tmp and /private/tmp can't split one folder in two,
        // then back out of the `\\?\` form it returns on Windows - see
        // `paths::plain`, which is the difference between a watched folder and
        // one nothing ever matches.
        let c = p
            .canonicalize()
            .map(|c| crate::paths::plain(&c.to_string_lossy()))
            .unwrap_or_else(|_| f.to_string());
        if !out.contains(&c) {
            out.push(c);
        }
    }
    Ok(out)
}

/// Every folder any project watches.
fn watched_folders(store: &Value) -> Vec<String> {
    crate::store::all_watched_folders(store)
        .into_iter()
        .map(|(f, _)| f)
        .collect()
}

/// One keyset page of prompts older than the cursor. `project_id` None = all.
#[tauri::command(async)]
pub fn get_prompts(project_id: Option<String>, before_at: i64, before_id: i64) -> Vec<Value> {
    crate::db::open()
        .map(|c| crate::db::prompts_page(&c, project_id.as_deref(), before_at, before_id, 200))
        .unwrap_or_default()
}

/// Keep in sync with MAX_PROJECT_NAME_LEN / MAX_PROJECT_FOLDERS in nav-main.tsx.
const MAX_PROJECT_NAME_LEN: usize = 40;

const MAX_PROJECT_FOLDERS: usize = 5;

/// Create a project: a name plus at least one watched folder.
///
/// `link` is what the user chose about the same project on their other
/// devices: the uid of one to join, `""` to keep this one separate, or
/// nothing when there was nothing to choose - it then joins a plain match
/// that turns up later by itself (see `identity.rs`).
#[tauri::command(async)]
pub fn create_project(
    name: String,
    folders: Vec<String>,
    link: Option<String>,
) -> Result<Value, String> {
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
    // A team that lists its repositories allows only clones of them.
    crate::policy::check_folders(&folders)?;
    // Its account-wide identity, worked out before the store lock: it runs git.
    let identity = crate::identity::fresh(&folders, link.is_none());
    let join = match link.as_deref().map(str::trim) {
        Some(uid) if !uid.is_empty() => Some(crate::identity::remote(uid)?),
        _ => None,
    };
    let id = crate::store::update(|store| {
        if let Some(clash) = folder_owner(store, &folders, "") {
            return Err(clash);
        }
        let projects = store["projects"].as_array_mut().ok_or("corrupt store")?;
        // Enforce the plan's project cap here, not only in the UI.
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
        let mut project = json!({
            "id": id,
            "name": name,
            "createdAt": now_ms(),
            "folders": folders,
            // New projects start monitored.
            "active": true,
            "prompts": []
        });
        for (k, v) in &identity {
            project[k] = v.clone();
        }
        if let Some(m) = &join {
            if let Some(why) = crate::identity::taken(store, &m.uid, &id) {
                return Err(why);
            }
            crate::identity::join(&mut project, m);
        }
        store["projects"]
            .as_array_mut()
            .ok_or("corrupt store")?
            .push(project);
        Ok(id)
    })?;
    if let Ok(conn) = crate::db::open() {
        for f in crate::store::project_folders(&read_store(), &id) {
            let _ = crate::track::scan_in_project(&conn, &f, &id); // seed the change baseline
        }
    }
    // Folder choice is the grant; record it so Settings can revoke it.
    let _ = crate::permissions::grant(&crate::permissions::project_key(&id));
    mark_dirty(&id); // index it and write its context file without being asked
    report_project_count();
    Ok(get_store(None))
}

/// Tell the website how many projects exist.
fn report_project_count() {
    let n = read_store()["projects"]
        .as_array()
        .map(|p| p.len())
        .unwrap_or(0);
    std::thread::spawn(move || crate::account::report_projects(n));
}

/// Refuse a folder already watched by another project. `skip_id` is the editor.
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
    // Only folders being added answer to the team's repository list; one the
    // project already had stays, whatever it is.
    let had = crate::store::project_folders(&read_store(), &id);
    let added: Vec<String> = folders
        .iter()
        .filter(|f| !had.contains(f))
        .cloned()
        .collect();
    crate::policy::check_folders(&added)?;
    if folders.is_empty() {
        return Err("A project needs at least one folder".into());
    }
    if folders.len() > MAX_PROJECT_FOLDERS {
        return Err(format!(
            "A project can have at most {MAX_PROJECT_FOLDERS} folders"
        ));
    }
    // each folder's repository id, outside the lock (it runs git); the ones
    // the project keeps stay as they are
    let known = read_store()["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(id.as_str())))
        .map(|p| p["repos"].clone())
        .unwrap_or_default();
    let repos = crate::identity::repo_ids(&folders, &known);
    crate::store::update(|store| {
        if let Some(clash) = folder_owner(store, &folders, &id) {
            return Err(clash);
        }
        crate::store::keep_repos(store);
        // Remove generated files from dropped folders before forgetting them.
        for gone in crate::store::project_folders(store, &id)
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
        proj["repos"] = json!(repos);
        proj.as_object_mut().map(|o| o.remove("path")); // superseded
        Ok(())
    })?;
    if let Ok(conn) = crate::db::open() {
        for f in &folders {
            let _ = crate::track::scan_in_project(&conn, f, &id);
        }
    }
    mark_dirty(&id); // the folder set changed, so the index and context did too
    crate::usage_sync::changed(); // and which repositories its branches come from
    Ok(get_store(None))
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
        if projects.iter().any(|p| {
            p["name"].as_str() == Some(name.as_str()) && p["id"].as_str() != Some(id.as_str())
        }) {
            return Err(format!("Project \"{name}\" already exists"));
        }
        let proj = projects
            .iter_mut()
            .find(|p| p["id"].as_str() == Some(id.as_str()))
            .ok_or("Project not found")?;
        proj["name"] = json!(name);
        Ok(())
    })?; // tray picks the new name up via the mtime watcher
    crate::usage_sync::changed(); // the website shows the project by name
    Ok(get_store(None))
}

#[tauri::command(async)]
pub fn set_favorite(id: String, favorite: bool) -> Result<Value, String> {
    let prompt_id: i64 = id.parse().map_err(|_| "Bad prompt id".to_string())?;
    let conn = crate::db::open()?;
    crate::db::set_favorite(&conn, prompt_id, favorite)?;
    let project_id: Option<String> = conn
        .query_row(
            "SELECT project_id FROM prompts WHERE id = ?1",
            [prompt_id],
            |r| r.get(0),
        )
        .ok();
    Ok(get_store(project_id))
}

/// Delete captured prompts by id - one IDE capture session at a time.
#[tauri::command(async)]
pub fn delete_prompts(ids: Vec<String>) -> Result<Value, String> {
    crate::policy::check(crate::policy::Rule::DeletePrompts)?;
    let parsed: Vec<i64> = ids.iter().filter_map(|i| i.parse().ok()).collect();
    if parsed.is_empty() {
        return Err("No prompts to delete".into());
    }
    let conn = crate::db::open()?;
    let mut projects = std::collections::BTreeSet::new();
    for id in &parsed {
        if let Ok(pid) = conn.query_row("SELECT project_id FROM prompts WHERE id = ?1", [id], |r| {
            r.get::<_, String>(0)
        }) {
            projects.insert(pid);
        }
    }
    let drop: Vec<String> = parsed
        .iter()
        .map(|id| crate::context::prompt_path(*id))
        .collect();
    crate::db::delete_prompts(&conn, &parsed)?;
    for project_id in &projects {
        crate::context::forget_indexed(&conn, project_id, &drop);
    }
    // The store keeps a recent copy of each project's prompts; drop them there too.
    crate::store::update(|store| {
        for p in store["projects"].as_array_mut().ok_or("corrupt store")? {
            if let Some(list) = p["prompts"].as_array_mut() {
                list.retain(|pr| !ids.iter().any(|i| pr["id"].as_str() == Some(i.as_str())));
            }
        }
        Ok(())
    })?;
    let only = if projects.len() == 1 {
        projects.iter().next().cloned()
    } else {
        None
    };
    for project_id in projects {
        mark_dirty(&project_id);
        let _ = crate::context::autosync(&conn, &project_id);
    }
    Ok(get_store(only))
}

/// Delete a project and everything it owns.
#[tauri::command(async)]
pub fn delete_project(id: String) -> Result<Value, String> {
    crate::policy::check(crate::policy::Rule::DeleteProjects)?;
    // Drop the project's grants so a reused id cannot inherit them.
    crate::permissions::forget_project(&id);
    let (folders, found, keep) = crate::store::update(|store| {
        let folders = crate::store::project_folders(store, &id);
        // Its repositories stay on the list; only the monitoring ends.
        crate::store::keep_repos(store);
        // take any file an earlier version generated back out of the user's repo
        for f in &folders {
            crate::context::remove_context_file(std::path::Path::new(f));
        }

        let projects = store["projects"].as_array_mut().ok_or("corrupt store")?;
        let before = projects.len();
        projects.retain(|p| p["id"].as_str() != Some(id.as_str()));
        let keep: Vec<String> = projects
            .iter()
            .filter_map(|p| p["id"].as_str().map(str::to_string))
            .collect();
        Ok((folders, projects.len() < before, keep))
    })?;
    // Only a delete that found the project may sweep or wipe: an unreadable
    // store also reads as "no projects", and that must cost the user nothing.
    let last = found && keep.is_empty();
    // Nothing may bring it back: no re-index queued, no open turn sealing.
    crate::commands::scan::forget(&id);
    crate::track::forget_project(&id);
    crate::legacy::drop_project(&id);
    if let Ok(conn) = crate::db::open() {
        let rows = crate::db::delete_project_data(&conn, &id, &folders);
        log_line(&format!(
            "deleted project {id}: {rows} rows, {} folders",
            folders.len()
        ));
        if last {
            match crate::db::wipe_all(&conn) {
                Ok(rows) => log_line(&format!("last project deleted: wiped {rows} more rows")),
                Err(e) => log_line(&format!("last project deleted: wipe failed: {e}")),
            }
        }
    }
    // Mini-git repos, and the chat transcripts earlier versions kept, of
    // projects that are gone - this one included.
    if found {
        let swept = crate::prompt_git::drop_orphans(&keep) + crate::legacy::drop_orphans(&keep);
        if swept > 0 {
            log_line(&format!(
                "deleted project {id}: swept {swept} orphaned folders"
            ));
        }
    }
    report_project_count(); // freeing a slot should show on the dashboard too
    Ok(get_store(None))
}

/// The project as the account's devices know it: its uid, its repositories'
/// ids, the other devices holding the same project, and projects there that
/// may be this one. `refresh` reads the other devices again rather than the
/// last minute's copy.
#[tauri::command(async)]
pub fn project_identity(id: String, refresh: Option<bool>) -> Value {
    crate::identity::ensure_all();
    let reg = crate::identity::registry(refresh.unwrap_or(false));
    crate::identity::view(&read_store(), &id, reg.as_ref().map_err(String::as_str))
}

/// Projects on the user's other devices that a project about to be created
/// may be: the same name, or a repository in common. The Create dialog asks.
#[tauri::command(async)]
pub fn project_matches(name: String, folders: Vec<String>) -> Value {
    // a folder that is gone now is the dialog's to report, not this
    let folders = clean_folders(&folders).unwrap_or_default();
    crate::identity::matches_for(name.trim(), &folders)
}

/// Make this project the one the user's other devices hold as `uid`: on the
/// website their usage counts as one project from then on, past days too.
#[tauri::command(async)]
pub fn link_project(id: String, uid: String) -> Result<Value, String> {
    crate::identity::link(&id, &uid)?;
    Ok(get_store(None))
}

/// Give this project an id of its own again: on the website it separates from
/// the other devices' project, past days too.
#[tauri::command(async)]
pub fn unlink_project(id: String) -> Result<Value, String> {
    crate::identity::unlink(&id)?;
    Ok(get_store(None))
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
    if !active {
        crate::policy::check(crate::policy::Rule::PauseProjects)?;
    }
    crate::store::update(|store| {
        // Refuse resuming a locked project; pausing one is still allowed.
        if active && crate::store::is_locked(store, &id) {
            return Err(over_limit_message(store));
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
                let _ = crate::track::scan_in_project(&conn, &f, &id);
            }
        }
        mark_dirty(&id); // catch up on whatever happened while it was paused
    }
    Ok(get_store(None))
}

/// Manual "check for file changes now".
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
    for f in &folders {
        let _ = crate::track::scan_in_project(&conn, f, &id);
    }
    Ok(get_store(Some(id)))
}

/// "Check for prompts": replay the project's transcripts and add what live
/// capture missed - prompts, their file changes, their usage.
#[tauri::command(async)]
pub fn rescan_captures(id: String) -> Result<Value, String> {
    crate::capture::rescan(&id)
}

/// File changes attributed to one prompt, for the diff view.
#[tauri::command(async)]
pub fn get_changes(prompt_id: String) -> Result<Vec<Value>, String> {
    let id: i64 = prompt_id.parse().map_err(|_| "Bad prompt id".to_string())?;
    let conn = crate::db::open()?;
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT project_id, COALESCE(sealed, 0) FROM prompts WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    // Deleted (Captures' Delete): an error, not "no files changed".
    let Some((project_id, sealed)) = row else {
        return Err(PROMPT_GONE.into());
    };
    // A sealed turn is frozen; scanning would dump later dirty files onto
    // whichever prompt is still open.
    if sealed == 0 {
        let _ = crate::track::scan_project(&conn, &project_id);
    }
    Ok(crate::track::changes_for_prompt(&conn, id))
}

const PROMPT_GONE: &str = "That prompt was deleted.";

/// Revert one prompt's changes. Skipped files were modified again since.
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
        &crate::permissions::project_key(&project_id),
        "restore files in this project's folders",
    )?;
    let folder = folder
        .or_else(|| project_path(&read_store(), &project_id))
        .ok_or("No folder known for this prompt")?;
    crate::track::revert_prompt(&conn, &folder, prompt_id)
}

/// Revert one file of a prompt; same `{reverted, skipped}` as `revert_prompt`.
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
            &crate::permissions::project_key(&owner),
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

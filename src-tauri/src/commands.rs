//! Tauri commands invoked from the dashboard webview.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::store::{now_ms, project_path, read_store, write_store};

/// `(async)` matters here: a plain `#[tauri::command]` runs on the **main
/// thread**, and this one opens SQLite and serializes up to 1000 prompts per
/// project — 30 times a minute, because the dashboard polls it every 2s.
/// Anything heavy on that thread is a frozen window.
#[tauri::command(async)]
pub fn get_store() -> Value {
    let mut store = read_store();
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

/// Walk the recently used workspace folders for file changes, forever, on a
/// thread of its own.
///
/// This used to be inlined into `get_store` behind a 15s throttle, which meant
/// a full recursive walk — every text file under 512 KB read and diffed against
/// the baseline — ran **on the main thread** every 15 seconds. That is exactly
/// what a periodic freeze looks like, and it got worse as projects grew.
pub fn spawn_scan_loop() {
    std::thread::spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_secs(15));
        let store = read_store();
        let Ok(conn) = crate::db::open() else { continue };
        for (folder, project) in crate::store::all_watched_folders(&store) {
            // files moved in a watched folder → that project's index is stale
            if crate::track::scan(&conn, &folder).unwrap_or(0) > 0 {
                mark_dirty(&project);
            }
        }
        crate::store::purge_unassigned(&conn);
        gc_orphans(&conn, &store);

        // …then rebuild whatever went stale, and rewrite its context file so
        // Enhance reads something current. Coalesced to one pass per tick: a
        // burst of prompts costs one reindex, not one each.
        for project in take_dirty() {
            if !crate::store::is_active(&store, &project) {
                continue;
            }
            // never fight a user-triggered index for the write lock
            if INDEXING.swap(true, std::sync::atomic::Ordering::SeqCst) {
                mark_dirty(&project); // try again next tick
                break;
            }
            let done = crate::context::autosync(&conn, &project);
            INDEXING.store(false, std::sync::atomic::Ordering::SeqCst);
            match done {
                // outside the INDEXING flag: embedding is slow (first run
                // downloads the model) and must never block a user-triggered
                // index; the rows it fills are per-chunk updates, not a rebuild
                Ok(_) => crate::embed::embed_missing(&conn, &project),
                Err(e) => log_line(&format!("autosync {project} failed: {e}")),
            }
        }
    });
}

/// Projects whose index and context file no longer match reality. Written by
/// capture, by transcript-reported edits, and by the folder scan; drained by
/// the loop above.
// ponytail: a set of ids, not a queue of events — the work is "rebuild this
// project", which is idempotent and collapses naturally.
static DIRTY: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Mark a project for automatic re-index + context-file refresh. Cheap and
/// non-blocking: the real work happens on the scan loop's next tick.
pub fn mark_dirty(project_id: &str) {
    if project_id.is_empty() {
        return; // unassigned prompts have no project to rebuild yet
    }
    if let Ok(mut d) = DIRTY.lock() {
        d.insert(project_id.to_string());
    }
}

fn take_dirty() -> Vec<String> {
    DIRTY
        .lock()
        .map(|mut d| std::mem::take(&mut *d).into_iter().collect())
        .unwrap_or_default()
}

fn log_line(msg: &str) {
    use std::io::Write;
    let p = crate::paths::app_data_dir().join("mcp.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{} {msg}", now_ms());
    }
}

/// Drop baseline snapshots for folders no project owns any more.
///
/// Deleting a project cleans up its own rows, but folders also stop being owned
/// when they're removed from a project, or when the app was closed while that
/// happened. This is the sweep that catches all of it — and the only thing that
/// reclaims the arrears of every folder ever pointed at a project.
///
/// A baseline row holds a file's full text, so the arrears are measured in
/// hundreds of megabytes, not rows. After a large collection the space has to
/// be handed back to the filesystem explicitly: SQLite keeps freed pages for
/// reuse otherwise, and the file never shrinks.
fn gc_orphans(conn: &rusqlite::Connection, store: &Value) {
    let owned = crate::store::all_project_folders(store);
    // an empty store means "nothing configured yet", not "delete everything" —
    // refusing here keeps a transient unreadable store.json from wiping the DB
    if owned.is_empty() && !store["projects"].as_array().is_some_and(|a| a.is_empty()) {
        return;
    }
    let rows = crate::db::gc_baselines(conn, &owned);
    if rows == 0 {
        return;
    }
    log_line(&format!("gc: dropped {rows} orphaned baseline rows"));
    // ponytail: VACUUM only after a big collection — it rewrites the whole file
    // and needs room for a second copy, so it is not a per-tick operation.
    if rows > 1_000 {
        match conn.execute_batch("VACUUM") {
            Ok(()) => log_line("gc: vacuumed"),
            Err(e) => log_line(&format!("gc: vacuum failed: {e}")),
        }
    }
}

/// Every folder any project watches — the scan set. A project is its folders,
/// so there is no separate notion of "recently used" any more.
fn watched_folders(store: &Value) -> Vec<String> {
    crate::store::all_watched_folders(store)
        .into_iter()
        .map(|(f, _)| f)
        .collect()
}

/// Reject folders that don't exist, and normalize away trailing slashes so
/// prefix matching in [`crate::store::project_for_folder`] is exact.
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

/// "Load older" pagination: one keyset page of prompts older than the cursor.
/// `project_id` None = all projects. Page size fixed at 200.
#[tauri::command(async)]
pub fn get_prompts(project_id: Option<String>, before_at: i64, before_id: i64) -> Vec<Value> {
    crate::db::open()
        .map(|c| crate::db::prompts_page(&c, project_id.as_deref(), before_at, before_id, 200))
        .unwrap_or_default()
}

/// Keep in sync with MAX_PROJECT_NAME_LEN / MAX_PROJECT_FOLDERS in nav-main.tsx.
const MAX_PROJECT_NAME_LEN: usize = 40;
const MAX_PROJECT_FOLDERS: usize = 5;

/// A project is a name plus the folders it watches — at least one, because the
/// folders are what route prompts and file changes to it.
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
        return Err("Add at least one project folder — prompts are matched to a project by the folder they were typed in".into());
    }
    if folders.len() > MAX_PROJECT_FOLDERS {
        return Err(format!(
            "A project can have at most {MAX_PROJECT_FOLDERS} folders"
        ));
    }
    let mut store = read_store();
    if let Some(clash) = folder_owner(&store, &folders, "") {
        return Err(clash);
    }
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
        "folders": folders,
        // every project is monitored from the moment it exists; pausing is an
        // explicit choice, not something a new project has to be promoted out of
        "active": true,
        "prompts": []
    }));
    write_store(&store)?;
    if let Ok(conn) = crate::db::open() {
        for f in crate::store::project_folders(&read_store(), &id) {
            let _ = crate::track::scan(&conn, &f); // seed the change baseline
        }
    }
    mark_dirty(&id); // index it and write its context file without being asked
    Ok(get_store())
}

/// Two projects watching the same folder would make routing ambiguous, so the
/// second one is refused. `skip_id` is the project being edited.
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

/// Replace the folders a project watches. Seeds the change baseline for any
/// newly added folder so the first edit there isn't reported as a whole-repo
/// diff.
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
    let mut store = read_store();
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
    write_store(&store)?;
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

#[tauri::command(async)]
pub fn set_favorite(id: String, favorite: bool) -> Result<Value, String> {
    let prompt_id: i64 = id.parse().map_err(|_| "Bad prompt id".to_string())?;
    let conn = crate::db::open()?;
    crate::db::set_favorite(&conn, prompt_id, favorite)?;
    Ok(get_store())
}

/// Delete a project and everything it owns: its prompts, file-change history,
/// index, folder baselines, and the `.openprompt` files written into its
/// folders. Nothing of it should survive except the user's own source.
///
/// Order matters. The folders and the generated files have to be dealt with
/// *before* the project leaves store.json, because everything that identifies
/// them lives on the project object.
#[tauri::command(async)]
pub fn delete_project(id: String) -> Result<Value, String> {
    let mut store = read_store();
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
    write_store(&store)?;
    Ok(get_store())
}

/// Pause or resume monitoring for one project. Projects run in parallel, so
/// this is a per-project switch — turning one on never turns another off.
/// Resuming re-seeds the change baseline so the gap while it was paused isn't
/// reported as one giant diff against the next prompt.
#[tauri::command(async)]
pub fn set_project_active(id: String, active: bool) -> Result<Value, String> {
    let mut store = read_store();
    let proj = store["projects"]
        .as_array_mut()
        .ok_or("corrupt store")?
        .iter_mut()
        .find(|p| p["id"].as_str() == Some(id.as_str()))
        .ok_or("Project not found")?;
    proj["active"] = json!(active);
    write_store(&store)?;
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

/// Manual "check for file changes now" — the capture path and the background
/// scan loop do it on their own. Scans one project's folders, or every watched
/// folder when `id` names no project.
#[tauri::command(async)]
pub fn scan_project(id: String) -> Result<Value, String> {
    let store = read_store();
    let conn = crate::db::open()?;
    let folders = match crate::store::project_folders(&store, &id) {
        f if !f.is_empty() => f,
        _ => watched_folders(&store),
    };
    if folders.is_empty() {
        return Err("No project folders to scan — add a folder to a project first.".into());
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
    Ok(crate::track::changes_for_prompt(&crate::db::open()?, id))
}

/// Revert one prompt's file changes; returns {reverted: [...], skipped: [...]}
/// where skipped files were modified again since (left untouched).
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
    let folder = folder
        .or_else(|| project_path(&read_store(), &project_id))
        .ok_or("No folder known for this prompt")?;
    crate::track::revert_prompt(&conn, &folder, prompt_id)
}

// -- git (see git.rs) --
//
// Prompt changes and repository changes are deliberately separate commands:
// `get_changes` is "what this prompt did", `git_project` is "what is
// uncommitted in this project right now". Neither is a subset of the other.

/// Repository state of every folder a project watches, plus the totals the
/// project header shows. Folders that aren't repositories are reported as
/// `isRepo: false` rather than dropped — the UI says so.
#[tauri::command(async)]
pub fn git_project(project_id: String) -> Value {
    let folders = crate::store::project_folders(&read_store(), &project_id);
    let repos: Vec<Value> = folders.iter().map(|f| crate::git::info(f)).collect();
    let sum = |k: &str| -> i64 { repos.iter().filter_map(|r| r[k].as_i64()).sum() };
    json!({
        "repos": repos,
        "repoCount": repos.iter().filter(|r| r["isRepo"] == true).count(),
        // aggregate working-tree changes across every folder of this project
        "changed": sum("changed"),
        "staged": sum("staged"),
        "untracked": sum("untracked"),
        "ahead": sum("ahead"),
        "behind": sum("behind"),
    })
}

/// One folder's repository state (branch, ahead/behind, changed files).
#[tauri::command(async)]
pub fn git_info(folder: String) -> Value {
    crate::git::info(&folder)
}

/// Commit history for a folder, newest first.
#[tauri::command(async)]
pub fn git_log(folder: String, limit: Option<usize>) -> Result<Vec<Value>, String> {
    crate::git::log(&folder, limit.unwrap_or(50))
}

/// Local + remote branches, the current one, and the default branch new
/// feature branches should be cut from.
#[tauri::command(async)]
pub fn git_branches(folder: String) -> Result<Value, String> {
    crate::git::branches(&folder)
}

/// Committed vs on-disk content of one working-tree file, for the diff view.
#[tauri::command(async)]
pub fn git_file_diff(folder: String, path: String) -> Result<Value, String> {
    crate::git::file_diff(&folder, &path)
}

/// Write operations: branch, checkout, commit, pull, push, fetch, discard.
/// All user-initiated from the repository panel.
#[tauri::command(async)]
pub fn git_action(
    folder: String,
    action: String,
    name: Option<String>,
    from: Option<String>,
    message: Option<String>,
    paths: Option<Vec<String>>,
) -> Result<Value, String> {
    let paths = paths.unwrap_or_default();
    crate::git::action(
        &folder,
        &action,
        name.as_deref(),
        from.as_deref(),
        message.as_deref(),
        &paths,
    )
}

/// Whether GitHub is connected (Settings). Never returns the token itself.
#[tauri::command(async)]
pub fn github_status() -> Value {
    crate::github::status()
}

/// Save a personal access token after verifying it with the GitHub API.
#[tauri::command(async)]
pub fn github_connect(token: String) -> Result<Value, String> {
    crate::github::connect(&token, "token")
}

#[tauri::command(async)]
pub fn github_disconnect() -> Result<Value, String> {
    crate::github::disconnect()
}

/// Start the browser sign-in: returns the code to show and the URL to open.
#[tauri::command(async)]
pub fn github_device_authorize(client_id: Option<String>) -> Result<Value, String> {
    crate::github::device_authorize(client_id.as_deref())
}

/// Poll until the user approves in the browser (`pending` until then).
#[tauri::command(async)]
pub fn github_device_poll(client_id: Option<String>, device_code: String) -> Result<Value, String> {
    crate::github::device_poll(client_id.as_deref(), &device_code)
}

/// Open a URL in the user's default browser. Used by the GitHub sign-in flow.
#[tauri::command(async)]
pub fn open_url(url: String) -> Result<(), String> {
    // ponytail: the OS opener instead of a plugin — three lines, no dependency
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Only http(s) links can be opened".into());
    }
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(&url);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", "", &url]);
        c
    };
    #[cfg(target_os = "linux")]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(&url);
        c
    };
    cmd.status()
        .map_err(|e| format!("Couldn't open the browser: {e}"))?;
    Ok(())
}

// -- Claude CLI setup (see acp.rs) --

/// What the Settings page shows: what is installed, what is bound, and what
/// would run. Cheap enough to call on every render — one `claude --version`.
#[tauri::command(async)]
pub fn acp_status() -> Value {
    crate::acp::detect_fresh()
}

/// Bind the Claude CLI to the app: run the ACP handshake against `command`
/// (or whatever discovery finds), and persist it only if the agent answered.
///
/// Persisting the *validated* command is what lets later runs skip setup —
/// `acp_status().bound` stays true until the user changes or clears it, and the
/// commit path reads the same stored command without probing anything.
#[tauri::command(async)]
pub fn acp_bind(agent: Option<String>, command: Option<String>) -> Result<Value, String> {
    let binding = crate::acp::check(agent.as_deref(), command.as_deref())?;
    let mut store = read_store();
    store["settings"]["agent"] = binding;
    // the pre-multi-agent key, so a stale one can't win on the next read
    if let Some(s) = store["settings"].as_object_mut() {
        s.remove("claude");
    }
    write_store(&store)?;
    Ok(crate::acp::detect_fresh())
}

/// Disconnect: forget the binding, and with it the commit path's only way to
/// reach Claude. Generating a commit message falls back to the local
/// prompt-based suggestion until the user connects again.
#[tauri::command(async)]
pub fn acp_unbind() -> Result<Value, String> {
    let mut store = read_store();
    if let Some(s) = store["settings"].as_object_mut() {
        s.remove("agent");
        s.remove("claude");
    }
    write_store(&store)?;
    Ok(crate::acp::detect_fresh())
}

/// Suggest a commit message for the files about to be committed.
///
/// The diff is the source of truth, so the first attempt hands it to the user's
/// own Claude CLI over ACP (see acp.rs) — staged and unstaged changes together,
/// plus files git has never seen. That works on a project added a minute ago
/// with a working tree full of changes, which the prompt-based path below
/// cannot: it has no captured prompts to draw on yet.
///
/// If the agent isn't installed, isn't signed in, or fails, this falls back to
/// the prompts whose recorded changes touched these files (see track.rs) rather
/// than leaving the button dead. `source` says which one answered.
#[tauri::command(async)]
pub fn suggest_commit(folder: String, paths: Vec<String>) -> Result<Value, String> {
    let from_agent = crate::git::diff(&folder, &paths)
        .and_then(|diff| crate::acp::commit_message(&folder, &diff));
    let err = match from_agent {
        Ok((summary, description)) if !summary.is_empty() => {
            return Ok(json!({
                "summary": summary,
                "description": description,
                "source": "agent",
                "prompts": 0,
            }))
        }
        Ok(_) => "The agent returned no summary.".to_string(),
        Err(e) => e,
    };
    let mut fallback = suggest_from_prompts(&folder, &paths)?;
    fallback["source"] = json!("prompts");
    fallback["error"] = json!(err);
    Ok(fallback)
}

/// The pre-agent suggestion: the newest prompt that touched these files becomes
/// the summary, the rest become the description. Local, deterministic, offline.
fn suggest_from_prompts(folder: &str, paths: &[String]) -> Result<Value, String> {
    let (folder, paths) = (folder.to_string(), paths.to_vec());
    let conn = crate::db::open()?;
    // git paths are repo-root-relative; the changes index is folder-relative
    let prefix = crate::git::info(&folder)["prefix"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let rels: Vec<String> = paths
        .iter()
        .map(|p| p.strip_prefix(&prefix).unwrap_or(p).to_string())
        .collect();
    let mut texts: Vec<String> = vec![];
    let mut st = conn
        .prepare(
            "SELECT DISTINCT p.text FROM prompts p
             JOIN changes c ON c.prompt_id = p.id
             WHERE c.folder = ?1 AND c.path = ?2
             ORDER BY p.at DESC, p.id DESC LIMIT 5",
        )
        .map_err(|e| e.to_string())?;
    for rel in &rels {
        let rows = st
            .query_map(rusqlite::params![folder, rel], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        for t in rows.flatten() {
            if !texts.contains(&t) {
                texts.push(t);
            }
        }
    }
    // one line, git-subject length; the full prompts go in the body
    let subject = |t: &str| -> String {
        let line = t
            .lines()
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if line.chars().count() <= 72 {
            line
        } else {
            let cut: String = line.chars().take(69).collect();
            format!("{}…", cut.trim_end())
        }
    };
    let summary = match texts.first() {
        Some(t) => subject(t),
        None if paths.len() == 1 => format!("Update {}", paths[0]),
        None => format!("Update {} files", paths.len()),
    };
    let description = if texts.len() > 1 {
        texts
            .iter()
            .map(|t| format!("- {}", subject(t)))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        String::new()
    };
    Ok(json!({
        "summary": summary,
        "description": description,
        "prompts": texts.len(),
    }))
}

// -- per-project context (see context.rs) --

/// Custom instructions and the context / index on/off switches. Each field is
/// optional so the UI can save any one alone.
#[tauri::command]
pub fn set_project_context(
    id: String,
    instructions: Option<String>,
    enabled: Option<bool>,
    index_on: Option<bool>,
) -> Result<Value, String> {
    let mut store = read_store();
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
    write_store(&store)?;
    Ok(get_store())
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

/// Add file/folder roots to the project index, then rebuild (prompts + paths).
/// Runs fully in the background — returns immediately; progress via `context-index` events.
#[tauri::command]
pub fn add_context_files(
    app: tauri::AppHandle,
    project_id: String,
    paths: Vec<String>,
) -> Result<Value, String> {
    start_index_job(app, project_id, IndexAction::Add(paths))
}

/// Remove user path roots. `clear: true` wipes instantly; otherwise rebuilds
/// in the background.
#[tauri::command]
pub fn remove_context_files(
    app: tauri::AppHandle,
    project_id: String,
    paths: Vec<String>,
    clear: Option<bool>,
) -> Result<Value, String> {
    if clear == Some(true) {
        let n = crate::context::clear(&crate::db::open()?, &project_id)?;
        return Ok(json!({ "cleared": n, "started": false }));
    }
    start_index_job(app, project_id, IndexAction::Remove(paths))
}

/// Rebuild the index in the background. Progress via `context-index` events.
#[tauri::command]
pub fn sync_context(app: tauri::AppHandle, project_id: String) -> Result<Value, String> {
    start_index_job(app, project_id, IndexAction::Sync)
}

/// The project's context as markdown (MCP / legacy).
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

static INDEXING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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
            // hard cap UI traffic — Channel floods were freezing the webview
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
                    if let Some(w) = crate::context::refresh_context_file_if_present(&project_id) {
                        out["contextFile"] = w;
                    }
                    Ok(out)
                }
                IndexAction::Add(paths) => {
                    crate::context::add_paths(&crate::db::open()?, &project_id, &paths, Some(&mut send))
                }
                IndexAction::Remove(paths) => {
                    crate::context::remove_paths(
                        &crate::db::open()?,
                        &project_id,
                        &paths,
                        Some(&mut send),
                    )
                }
            }
        })();

        INDEXING.store(false, Ordering::SeqCst);

        if result.is_ok() {
            if let Ok(conn) = crate::db::open() {
                crate::embed::embed_missing(&conn, &project_id);
            }
        }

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

/// Patch settings: every field is optional and anything omitted keeps its
/// stored value.
///
/// This used to take `autostart: bool` / `background: bool` and rewrite the
/// whole `settings` object. Onboarding writes `settings.sources` without those
/// two keys, so the UI had nothing to send for them and the whole call failed
/// to deserialize — both App-behavior checkboxes silently did nothing.
#[tauri::command(async)]
pub fn set_settings(
    app: tauri::AppHandle,
    autostart: Option<bool>,
    background: Option<bool>,
    sources: Option<HashMap<String, bool>>,
    engines: Option<HashMap<String, bool>>,
) -> Result<Value, String> {
    let store = patch_settings(autostart, background, sources, engines)?;
    let autostart = store["settings"]["autostart"].as_bool().unwrap_or(false);
    use tauri_plugin_autostart::ManagerExt;
    let launcher = app.autolaunch();
    // The preference is already saved; a launcher failure must not read as
    // "nothing happened", so it reports itself with the store still written.
    if autostart {
        launcher
            .enable()
            .map_err(|e| format!("Saved, but registering the login item failed: {e}"))?;
    } else {
        let _ = launcher.disable(); // fine if it was never registered
    }
    Ok(store)
}

/// Merge a settings patch into the stored settings and persist it.
fn patch_settings(
    autostart: Option<bool>,
    background: Option<bool>,
    sources: Option<HashMap<String, bool>>,
    engines: Option<HashMap<String, bool>>,
) -> Result<Value, String> {
    let mut store = read_store();
    store["settings"] = merge_settings(&store["settings"], autostart, background, sources, engines);
    write_store(&store)?;
    Ok(store)
}

/// The merge itself, kept pure so it can be tested without touching disk.
/// Defaults match what the rest of the app assumes when a key is absent:
/// autostart off, background on.
fn merge_settings(
    current: &Value,
    autostart: Option<bool>,
    background: Option<bool>,
    sources: Option<HashMap<String, bool>>,
    engines: Option<HashMap<String, bool>>,
) -> Value {
    let map = |patch: Option<HashMap<String, bool>>, key: &str| match patch {
        Some(m) => json!(m),
        // untouched toggles survive a patch that only carries the other group
        None if current[key].is_object() => current[key].clone(),
        None => json!({}),
    };
    let mut out = json!({
        "autostart": autostart.unwrap_or_else(|| current["autostart"].as_bool().unwrap_or(false)),
        "background": background
            .unwrap_or_else(|| current["background"].as_bool().unwrap_or(true)),
        // per-IDE capture toggles; a missing key means "on"
        "sources": map(sources, "sources"),
        // capture-engine toggles:
        //   disk / ax — missing key means on
        //   mcp — missing key means off (opt-in)
        "engines": map(engines, "engines")
    });
    // This rebuilds the settings object from scratch, so anything it doesn't
    // name is dropped — and the Claude binding is written by acp_bind, not by
    // any of these toggles. Ticking "Run on boot" must not un-bind the CLI.
    for key in ["agent", "claude"] {
        if current[key].is_object() {
            out[key] = current[key].clone();
        }
    }
    out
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

/// Which supported IDEs look installed on this machine — the onboarding
/// signal. Home-dir traces (an IDE that has ever run leaves them) plus the
/// obvious install locations per OS.
#[tauri::command(async)]
pub fn detect_ides() -> Value {
    let home = crate::paths::home_dir();
    let app = |p: &str| std::path::Path::new(p).exists();
    let win = |rel: &str| {
        std::env::var("LOCALAPPDATA")
            .map(|l| std::path::Path::new(&l).join(rel).exists())
            .unwrap_or(false)
    };
    json!({
        "claude": home.join(".claude").is_dir() || app("/Applications/Claude.app"),
        "cursor": home.join(".cursor").is_dir()
            || app("/Applications/Cursor.app")
            || win("Programs/cursor"),
        "antigravity": home.join(".gemini").join("antigravity").is_dir()
            || home.join(".antigravity").is_dir()
            || app("/Applications/Antigravity.app")
            || win("Programs/Antigravity"),
    })
}

/// Persist onboarding choices: which IDEs capture, and that onboarding ran.
/// `onboarded` lives at the store root, not in `settings` — `set_settings`
/// rewrites the whole settings object and would silently drop it.
#[tauri::command(async)]
pub fn complete_onboarding(sources: HashMap<String, bool>) -> Result<Value, String> {
    let mut store = read_store();
    for (k, v) in sources {
        store["settings"]["sources"][k] = json!(v);
    }
    store["onboarded"] = json!(true);
    write_store(&store)?;
    Ok(store)
}

/// The local index (embedding) model for the Settings page.
#[tauri::command(async)]
pub fn models_status() -> Value {
    crate::embed::status()
}

/// Download the index model in the background; progress arrives as
/// `model-download` events. fastembed has no progress hook, so we poll the
/// growing `models/` folder size against the known ~45 MB total.
#[tauri::command(async)]
pub fn download_model(app: tauri::AppHandle, which: String) -> Result<Value, String> {
    if which != "index" {
        return Err("unknown model".into());
    }
    std::thread::spawn(move || {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        use tauri::Emitter;

        let total = crate::embed::DOWNLOAD_BYTES;
        let _ = app.emit(
            "model-download",
            json!({ "which": "index", "phase": "downloading", "done": 0, "total": total }),
        );

        let stop = Arc::new(AtomicBool::new(false));
        let stop_c = stop.clone();
        let app_c = app.clone();
        std::thread::spawn(move || {
            while !stop_c.load(Ordering::Relaxed) {
                let done = crate::embed::models_dir_bytes().min(total);
                let _ = app_c.emit(
                    "model-download",
                    json!({
                        "which": "index",
                        "phase": "downloading",
                        "done": done,
                        "total": total,
                    }),
                );
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        });

        let ok = crate::embed::ensure_downloaded();
        stop.store(true, Ordering::Relaxed);
        let _ = app.emit(
            "model-download",
            json!({
                "which": "index",
                "phase": if ok { "done" } else { "error" },
                "done": if ok { total } else { crate::embed::models_dir_bytes().min(total) },
                "total": total,
                "error": if ok {
                    Value::Null
                } else {
                    json!("Download failed — check your connection and the log.")
                }
            }),
        );
    });
    Ok(json!({ "started": true }))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape onboarding leaves behind: capture sources, and neither
    /// App-behavior key. This is what the Settings checkboxes actually meet.
    fn onboarded() -> Value {
        json!({ "sources": { "claude": true, "cursor": true } })
    }

    /// A patch carries one toggle and must not disturb anything else.
    #[test]
    fn patch_keeps_untouched_settings() {
        let s = merge_settings(&onboarded(), None, Some(false), None, None);
        assert_eq!(s["background"], false, "the toggled key is applied");
        assert_eq!(s["autostart"], false, "absent autostart falls back to off");
        assert_eq!(s["sources"]["cursor"], true, "capture sources survive");

        // now flip autostart on the result: background must stay off
        let s = merge_settings(&s, Some(true), None, None, None);
        assert_eq!(s["autostart"], true);
        assert_eq!(s["background"], false, "the other checkbox is not reset");
        assert_eq!(s["sources"]["claude"], true);

        // an engines-only patch leaves both checkboxes and sources alone
        let s = merge_settings(
            &s,
            None,
            None,
            None,
            Some(HashMap::from([("mcp".to_string(), true)])),
        );
        assert_eq!(s["engines"]["mcp"], true);
        assert_eq!(s["autostart"], true);
        assert_eq!(s["background"], false);
        assert_eq!(s["sources"]["cursor"], true);
    }

    /// The Claude binding is written by `acp_bind`, and every checkbox on the
    /// Settings page rewrites this same object. If it didn't survive, ticking
    /// "Run on boot" would silently send the user back through setup.
    #[test]
    fn a_toggle_does_not_unbind_the_claude_cli() {
        let mut bound = onboarded();
        bound["agent"] = json!({ "command": "claude-agent-acp", "agentId": "claude" });
        let s = merge_settings(&bound, Some(true), None, None, None);
        assert_eq!(s["agent"]["command"], "claude-agent-acp");
        // and a store that never connected anything gains no empty binding
        assert!(merge_settings(&onboarded(), None, None, None, None)["agent"].is_null());
    }

    /// Defaults for a store that has no settings at all (first run).
    #[test]
    fn defaults_match_the_rest_of_the_app() {
        let s = merge_settings(&Value::Null, None, None, None, None);
        assert_eq!(s["autostart"], false);
        assert_eq!(
            s["background"], true,
            "closing the window keeps capture running"
        );
    }

    /// The regression itself: the command used to take `autostart: bool` /
    /// `background: bool`, so a UI patch that omitted one (it had nothing to
    /// send — the key wasn't in the store) failed to deserialize and the
    /// checkbox silently did nothing. Every payload the UI sends must parse.
    #[test]
    fn partial_payloads_deserialize() {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Args {
            autostart: Option<bool>,
            background: Option<bool>,
            sources: Option<HashMap<String, bool>>,
            engines: Option<HashMap<String, bool>>,
        }
        for payload in [
            json!({ "autostart": true }),
            json!({ "background": false }),
            json!({ "sources": { "cursor": false } }),
            json!({ "engines": { "mcp": true } }),
            json!({}),
        ] {
            let args: Args = serde_json::from_value(payload.clone())
                .unwrap_or_else(|e| panic!("{payload} should parse: {e}"));
            // and the merge of that payload never drops a key
            let s = merge_settings(
                &onboarded(),
                args.autostart,
                args.background,
                args.sources,
                args.engines,
            );
            assert!(s["autostart"].is_boolean() && s["background"].is_boolean());
        }
    }
}

//! Shared JSON store (`~/.openprompt/store.json`) for projects and settings.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::paths::app_data_dir;

pub fn store_path() -> PathBuf {
    app_data_dir().join("store.json")
}

/// A counter that makes two writes in one process pick different temp names.
fn tmp_seq() -> u64 {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

pub fn read_store() -> Value {
    std::fs::read_to_string(store_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({ "projects": [] }))
}

/// How long a polling loop may go on trusting the last `settings.engines` read.
const ENGINES_TTL: std::time::Duration = std::time::Duration::from_secs(1);

/// `settings.engines.<engine>` - on unless it is set to `false`.
///
/// Read from disk at most once a second. The draft watchers and the transcript
/// reconcile loop ask several times a second between them, and each ask was a
/// full read and parse of the store; a toggle in Settings still lands within
/// the second.
pub fn engine_on(engine: &str) -> bool {
    static ENGINES: std::sync::Mutex<Option<(std::time::Instant, Value)>> =
        std::sync::Mutex::new(None);
    let mut cached = ENGINES.lock().unwrap_or_else(|e| e.into_inner());
    let engines = match cached.as_ref() {
        Some((at, v)) if at.elapsed() < ENGINES_TTL => v,
        _ => {
            let fresh = read_store()["settings"]["engines"].clone();
            &cached.insert((std::time::Instant::now(), fresh)).1
        }
    };
    engines[engine].as_bool() != Some(false)
}

/// Serializes every store mutation in this process.
static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The store to change and write back. [`read_store`] answers an empty store
/// for a file it cannot read, which is right for showing one and wrong here:
/// written back, it would replace every project and skill. A file that is not
/// there is a first run. One that cannot be read is an error. One that is not
/// JSON is moved aside, so nothing in it is lost, and a new store is started.
fn read_for_update() -> Result<Value, String> {
    read_for_update_at(&store_path())
}

fn read_for_update_at(path: &std::path::Path) -> Result<Value, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(json!({ "projects": [] }));
        }
        Err(e) => return Err(format!("Couldn't read {}: {e}", path.display())),
    };
    match serde_json::from_str(&text) {
        Ok(store) => Ok(store),
        Err(why) => {
            let aside = path.with_extension(format!("json.corrupt-{}", now_ms() / 1000));
            std::fs::rename(path, &aside).map_err(|e| {
                format!(
                    "{} is not JSON ({why}) and couldn't be moved aside: {e}",
                    path.display()
                )
            })?;
            crate::paths::log_line(&format!(
                "store.json was not JSON ({why}); kept as {}",
                aside.display()
            ));
            Ok(json!({ "projects": [] }))
        }
    }
}

/// Read, mutate, and write the store under [`WRITE_LOCK`].
pub fn update<T>(f: impl FnOnce(&mut Value) -> Result<T, String>) -> Result<T, String> {
    // Poisoned lock: disk is still whole (atomic rename); recover, don't stall.
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut store = read_for_update()?;
    let out = f(&mut store)?;
    write_locked(&store)?;
    Ok(out)
}

pub fn write_store(v: &Value) -> Result<(), String> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    write_locked(v)
}

/// The write itself. Callers hold [`WRITE_LOCK`].
fn write_locked(v: &Value) -> Result<(), String> {
    let p = store_path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let body = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    // Unique temp + rename: a crash never truncates, writes never share a tmp.
    let tmp = p.with_extension(format!("json.tmp.{}.{}", std::process::id(), tmp_seq()));
    std::fs::write(&tmp, &body).map_err(|e| e.to_string())?;
    let out = std::fs::rename(&tmp, &p).map_err(|e| e.to_string());
    // A failed rename leaves the temp file behind; it is ours, so clean it up.
    if out.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    out
}

/// The store says in so many words that there are no projects: the file is
/// there, parses, and its list is empty. Not the same as a store that could
/// not be read, which [`read_store`] also turns into no projects.
pub fn has_no_projects() -> bool {
    std::fs::read_to_string(store_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .is_some_and(|v| v["projects"].as_array().is_some_and(|a| a.is_empty()))
}

/// The project is in the store. `is_active` and `paused_flag` read a missing
/// project as active, so anything acting on a project id it held on to (a
/// dirty mark, a queued job) asks this first.
pub fn project_exists(store: &Value, project_id: &str) -> bool {
    store["projects"]
        .as_array()
        .is_some_and(|a| a.iter().any(|p| p["id"].as_str() == Some(project_id)))
}

/// Every folder a project watches.
pub fn project_folders(store: &Value, project_id: &str) -> Vec<String> {
    let Some(p) = store["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(project_id)))
    else {
        return vec![];
    };
    if let Some(list) = p["folders"].as_array() {
        return list
            .iter()
            .filter_map(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            // Read through `plain` as well as writing through it, so a folder
            // added before this was fixed starts matching without a migration.
            .map(crate::paths::plain)
            .collect();
    }
    p["path"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| vec![s.to_string()])
        .unwrap_or_default()
}

/// The project's first folder - where a single-location answer is needed.
pub fn project_path(store: &Value, project_id: &str) -> Option<String> {
    project_folders(store, project_id).into_iter().next()
}

/// Project whose watched folder is `folder` or a parent of it (longest match).
///
/// Spelling is [`crate::paths::is_within`]'s business: an IDE's `c:/Users/x/app`
/// and the picker's `C:\Users\x\app` are one folder, and so are a Mac's
/// `~/desktop/app` and `~/Desktop/App`.
pub fn project_for_folder(store: &Value, folder: &str) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for p in store["projects"].as_array()?.iter() {
        let Some(id) = p["id"].as_str() else { continue };
        for f in project_folders(store, id) {
            let depth = crate::paths::folder_key(&f).len();
            if crate::paths::is_within(&f, folder) && best.as_ref().is_none_or(|(n, _)| depth > *n)
            {
                best = Some((depth, id.to_string()));
            }
        }
    }
    best.map(|(_, id)| id)
}

/// `folder` as the project was added - when it is a watched folder written
/// another way. Transcripts spell a workspace as the IDE saw it (`c:/…` from
/// a VS Code URI, `C:\…` from Claude's cwd, a shell's `~/desktop/app`); the
/// prompt, baseline and change rows are keyed by the one spelling the project
/// has, or the same folder becomes several and its history splits.
pub fn watched_spelling(store: &Value, folder: &str) -> String {
    let key = crate::paths::path_key(folder);
    all_project_folders(store)
        .into_iter()
        .find(|f| crate::paths::path_key(f) == key)
        .unwrap_or_else(|| folder.to_string())
}

/// True if this project is monitored (not paused).
pub fn is_active(store: &Value, project_id: &str) -> bool {
    paused_flag(store, project_id)
}

/// The pause toggle: false while the project is paused.
pub fn paused_flag(store: &Value, project_id: &str) -> bool {
    store["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(project_id)))
        .and_then(|p| p["active"].as_bool())
        .unwrap_or(true)
}

/// Every folder any project owns, **paused ones included** - the ownership set.
pub fn all_project_folders(store: &Value) -> Vec<String> {
    store["projects"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| p["id"].as_str())
                .flat_map(|id| project_folders(store, id))
                .collect()
        })
        .unwrap_or_default()
}

/// Every repository on the app's list: the ones added on their own (`repos`,
/// in the order they were added), then any project folder not among them. A
/// repository is worked in with git whether or not a project monitors it.
pub fn repo_list(store: &Value) -> Vec<String> {
    let mut out: Vec<String> = store["repos"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|f| f.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    for f in all_project_folders(store) {
        if !out.contains(&f) {
            out.push(f);
        }
    }
    out
}

/// Write the list down before a folder leaves its project, so the repository
/// stays on the list: leaving a project only stops the monitoring.
pub fn keep_repos(store: &mut Value) {
    store["repos"] = json!(repo_list(store));
}

/// Every (folder, project) pair currently being monitored.
pub fn all_watched_folders(store: &Value) -> Vec<(String, String)> {
    store["projects"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| p["id"].as_str())
                .filter(|id| paused_flag(store, id))
                .flat_map(|id| {
                    project_folders(store, id)
                        .into_iter()
                        .map(move |f| (f, id.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Capture one prompt. `dedupe_id` uniquely identifies a transcript line;
/// `sent_ms` is when the IDE says the user sent it, when the line says.
pub fn capture_prompt_deduped(
    text: &str,
    source: &str,
    dedupe_id: Option<&str>,
    folder: Option<&str>,
    sent_ms: Option<u64>,
) -> Result<&'static str, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok("dropped (empty)");
    }
    let store = read_store();
    if store["settings"]["sources"][source].as_bool() == Some(false) {
        return Ok("dropped (source off in Settings)");
    }

    // Routing: the workspace the prompt was typed in decides the project.
    let project = match folder {
        Some(f) => match project_for_folder(&store, f) {
            // a paused project is not monitored, so its prompts aren't captured
            Some(id) if !is_active(&store, &id) => return Ok("dropped (project paused)"),
            Some(id) => id,
            None => return Ok("dropped (folder not watched)"),
        },
        // No folder yet: a Claude started in `~`, a multi-root Cursor window.
        None => UNASSIGNED.to_string(),
    };

    let conn = crate::db::open()?;
    // Seal the previous turn without importing later hand edits.
    if project != UNASSIGNED {
        let _ = crate::track::close_open_source(&conn, &project, source);
    } else if let Some(f) = folder {
        let _ = crate::track::scan(&conn, f);
    }
    if crate::db::insert(&conn, &project, text, source, now_ms(), dedupe_id, folder)? {
        if project != UNASSIGNED {
            let id = conn.last_insert_rowid();
            // VS Code can append a request after its agent wrote files, and Cursor
            // logs a whole turn once it is over: theirs are the writes since sent.
            let _ = if source == "vscode" || source == "cursor" {
                crate::track::begin_prompt_late(&conn, &project, id, sent_ms)
            } else {
                crate::track::begin_prompt(&conn, &project, id)
            };
            crate::track::watch_turn(&project, source, id);
        }
        // Work log in the context file needs a refresh.
        crate::commands::mark_dirty(&project);
        Ok(if project == UNASSIGNED {
            "saved unassigned"
        } else {
            "saved"
        })
    } else {
        Ok("dropped (duplicate)")
    }
}

/// `project_id` for a prompt whose workspace isn't known yet.
pub const UNASSIGNED: &str = "";

/// Drop unassigned prompts older than the adoption window.
pub fn purge_unassigned(conn: &rusqlite::Connection) {
    let cutoff = now_ms().saturating_sub(30 * 60 * 1000) as i64;
    let _ = conn.execute(
        "DELETE FROM prompts WHERE project_id = ?1 AND at < ?2",
        rusqlite::params![UNASSIGNED, cutoff],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_store_that_is_not_json_is_kept_aside_not_written_over() {
        let dir = std::env::temp_dir().join(format!("op-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.json");

        // first run: no file, an empty store
        assert_eq!(
            read_for_update_at(&path).unwrap(),
            json!({ "projects": [] })
        );
        // a whole one is read as it is
        std::fs::write(&path, r#"{"projects":[{"id":"p"}]}"#).unwrap();
        assert_eq!(read_for_update_at(&path).unwrap()["projects"][0]["id"], "p");

        // cut short by a crash: started again, and the old text still on disk
        std::fs::write(&path, r#"{"projects":[{"id":"p""#).unwrap();
        assert_eq!(
            read_for_update_at(&path).unwrap(),
            json!({ "projects": [] })
        );
        assert!(!path.exists());
        let kept: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
            .collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(
            std::fs::read_to_string(kept[0].path()).unwrap(),
            r#"{"projects":[{"id":"p""#
        );

        // unreadable (a folder where the file should be) is an error, not empty
        std::fs::create_dir_all(&path).unwrap();
        assert!(read_for_update_at(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

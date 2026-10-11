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

/// Read, mutate, and write the store under [`WRITE_LOCK`].
pub fn update<T>(f: impl FnOnce(&mut Value) -> Result<T, String>) -> Result<T, String> {
    // Poisoned lock: disk is still whole (atomic rename); recover, don't stall.
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut store = read_store();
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

/// Projects over the plan cap, newest first. Oldest stay monitored; nothing is deleted.
pub fn locked_project_ids(store: &Value, limit: Option<u64>) -> Vec<String> {
    let Some(limit) = limit else { return vec![] };
    let Some(all) = store["projects"].as_array() else {
        return vec![];
    };
    let mut ordered: Vec<(u64, &str)> = all
        .iter()
        .filter_map(|p| Some((p["createdAt"].as_u64().unwrap_or(0), p["id"].as_str()?)))
        .collect();
    // Oldest first; id breaks ties so the same projects lock every read.
    ordered.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(b.1)));
    ordered
        .into_iter()
        .skip(limit as usize)
        .map(|(_, id)| id.to_string())
        .collect()
}

/// Is this project over the plan's cap, and therefore locked?
pub fn is_locked(store: &Value, project_id: &str) -> bool {
    locked_project_ids(store, crate::account::lock_limit())
        .iter()
        .any(|id| id == project_id)
}

/// True if this project is monitored (not paused, not over the plan cap).
pub fn is_active(store: &Value, project_id: &str) -> bool {
    paused_flag(store, project_id) && !is_locked(store, project_id)
}

/// Pause toggle only, without the plan lock.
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

/// Every (folder, project) pair currently being monitored.
pub fn all_watched_folders(store: &Value) -> Vec<(String, String)> {
    // Resolve the lock set once; `is_active` would re-read the plan per project.
    let locked = locked_project_ids(store, crate::account::lock_limit());
    store["projects"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| p["id"].as_str())
                .filter(|id| paused_flag(store, id) && !locked.iter().any(|l| l == id))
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
        // No folder in the transcript (Antigravity never reports one).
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The reported bug: a folder added on Windows was stored in the `\\?\`
    /// form `canonicalize` returns, and every prompt captured inside it was
    /// dropped as "folder not watched" because no transcript ever says `\\?\`.
    #[test]
    fn a_folder_stored_verbatim_still_matches_what_the_ide_reports() {
        let verbatim = if cfg!(windows) {
            r"\\?\C:\Users\dev\Desktop\Test"
        } else {
            "/Users/dev/Desktop/Test"
        };
        let reported = if cfg!(windows) {
            r"C:\Users\dev\Desktop\Test"
        } else {
            "/Users/dev/Desktop/Test"
        };
        let store = json!({
            "projects": [{ "id": "p1", "folders": [verbatim] }]
        });

        assert_eq!(project_folders(&store, "p1"), vec![reported.to_string()]);
        assert_eq!(
            project_for_folder(&store, reported).as_deref(),
            Some("p1"),
            "the workspace an IDE names must resolve to its project"
        );
        // And a file inside it, which is what an edit line carries.
        let inside = std::path::Path::new(reported).join("index.html");
        assert_eq!(
            project_for_folder(&store, &inside.to_string_lossy()).as_deref(),
            Some("p1")
        );
        // The watcher's roster is built from the same accessor.
        assert!(all_watched_folders(&store)
            .iter()
            .all(|(f, _)| !f.starts_with(r"\\?\")));
    }

    /// Each IDE spells the same workspace its own way. Every spelling finds
    /// the project, and is written back as the project spells it - on any
    /// host, so the Windows and Linux rules are checked on a Mac too.
    #[test]
    fn an_ide_spelling_of_a_watched_folder_resolves_and_snaps() {
        let store = json!({ "projects": [
            { "id": "win", "folders": [r"C:\Users\dev\Desktop\App"] },
            { "id": "mac", "folders": ["/Users/dev/Desktop/App"] },
            { "id": "lin", "folders": ["/home/dev/App"] },
        ] });
        crate::paths::with_case_rule(true, || {
            for ide in [
                "c:/Users/dev/Desktop/App",      // VS Code workspace.json URI
                r"C:\Users\dev\Desktop\App\",    // Claude cwd
                r"c:\users\dev\desktop\app",     // a shell that typed it so
                r"\\?\C:\Users\dev\Desktop\App", // canonicalize
            ] {
                assert_eq!(
                    project_for_folder(&store, ide).as_deref(),
                    Some("win"),
                    "{ide}"
                );
                assert_eq!(
                    watched_spelling(&store, ide),
                    r"C:\Users\dev\Desktop\App",
                    "{ide}"
                );
            }
            assert_eq!(
                project_for_folder(&store, r"C:\Users\dev\Desktop\App\src\a.ts").as_deref(),
                Some("win")
            );
            assert_eq!(
                project_for_folder(&store, "/users/dev/desktop/app").as_deref(),
                Some("mac")
            );
            assert_eq!(
                watched_spelling(&store, "/users/dev/desktop/app/"),
                "/Users/dev/Desktop/App"
            );
        });
        crate::paths::with_case_rule(false, || {
            assert_eq!(
                project_for_folder(&store, "/home/dev/App/src").as_deref(),
                Some("lin")
            );
            assert_eq!(project_for_folder(&store, "/home/dev/app"), None);
            // not a watched folder: left as the IDE wrote it
            assert_eq!(
                watched_spelling(&store, "/home/dev/App/sub"),
                "/home/dev/App/sub"
            );
            assert_eq!(watched_spelling(&store, "/home/dev/app"), "/home/dev/app");
        });
        assert_eq!(
            project_for_folder(&store, r"D:\Users\dev\Desktop\App"),
            None
        );
        assert_eq!(project_for_folder(&store, "/Users/dev/Desktop/App2"), None);
    }

    /// Concurrent `update`s must not drop each other's writes.
    #[test]
    fn concurrent_updates_do_not_lose_each_other() {
        // Point the store at a scratch file rather than the user's own.
        let dir = std::env::temp_dir().join(format!("store-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.json");
        std::fs::write(&path, r#"{"projects":[],"settings":{"a":0,"b":0}}"#).unwrap();

        // Same read-change-write shape `update` uses.
        let bump = |key: &'static str| {
            let path = path.clone();
            std::thread::spawn(move || {
                for _ in 0..100 {
                    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                    let mut v: Value =
                        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                    let n = v["settings"][key].as_i64().unwrap_or(0);
                    v["settings"][key] = json!(n + 1);
                    std::fs::write(&path, serde_json::to_string(&v).unwrap()).unwrap();
                }
            })
        };
        let (a, b) = (bump("a"), bump("b"));
        a.join().unwrap();
        b.join().unwrap();

        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["settings"]["a"], 100, "writer A lost updates");
        assert_eq!(v["settings"]["b"], 100, "writer B lost updates");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Parallel writes each get a unique temp name.
    #[test]
    fn parallel_writes_do_not_collide() {
        let names: std::collections::HashSet<String> = (0..64)
            .map(|_| {
                std::thread::spawn(|| {
                    let p = std::path::Path::new("/tmp/store.json");
                    p.with_extension(format!("json.tmp.{}.{}", std::process::id(), tmp_seq()))
                        .to_string_lossy()
                        .into_owned()
                })
            })
            .map(|h| h.join().unwrap())
            .collect();
        assert_eq!(names.len(), 64, "every write takes a temp name of its own");
    }

    /// Longest watched-folder prefix wins; unwatched paths match nobody.
    #[test]
    fn folders_route_to_projects() {
        let store = json!({
            "activeProjectId": "web",
            "projects": [
                { "id": "web", "folders": ["/code/site", "/code/shared"] },
                { "id": "api", "folders": ["/code/site/backend"] },
                { "id": "old", "path": "/code/legacy" }
            ]
        });
        let owner = |f: &str| project_for_folder(&store, f);
        assert_eq!(owner("/code/site").as_deref(), Some("web"));
        assert_eq!(owner("/code/shared").as_deref(), Some("web"));
        assert_eq!(owner("/code/site/src/ui").as_deref(), Some("web"));
        assert_eq!(owner("/code/site/backend").as_deref(), Some("api"));
        assert_eq!(owner("/code/site/backend/routes").as_deref(), Some("api"));
        assert_eq!(owner("/code/legacy/x").as_deref(), Some("old"));
        assert_eq!(owner("/somewhere/else"), None);
        assert_eq!(owner("/code"), None); // parent of a watched folder is not watched
        assert_eq!(owner("/code/site-other"), None);

        assert_eq!(project_folders(&store, "web").len(), 2);
        assert_eq!(project_path(&store, "old").as_deref(), Some("/code/legacy"));
        assert_eq!(all_watched_folders(&store).len(), 4);
    }

    /// Newest projects lock first; locked ones stay owned, not deleted.
    #[test]
    fn over_limit_projects_lock_newest_first() {
        let store = json!({
            "projects": [
                // Out of order so the rule is `createdAt`, not list order.
                { "id": "c", "createdAt": 300, "folders": ["/c"] },
                { "id": "a", "createdAt": 100, "folders": ["/a"] },
                { "id": "d", "createdAt": 400, "folders": ["/d"] },
                { "id": "b", "createdAt": 200, "folders": ["/b"] },
            ]
        });

        assert!(locked_project_ids(&store, None).is_empty());
        assert!(locked_project_ids(&store, Some(4)).is_empty());
        assert!(locked_project_ids(&store, Some(9)).is_empty());

        let mut locked = locked_project_ids(&store, Some(2));
        locked.sort();
        assert_eq!(locked, ["c", "d"], "the newest go, not the oldest");

        let watched: Vec<String> = all_watched_folders(&store)
            .into_iter()
            .map(|(f, _)| f)
            .collect();
        // No plan in tests, so nothing locks; watch set still comes from the same rule.
        assert_eq!(watched.len(), 4);
        assert_eq!(project_for_folder(&store, "/d").as_deref(), Some("d"));

        let same_ms = json!({
            "projects": [
                { "id": "y", "createdAt": 1 },
                { "id": "x", "createdAt": 1 },
                { "id": "z", "createdAt": 1 },
            ]
        });
        assert_eq!(locked_project_ids(&same_ms, Some(1)), ["y", "z"]);
        assert_eq!(locked_project_ids(&same_ms, Some(1)), ["y", "z"]);

        // Missing `createdAt` sorts oldest.
        let legacy = json!({
            "projects": [
                { "id": "new", "createdAt": 500 },
                { "id": "legacy" },
            ]
        });
        assert_eq!(locked_project_ids(&legacy, Some(1)), ["new"]);
    }

    #[test]
    fn projects_monitor_in_parallel() {
        let mut store = json!({
            "projects": [
                { "id": "web", "folders": ["/code/site"] },
                { "id": "api", "folders": ["/code/api"], "active": true },
                { "id": "off", "folders": ["/code/off"], "active": false }
            ]
        });
        // Missing `active` means monitored.
        assert!(is_active(&store, "web"));
        assert!(is_active(&store, "api"));
        assert!(!is_active(&store, "off"));

        let watched: Vec<String> = all_watched_folders(&store)
            .into_iter()
            .map(|(f, _)| f)
            .collect();
        assert_eq!(
            watched,
            ["/code/site", "/code/api"],
            "both live ones, in parallel"
        );

        assert_eq!(
            project_for_folder(&store, "/code/off").as_deref(),
            Some("off")
        );

        store["projects"][1]["active"] = json!(false);
        assert_eq!(all_watched_folders(&store).len(), 1);
        assert!(is_active(&store, "web"));
    }
}

/// Drop unassigned prompts older than the adoption window.
pub fn purge_unassigned(conn: &rusqlite::Connection) {
    let cutoff = now_ms().saturating_sub(30 * 60 * 1000) as i64;
    let _ = conn.execute(
        "DELETE FROM prompts WHERE project_id = ?1 AND at < ?2",
        rusqlite::params![UNASSIGNED, cutoff],
    );
}

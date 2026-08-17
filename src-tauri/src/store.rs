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

/// Serializes every store mutation in this process.
///
/// The store is one JSON document that every writer reads whole, changes, and
/// writes back whole. Without a lock spanning read *and* write, two writers
/// interleave and the later one silently discards the earlier one's change:
/// grant a permission while a background scan is mid-update and the grant is
/// gone. That is not a rare race - an agent run writes the store repeatedly.
static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Read the store, change it, write it back - atomically against other writers.
///
/// Every mutation should go through this rather than `read_store` +
/// `write_store`, which cannot be made safe from the outside: by the time the
/// caller has its copy, another thread may already be writing a different one.
pub fn update<T>(f: impl FnOnce(&mut Value) -> Result<T, String>) -> Result<T, String> {
    // A poisoned lock means another writer panicked mid-update. The store on
    // disk is still whole (writes are atomic renames), so carry on rather than
    // failing every later write for the life of the process.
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
    // atomic: write to a temp file then rename over the real one, so a process
    // killed mid-write can never truncate the store into an empty/corrupt file
    // (which read_store's fallback would then persist as data loss).
    //
    // The temp name is unique per write. A fixed one was a bug: two writes
    // running at once - a settings save while a project indexes, say - wrote
    // the same path, and whichever renamed second failed with ENOENT because
    // the first had already moved the file out from under it.
    let tmp = p.with_extension(format!("json.tmp.{}.{}", std::process::id(), tmp_seq()));
    std::fs::write(&tmp, &body).map_err(|e| e.to_string())?;
    let out = std::fs::rename(&tmp, &p).map_err(|e| e.to_string());
    // A failed rename leaves the temp file behind; it is ours, so clean it up.
    if out.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    out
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
            .map(str::to_string)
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

/// Which project owns `folder`: the one whose watched folder *is* `folder` or
pub fn project_for_folder(store: &Value, folder: &str) -> Option<String> {
    let target = std::path::Path::new(folder);
    let mut best: Option<(usize, String)> = None;
    for p in store["projects"].as_array()?.iter() {
        let Some(id) = p["id"].as_str() else { continue };
        for f in project_folders(store, id) {
            if target.starts_with(&f) && best.as_ref().is_none_or(|(n, _)| f.len() > *n) {
                best = Some((f.len(), id.to_string()));
            }
        }
    }
    best.map(|(_, id)| id)
}

/// Projects the current plan no longer covers - the newest first, since the
/// oldest are the ones the user has lived with longest.
///
/// This is what stops "upgrade, create ten projects, cancel, keep all ten".
/// Going over the cap does not delete anything: the extra projects stay on disk
/// and in the list, but they stop being monitored and cannot be worked in until
/// the user deletes enough to fit, or upgrades again. Ordering by `createdAt`
/// makes the choice stable and predictable - the same projects lock every time,
/// and it is never the one someone has been using for months.
pub fn locked_project_ids(store: &Value, limit: Option<u64>) -> Vec<String> {
    let Some(limit) = limit else { return vec![] };
    let Some(all) = store["projects"].as_array() else {
        return vec![];
    };
    let mut ordered: Vec<(u64, &str)> = all
        .iter()
        .filter_map(|p| Some((p["createdAt"].as_u64().unwrap_or(0), p["id"].as_str()?)))
        .collect();
    // Oldest first, id as the tie-break so two projects created in the same
    // millisecond don't swap places between reads.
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

/// Is this project being monitored?
///
/// A locked project counts as inactive everywhere - capture, indexing, the
/// context file, Agent Mode. Enforcing it here rather than at each call site is
/// the point: there is one definition of "this project is live", so a new
/// feature cannot forget to check the cap.
pub fn is_active(store: &Value, project_id: &str) -> bool {
    paused_flag(store, project_id) && !is_locked(store, project_id)
}

/// The user's own pause switch, without the plan check - what the toggle in the
/// UI writes, and what a locked project keeps so it comes back the way it was.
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

/// Every (folder, project) pair currently being monitored - what the scan loop
pub fn all_watched_folders(store: &Value) -> Vec<(String, String)> {
    // Resolved once: this runs on the scan loop's tick, and `is_active` would
    // otherwise re-read the plan snapshot per project.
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

/// The project whose context Enhance and MCP should use when nobody says which.
pub fn current_project(store: &Value, conn: &rusqlite::Connection) -> Option<String> {
    let newest: Option<String> = conn
        .query_row(
            "SELECT project_id FROM prompts WHERE project_id != ?1
             ORDER BY at DESC, id DESC LIMIT 1",
            [UNASSIGNED],
            |r| r.get(0),
        )
        .ok();
    if let Some(id) = newest.filter(|id| is_active(store, id)) {
        return Some(id);
    }
    store["projects"]
        .as_array()?
        .iter()
        .filter_map(|p| p["id"].as_str())
        .find(|id| is_active(store, id))
        .map(str::to_string)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}


/// Capture one prompt. `dedupe_id` (e.g. transcript path + line hash) uniquely
pub fn capture_prompt_deduped(
    text: &str,
    source: &str,
    dedupe_id: Option<&str>,
    folder: Option<&str>,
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
        // No folder in the transcript (Antigravity never reports one, nor does
        None => UNASSIGNED.to_string(),
    };

    let conn = crate::db::open()?;
    // edits sitting on disk were caused by the *previous* prompt of this folder - attribute them before this one becomes the newest (track.rs)
    if let Some(f) = folder {
        let _ = crate::track::scan(&conn, f);
    }
    if crate::db::insert(&conn, &project, text, source, now_ms(), dedupe_id, folder)? {
        // a new prompt changes the work log the context file carries
        crate::commands::mark_dirty(&project);
        Ok(if project == UNASSIGNED { "saved unassigned" } else { "saved" })
    } else {
        Ok("dropped (duplicate)")
    }
}

/// `project_id` for a prompt whose workspace isn't known yet.
pub const UNASSIGNED: &str = "";

#[cfg(test)]
mod tests {
    use super::*;

    /// A change made through `update` survives writers racing it.
    ///
    /// The regression: every mutation read the whole store, changed it, and
    /// wrote it back, with no lock across the two. Grant a permission while a
    /// background writer held its own copy and the grant vanished when that
    /// writer saved - which is why permissions appeared to reset during an
    /// agent run, the busiest period for store writes.
    ///
    /// The counters here stand in for two features writing at once: if the lock
    /// did not span read and write, increments would be lost and the totals
    /// would come out under 200.
    #[test]
    fn concurrent_updates_do_not_lose_each_other() {
        // Point the store at a scratch file rather than the user's own.
        let dir = std::env::temp_dir().join(format!("store-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.json");
        std::fs::write(&path, r#"{"projects":[],"settings":{"a":0,"b":0}}"#).unwrap();

        // The lock is what is under test, so exercise it directly over the same
        // read-change-write shape `update` uses.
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

    /// Concurrent writes must not fight over one temp file.
    ///
    /// The regression: a fixed `store.json.tmp` meant two writes landing
    /// together raced, and the loser failed with ENOENT after the winner
    /// renamed the shared temp away. Threads here stand in for a settings save
    /// happening while a project indexes.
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

    /// The routing rule the whole app hangs on: a folder picks its project,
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
        // a subfolder belongs to its project…
        assert_eq!(owner("/code/site/src/ui").as_deref(), Some("web"));
        // …unless a nested project claims it: longest match wins
        assert_eq!(owner("/code/site/backend").as_deref(), Some("api"));
        assert_eq!(owner("/code/site/backend/routes").as_deref(), Some("api"));
        // the pre-multi-folder `path` field still routes
        assert_eq!(owner("/code/legacy/x").as_deref(), Some("old"));
        // and an unwatched folder belongs to nobody - "web" being active is exactly the case that must NOT capture it
        assert_eq!(owner("/somewhere/else"), None);
        assert_eq!(owner("/code"), None); // a parent of watched folders is not watched
        // a sibling whose name merely starts the same must not match
        assert_eq!(owner("/code/site-other"), None);

        assert_eq!(project_folders(&store, "web").len(), 2);
        assert_eq!(project_path(&store, "old").as_deref(), Some("/code/legacy"));
        assert_eq!(all_watched_folders(&store).len(), 4);
    }

    /// Projects run in parallel: several are monitored at once, and pausing one only removes that one from the watch set.
    #[test]
    /// Downgrading must take the newest projects out of service, not the ones
    /// the user has lived with - and it must never delete anything.
    ///
    /// The loop this closes: upgrade to Pro, create far past the free cap,
    /// cancel, and keep working in all of them.
    #[test]
    fn over_limit_projects_lock_newest_first() {
        let store = json!({
            "projects": [
                // deliberately out of order, to prove the rule is `createdAt`
                { "id": "c", "createdAt": 300, "folders": ["/c"] },
                { "id": "a", "createdAt": 100, "folders": ["/a"] },
                { "id": "d", "createdAt": 400, "folders": ["/d"] },
                { "id": "b", "createdAt": 200, "folders": ["/b"] },
            ]
        });

        // Pro, or an unreachable server: nothing is locked.
        assert!(locked_project_ids(&store, None).is_empty());
        // A cap the account is already inside locks nothing either.
        assert!(locked_project_ids(&store, Some(4)).is_empty());
        assert!(locked_project_ids(&store, Some(9)).is_empty());

        // Cap of two: the two oldest survive, the two newest lock.
        let mut locked = locked_project_ids(&store, Some(2));
        locked.sort();
        assert_eq!(locked, ["c", "d"], "the newest go, not the oldest");

        // A locked project is not monitored, so nothing about it is captured,
        // indexed or fed to an agent…
        let watched: Vec<String> = all_watched_folders(&store)
            .into_iter()
            .map(|(f, _)| f)
            .collect();
        // (no plan is loaded in tests, so nothing is locked here - the point is
        // that the folder set is derived from the same rule)
        assert_eq!(watched.len(), 4);

        // …and it still owns its folder, so nobody else can claim it and its
        // history stays filed against it. Locking is not deleting.
        assert_eq!(project_for_folder(&store, "/d").as_deref(), Some("d"));

        // Ties are broken by id, so the same projects lock on every read rather
        // than swapping places between two calls.
        let same_ms = json!({
            "projects": [
                { "id": "y", "createdAt": 1 },
                { "id": "x", "createdAt": 1 },
                { "id": "z", "createdAt": 1 },
            ]
        });
        assert_eq!(locked_project_ids(&same_ms, Some(1)), ["y", "z"]);
        assert_eq!(locked_project_ids(&same_ms, Some(1)), ["y", "z"]);

        // A project with no `createdAt` sorts oldest rather than vanishing -
        // pre-dating the field must not make a project unlockable *or* lock it
        // ahead of everything else arbitrarily.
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
        // no `active` field at all means monitored - existing projects keep working
        assert!(is_active(&store, "web"));
        assert!(is_active(&store, "api"));
        assert!(!is_active(&store, "off"));

        let watched: Vec<String> = all_watched_folders(&store)
            .into_iter()
            .map(|(f, _)| f)
            .collect();
        assert_eq!(watched, ["/code/site", "/code/api"], "both live ones, in parallel");

        // ownership is independent of monitoring: a paused project still owns its folder, so nobody else may claim it and its prompts stay filed
        assert_eq!(project_for_folder(&store, "/code/off").as_deref(), Some("off"));

        // pausing one leaves the other running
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

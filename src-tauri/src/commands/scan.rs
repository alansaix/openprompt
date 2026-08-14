//! Background scan loop for watched folders (not a Tauri command).

use serde_json::Value;

use crate::store::read_store;

use super::{log_line, INDEXING};

/// Walk the recently used workspace folders for file changes, forever, on a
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
        sync_locked_indexes(&conn, &store);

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
            if let Err(e) = done {
                log_line(&format!("autosync {project} failed: {e}"));
            }
        }
    });
}

/// Projects whose index was dropped because the plan stopped covering them.
///
/// Remembered so the index can be rebuilt the moment they are covered again -
/// the whole reason dropping it is safe is that it is derived, and a project
/// that comes back must not come back empty.
// ponytail: in-memory, so a restart while a project is locked forgets it. The
// rebuild is then simply deferred to the next thing that marks it dirty (a
// prompt, a file change, an index edit). Persist alongside the store if that
// ever proves too lazy.
static PURGED: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Drop the index of every locked project, and restore the ones that came back.
fn sync_locked_indexes(conn: &rusqlite::Connection, store: &Value) {
    let locked = crate::store::locked_project_ids(store, crate::account::lock_limit());
    let Ok(mut purged) = PURGED.lock() else { return };

    for id in &locked {
        if purged.contains(id) {
            continue; // already dropped; nothing rebuilds it while it stays locked
        }
        match crate::context::purge_index(conn, id) {
            Ok(rows) => {
                if rows > 0 {
                    log_line(&format!("locked {id}: dropped {rows} indexed files"));
                }
                purged.insert(id.clone());
            }
            Err(e) => log_line(&format!("locked {id}: could not drop the index: {e}")),
        }
    }

    // Unlocked again - deleted, upgraded, or the cap was raised. Re-index from
    // the sources that were never touched.
    let restored: Vec<String> = purged
        .iter()
        .filter(|id| !locked.iter().any(|l| l == *id))
        .cloned()
        .collect();
    for id in restored {
        purged.remove(&id);
        log_line(&format!("unlocked {id}: re-indexing"));
        mark_dirty(&id);
    }
}

/// Projects whose index and context file no longer match reality.
// ponytail: a set of ids, not a queue of events - the work is "rebuild this project", which is idempotent and collapses naturally.
static DIRTY: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Mark a project for automatic re-index + context-file refresh. Cheap and non-blocking: the real work happens on the scan loop's next tick.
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

/// Drop baseline snapshots for folders no project owns any more.
fn gc_orphans(conn: &rusqlite::Connection, store: &Value) {
    let owned = crate::store::all_project_folders(store);
    // an empty store means "nothing configured yet", not "delete everything" -
    // refusing here keeps a transient unreadable store.json from wiping the DB
    if owned.is_empty() && !store["projects"].as_array().is_some_and(|a| a.is_empty()) {
        return;
    }
    let rows = crate::db::gc_baselines(conn, &owned);
    if rows == 0 {
        return;
    }
    log_line(&format!("gc: dropped {rows} orphaned baseline rows"));
    // ponytail: VACUUM only after a big collection - it rewrites the whole file
    // and needs room for a second copy, so it is not a per-tick operation.
    if rows > 1_000 {
        match conn.execute_batch("VACUUM") {
            Ok(()) => log_line("gc: vacuumed"),
            Err(e) => log_line(&format!("gc: vacuum failed: {e}")),
        }
    }
}

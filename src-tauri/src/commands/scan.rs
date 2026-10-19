//! Background scan loop for watched folders (not a Tauri command).

use serde_json::Value;

use crate::store::read_store;

use super::{log_line, INDEXING};

/// Walk watched folders for file changes, forever, on a background thread.
pub fn spawn_scan_loop() {
    std::thread::spawn(|| {
        wipe_without_projects();
        scan_forever();
    });
}

/// No project left, yet the database still holds rows or the free pages of
/// deleted ones: what a build that did not wipe on the last delete left
/// behind. Once at startup; a no-op when there is nothing to take.
fn wipe_without_projects() {
    if !crate::store::has_no_projects() {
        return;
    }
    let Ok(conn) = crate::db::open() else {
        return;
    };
    if !crate::db::has_leftovers(&conn) {
        return;
    }
    match crate::db::wipe_all(&conn) {
        Ok(rows) => log_line(&format!("no projects: wiped {rows} leftover rows")),
        Err(e) => log_line(&format!("no projects: wipe failed: {e}")),
    }
    let swept = crate::prompt_git::drop_orphans(&[]) + crate::agents::drop_orphan_sessions(&[]);
    if swept > 0 {
        log_line(&format!("no projects: swept {swept} orphaned folders"));
    }
}

fn scan_forever() -> ! {
    // Where each watched folder's repository stood on the last tick.
    let mut tips: std::collections::HashMap<String, Option<String>> = Default::default();
    loop {
        std::thread::sleep(std::time::Duration::from_secs(15));
        let store = read_store();
        let Ok(conn) = crate::db::open() else {
            continue;
        };
        let watched = crate::store::all_watched_folders(&store);
        let mut by_project: std::collections::BTreeMap<&str, Vec<String>> = Default::default();
        for (folder, project) in &watched {
            by_project.entry(project).or_default().push(folder.clone());
        }
        // A snapshot every tick, so a turn logged only once it is over (Cursor)
        // still has the tree from before it was sent. Unchanged = a stat walk.
        let ide_capture = crate::store::engine_on("disk") && crate::permissions::granted("ide");
        for (project, folders) in by_project.iter().filter(|_| ide_capture) {
            if let Err(e) = crate::prompt_git::commit_snapshot(project, folders) {
                log_line(&format!("mini-git tick {project}: {e}"));
            }
        }
        for (folder, project) in watched {
            // files moved in a watched folder → that project's index is stale
            if crate::track::scan_in_project(&conn, &folder, &project).unwrap_or(0) > 0 {
                mark_dirty(&project);
            }
            // A commit, checkout or reset, in the app or a terminal: the prompts
            // it carried count as committed on the website now.
            let tip = crate::git::tip(&folder);
            if tips.get(&folder).is_some_and(|was| *was != tip) {
                crate::usage_sync::changed();
            }
            tips.insert(folder, tip);
        }
        let _ = crate::track::seal_idle_prompts(&conn);
        crate::store::purge_unassigned(&conn);
        gc_orphans(&conn, &store);
        sync_locked_indexes(&conn, &store);

        // Rebuild stale indexes once per tick; rewrite the context file.
        for project in take_dirty() {
            // A project deleted after it was marked: re-indexing it would put
            // its chats and transcripts back under an id nothing owns.
            if !crate::store::project_exists(&read_store(), &project)
                || !crate::store::is_active(&store, &project)
            {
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
        // The index write just finished; hand the pages and the WAL back so
        // a long session does not keep the whole database mapped.
        crate::db::release_memory(&conn);
    }
}

/// Locked-project ids whose index was dropped, so they can be rebuilt on unlock.
// ponytail: in-memory, so a restart while a project is locked forgets it.
// Rebuild then waits for the next dirty mark.
static PURGED: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Drop the index of every locked project, and restore the ones that came back.
fn sync_locked_indexes(conn: &rusqlite::Connection, store: &Value) {
    let locked = crate::store::locked_project_ids(store, crate::account::lock_limit());
    let Ok(mut purged) = PURGED.lock() else {
        return;
    };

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

    // Unlocked again: re-index from sources that were never touched.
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
// ponytail: id set, not event queue — rebuild is idempotent and collapses.
static DIRTY: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Mark a project for re-index on the scan loop's next tick.
pub fn mark_dirty(project_id: &str) {
    if project_id.is_empty() {
        return; // unassigned prompts have no project to rebuild yet
    }
    if let Ok(mut d) = DIRTY.lock() {
        d.insert(project_id.to_string());
    }
}

/// A deleted project: no pending re-index, nothing to restore on unlock.
pub fn forget(project_id: &str) {
    if let Ok(mut d) = DIRTY.lock() {
        d.remove(project_id);
    }
    if let Ok(mut p) = PURGED.lock() {
        p.remove(project_id);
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
    // Empty store means unconfigured, not "delete everything".
    if owned.is_empty() && !store["projects"].as_array().is_some_and(|a| a.is_empty()) {
        return;
    }
    let rows = crate::db::gc_baselines(conn, &owned);
    if rows == 0 {
        return;
    }
    log_line(&format!("gc: dropped {rows} orphaned baseline rows"));
    // ponytail: VACUUM only after a big collection - it rewrites the whole file.
    if rows > 1_000 {
        match conn.execute_batch("VACUUM") {
            Ok(()) => log_line("gc: vacuumed"),
            Err(e) => log_line(&format!("gc: vacuum failed: {e}")),
        }
    }
}

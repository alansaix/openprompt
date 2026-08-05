//! The background scan loop: walk watched folders for file changes, then
//! rebuild whatever went stale.
//!
//! Split out of `commands.rs` because none of it is a Tauri command — it is the
//! app's own clock, and it must never share a thread with the UI.

use serde_json::Value;

use crate::store::read_store;

use super::{log_line, INDEXING};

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

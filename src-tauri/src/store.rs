//! The shared JSON store (`~/.openprompt/store.json`) for projects and
//! settings, plus the one capture path all engines
//! (capture transcripts, mcp, macOS enhance) append through. Prompt rows
//! themselves live in SQLite ([`crate::db`]).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::paths::app_data_dir;

pub fn store_path() -> PathBuf {
    app_data_dir().join("store.json")
}

pub fn read_store() -> Value {
    std::fs::read_to_string(store_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({ "projects": [] }))
}

pub fn write_store(v: &Value) -> Result<(), String> {
    let p = store_path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let body = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    // atomic: write to a temp file then rename over the real one, so a process
    // killed mid-write can never truncate the store into an empty/corrupt file
    // (which read_store's fallback would then persist as data loss).
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, &body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

/// Every folder a project watches. A project is defined by its folders now —
/// they decide which prompts and file changes belong to it. The old single
/// `path` field is still read so projects created before this keep working.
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

/// The project's first folder — where a single-location answer is needed.
pub fn project_path(store: &Value, project_id: &str) -> Option<String> {
    project_folders(store, project_id).into_iter().next()
}

/// Which project owns `folder`: the one whose watched folder *is* `folder` or
/// contains it. Longest match wins, so a project nested inside another one's
/// tree still claims its own subtree.
///
/// This is the routing rule for the whole app — a prompt typed in an IDE
/// belongs to the project that watches the workspace it was typed in, not to
/// whichever project happens to be active.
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

/// Is this project being monitored? Every project is active when created and
/// they all run in parallel — "active" is a per-project pause switch, not a
/// single selection. Missing means active, so existing projects keep working.
pub fn is_active(store: &Value, project_id: &str) -> bool {
    store["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(project_id)))
        .and_then(|p| p["active"].as_bool())
        .unwrap_or(true)
}

/// Every folder any project owns, **paused ones included** — the ownership set.
/// Distinct from [`all_watched_folders`], which is the monitoring set: garbage
/// collection must go by ownership, or pausing a project would throw away its
/// change baseline.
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

/// Every (folder, project) pair currently being monitored — what the scan loop
/// walks and what file edits are matched against. Paused projects are excluded:
/// that is exactly what pausing means.
pub fn all_watched_folders(store: &Value) -> Vec<(String, String)> {
    store["projects"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| p["id"].as_str())
                .filter(|id| is_active(store, id))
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
///
/// There is no single "active project" any more, so the useful answer is the
/// one the user was most recently working in: the active project that captured
/// the newest prompt. Falls back to the first active project (a brand-new one
/// has no prompts yet).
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
/// identifies one chat turn so parallel chats with the same wording are kept
/// while true double-delivery is dropped. `folder` is the IDE workspace the
/// prompt was typed in — it decides the project, and a folder no active project
/// owns means the prompt is not ours to keep.
///
/// `Ok` carries what actually happened. A dropped prompt is not an error, but
/// logging it as a bare "ok" once cost a whole debugging session spent hunting
/// a capture bug that was really the source toggled off in Settings.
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
    //
    // A folder we don't watch is *not* an error and must not fall back to the
    // active project — the whole point is that opening an unrelated repo in a
    // second IDE doesn't dump its prompts into whatever project happens to be
    // active. Those prompts belong to no project, so they aren't ours to keep.
    let project = match folder {
        Some(f) => match project_for_folder(&store, f) {
            // a paused project is not monitored, so its prompts aren't captured
            Some(id) if !is_active(&store, &id) => return Ok("dropped (project paused)"),
            Some(id) => id,
            None => return Ok("dropped (folder not watched)"),
        },
        // No folder in the transcript (Antigravity never reports one, nor does
        // MCP): park it unassigned. The first file edit reveals the workspace
        // and re-homes it (see track::prompt_for_edit); anything still
        // unassigned after that window is swept up by the scan loop.
        None => UNASSIGNED.to_string(),
    };

    let conn = crate::db::open()?;
    // edits sitting on disk were caused by the *previous* prompt of this
    // folder — attribute them before this one becomes the newest (track.rs)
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

/// `project_id` for a prompt whose workspace isn't known yet. Never shown in
/// the UI — it either gets re-homed by [`crate::track::prompt_for_edit`] or
/// swept away.
pub const UNASSIGNED: &str = "";

#[cfg(test)]
mod tests {
    use super::*;

    /// The routing rule the whole app hangs on: a folder picks its project,
    /// nesting resolves to the innermost, and an unwatched folder picks none —
    /// no matter which project is "active".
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
        // and an unwatched folder belongs to nobody — "web" being active is
        // exactly the case that must NOT capture it
        assert_eq!(owner("/somewhere/else"), None);
        assert_eq!(owner("/code"), None); // a parent of watched folders is not watched
        // a sibling whose name merely starts the same must not match
        assert_eq!(owner("/code/site-other"), None);

        assert_eq!(project_folders(&store, "web").len(), 2);
        assert_eq!(project_path(&store, "old").as_deref(), Some("/code/legacy"));
        assert_eq!(all_watched_folders(&store).len(), 4);
    }

    /// Projects run in parallel: several are monitored at once, and pausing one
    /// only removes that one from the watch set.
    #[test]
    fn projects_monitor_in_parallel() {
        let mut store = json!({
            "projects": [
                { "id": "web", "folders": ["/code/site"] },
                { "id": "api", "folders": ["/code/api"], "active": true },
                { "id": "off", "folders": ["/code/off"], "active": false }
            ]
        });
        // no `active` field at all means monitored — existing projects keep working
        assert!(is_active(&store, "web"));
        assert!(is_active(&store, "api"));
        assert!(!is_active(&store, "off"));

        let watched: Vec<String> = all_watched_folders(&store)
            .into_iter()
            .map(|(f, _)| f)
            .collect();
        assert_eq!(watched, ["/code/site", "/code/api"], "both live ones, in parallel");

        // ownership is independent of monitoring: a paused project still owns
        // its folder, so nobody else may claim it and its prompts stay filed
        assert_eq!(project_for_folder(&store, "/code/off").as_deref(), Some("off"));

        // pausing one leaves the other running
        store["projects"][1]["active"] = json!(false);
        assert_eq!(all_watched_folders(&store).len(), 1);
        assert!(is_active(&store, "web"));
    }
}

/// Drop unassigned prompts older than the adoption window. Without this a
/// folder-less source with no file edits (a question, a plain chat) would leave
/// a row behind forever.
pub fn purge_unassigned(conn: &rusqlite::Connection) {
    let cutoff = now_ms().saturating_sub(30 * 60 * 1000) as i64;
    let _ = conn.execute(
        "DELETE FROM prompts WHERE project_id = ?1 AND at < ?2",
        rusqlite::params![UNASSIGNED, cutoff],
    );
}

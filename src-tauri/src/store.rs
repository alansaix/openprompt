//! The shared JSON store (`~/.aipub-agent/store.json`) for projects /
//! settings / activeProjectId, plus the one capture path all engines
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

/// Every (folder, project) pair the app watches — what the scan loop walks.
pub fn all_watched_folders(store: &Value) -> Vec<(String, String)> {
    store["projects"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| p["id"].as_str())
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


/// Like [`capture_prompt`], but `dedupe_id` (e.g. transcript path + line hash)
/// uniquely identifies one chat turn so parallel chats with the same wording
/// are kept, while true double-delivery of the same event is dropped.
/// `folder` is the IDE workspace the prompt was typed in, when the transcript
/// reveals it; the active project's manually set path is the fallback.
pub fn capture_prompt_deduped(
    text: &str,
    source: &str,
    dedupe_id: Option<&str>,
    folder: Option<&str>,
) -> Result<(), String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(());
    }
    let store = read_store();
    if store["settings"]["sources"][source].as_bool() == Some(false) {
        return Ok(()); // this source is turned off
    }

    // Routing: the workspace the prompt was typed in decides the project.
    //
    // A folder we don't watch is *not* an error and must not fall back to the
    // active project — the whole point is that opening an unrelated repo in a
    // second IDE doesn't dump its prompts into whatever project happens to be
    // active. Those prompts belong to no project, so they aren't ours to keep.
    let project = match folder {
        Some(f) => match project_for_folder(&store, f) {
            Some(id) => id,
            None => return Ok(()), // not one of our projects — drop it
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
    crate::db::insert(&conn, &project, text, source, now_ms(), dedupe_id, folder)?;
    Ok(())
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

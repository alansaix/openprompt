//! Project index rows in store + SQLite; nothing walks the filesystem.

use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::path::Path;

use crate::store::{now_ms, read_store};

use super::walk::reindex;
use super::{err, MAX_FILE_BYTES};

/// `(instructions, enabled)` from the project object. Missing means context on.
pub fn settings(store: &Value, project_id: &str) -> (String, bool) {
    let Some(p) = store["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(project_id)))
    else {
        return (String::new(), true);
    };
    (
        p["instructions"].as_str().unwrap_or("").trim().to_string(),
        p["contextOn"].as_bool().unwrap_or(true),
    )
}

/// Whether indexed files feed Enhance. Default on.
pub fn index_on(store: &Value, project_id: &str) -> bool {
    store["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(project_id)))
        .and_then(|p| p["indexOn"].as_bool())
        .unwrap_or(true)
}

/// Whether the project's folders get the context file, and the pointers to it
/// in AGENTS.md, CLAUDE.md and a Cursor rule. The project's own choice wins;
/// without one, only when the IDEs have no OpenPrompt MCP server to ask, since
/// that serves the same context without touching the repo.
pub fn repo_files_on(store: &Value, project_id: &str) -> bool {
    store["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(project_id)))
        .and_then(|p| p["contextFileOn"].as_bool())
        .unwrap_or_else(|| !crate::mcp::install::enabled_in(store))
}

/// Readable UTF-8 file small enough for a prompt; Err is user-facing.
pub(super) fn read_text(p: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(p).map_err(|_| "not found".to_string())?;
    if meta.is_dir() {
        return Err("is a folder".into());
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!("larger than {} KB", MAX_FILE_BYTES / 1024));
    }
    let bytes = std::fs::read(p).map_err(err)?;
    String::from_utf8(bytes).map_err(|_| "not a text file".to_string())
}

pub fn upsert(conn: &Connection, project_id: &str, path: &str, text: &str) -> Result<(), String> {
    conn.execute(
        "INSERT OR REPLACE INTO context_files(project_id, path, content, at)
         VALUES (?1, ?2, ?3, ?4)",
        params![project_id, path, text, now_ms() as i64],
    )
    .map_err(err)?;
    // ~50-line chunks so ranking can hit the matching part of a big file.
    crate::db::replace_chunks(conn, project_id, path, text)
}

/// User-added index roots, stored on the project object.
pub fn user_paths(store: &Value, project_id: &str) -> Vec<String> {
    store["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(project_id)))
        .and_then(|p| p["indexPaths"].as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn write_user_paths(project_id: &str, paths: &[String]) -> Result<(), String> {
    crate::store::update(|store| {
        let proj = store["projects"]
            .as_array_mut()
            .ok_or("corrupt store")?
            .iter_mut()
            .find(|p| p["id"].as_str() == Some(project_id))
            .ok_or("Project not found")?;
        proj["indexPaths"] = json!(paths);
        Ok(())
    })
}

/// Absolute paths of prompt-attributed files still on disk (newest row per file
/// decides; undone changes are excluded).
pub(super) fn prompt_change_paths(conn: &Connection, project_id: &str) -> Vec<String> {
    crate::track::active_change_paths(conn, project_id)
}

pub(super) fn prompt_count(conn: &Connection, project_id: &str) -> usize {
    conn.query_row(
        "SELECT COUNT(*) FROM prompts WHERE project_id = ?1",
        [project_id],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0) as usize
}

pub fn prompt_path(id: i64) -> String {
    format!("openprompt://prompt/{id}")
}

pub fn note_path(id: i64) -> String {
    format!("openprompt://note/{id}")
}

pub fn chat_path(id: &str) -> String {
    format!("openprompt://chat/{id}")
}

fn count_where(conn: &Connection, sql: &str, project_id: &str) -> usize {
    conn.query_row(sql, [project_id], |r| r.get::<_, i64>(0))
        .unwrap_or(0) as usize
}

/// Saved prompt text, newest first, as virtual index files.
pub(super) fn prompt_files(conn: &Connection, project_id: &str) -> Vec<(String, String)> {
    conn.prepare("SELECT id, text FROM prompts WHERE project_id = ?1 ORDER BY at DESC, id DESC")
        .and_then(|mut st| {
            let rows = st.query_map([project_id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?;
            Ok(rows
                .filter_map(|row| row.ok())
                .filter(|(_, text)| !text.trim().is_empty())
                .map(|(id, text)| (prompt_path(id), text))
                .collect())
        })
        .unwrap_or_default()
}

/// Notes with a body, newest first, as virtual index files.
pub(super) fn note_files(conn: &Connection, project_id: &str) -> Vec<(String, String)> {
    conn.prepare(
        "SELECT id, title, text FROM notes
         WHERE project_id = ?1 ORDER BY updated_at DESC, id DESC",
    )
    .and_then(|mut st| {
        let rows = st.query_map([project_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        Ok(rows
            .filter_map(|row| row.ok())
            .filter_map(|(id, title, text)| {
                let text = text.trim();
                if text.is_empty() {
                    return None;
                }
                let heading = if title.trim().is_empty() {
                    "Untitled"
                } else {
                    title.trim()
                };
                Some((note_path(id), format!("# {heading}\n{text}\n")))
            })
            .collect())
    })
    .unwrap_or_default()
}

fn parts_text(parts: &str) -> String {
    let v: Value = serde_json::from_str(parts).unwrap_or_else(|_| json!([]));
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["type"].as_str() == Some("text"))
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Agent Mode chats as virtual index files (newest 20).
pub(super) fn chat_files(conn: &Connection, project_id: &str) -> Vec<(String, String)> {
    let sessions: Vec<(String, String)> = conn
        .prepare(
            "SELECT id, title FROM agent_sessions
             WHERE project_id = ?1 ORDER BY updated_at DESC LIMIT 20",
        )
        .and_then(|mut st| {
            let rows = st.query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
        .unwrap_or_default();
    let mut out = Vec::new();
    for (id, title) in sessions {
        let messages: Vec<(String, String)> = conn
            .prepare(
                "SELECT role, parts FROM agent_messages
                 WHERE session_id = ?1 ORDER BY created_at, id",
            )
            .and_then(|mut st| {
                let rows = st.query_map([&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect()
            })
            .unwrap_or_default();
        let mut body = format!("# {title}\n");
        let mut any = false;
        for (role, parts) in messages {
            let text = parts_text(&parts);
            if text.trim().is_empty() {
                continue;
            }
            any = true;
            body.push_str(&format!("\n## {role}\n{text}\n"));
        }
        if any {
            out.push((chat_path(&id), body));
        }
    }
    out
}

/// Drop specific index rows (FTS triggers follow). Used when the user deletes
/// a prompt, note, or chat so Enhance stops seeing it without a full rebuild.
pub fn drop_paths(conn: &Connection, project_id: &str, paths: &[String]) -> Result<usize, String> {
    let mut n = 0;
    for path in paths {
        if path.is_empty() {
            continue;
        }
        let _ = conn.execute(
            "DELETE FROM context_chunks WHERE project_id = ?1 AND path = ?2",
            params![project_id, path],
        );
        n += conn
            .execute(
                "DELETE FROM context_files WHERE project_id = ?1 AND path = ?2",
                params![project_id, path],
            )
            .map_err(err)?;
    }
    Ok(n)
}

/// Summary the Context panel shows: prompts, user paths, materialized files.
pub fn summary(conn: &Connection, store: &Value, project_id: &str) -> Value {
    let roots = user_paths(store, project_id);
    let paths: Vec<Value> = roots
        .iter()
        .map(|p| {
            json!({
                "path": p,
                "kind": if Path::new(p).is_dir() { "folder" } else { "file" },
            })
        })
        .collect();
    json!({
        "promptCount": prompt_count(conn, project_id),
        "changeFileCount": prompt_change_paths(conn, project_id).len(),
        "noteCount": count_where(
            conn,
            "SELECT COUNT(*) FROM notes WHERE project_id = ?1 AND TRIM(text) != ''",
            project_id,
        ),
        "paths": paths,
        "fileCount": list(conn, project_id).len(),
        // Agent Mode transcripts (SQLite chats + leftover viking files)
        "agentTaskCount": chat_files(conn, project_id).len()
            + crate::agents::viking_task_files(project_id).len(),
    })
}

/// Add user file/folder roots, then rebuild the index (prompts + paths).
pub fn add_paths(
    conn: &Connection,
    project_id: &str,
    paths: &[String],
    on_progress: Option<&mut dyn FnMut(Value)>,
) -> Result<Value, String> {
    let mut roots = user_paths(&read_store(), project_id);
    let mut skipped = vec![];
    for p in paths {
        let path = p.trim();
        if path.is_empty() {
            continue;
        }
        if !Path::new(path).exists() {
            skipped.push(json!({ "path": path, "why": "not found" }));
            continue;
        }
        if !roots.iter().any(|r| r == path) {
            roots.push(path.to_string());
        }
    }
    write_user_paths(project_id, &roots)?;
    let mut out = reindex(conn, project_id, on_progress)?;
    out["skipped"] = json!(skipped);
    Ok(out)
}

/// Remove user roots (empty = clear all user paths), then rebuild.
pub fn remove_paths(
    conn: &Connection,
    project_id: &str,
    paths: &[String],
    on_progress: Option<&mut dyn FnMut(Value)>,
) -> Result<Value, String> {
    if paths.is_empty() {
        write_user_paths(project_id, &[])?;
    } else {
        let drop: std::collections::HashSet<&str> = paths
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        let roots: Vec<String> = user_paths(&read_store(), project_id)
            .into_iter()
            .filter(|r| !drop.contains(r.as_str()))
            .collect();
        write_user_paths(project_id, &roots)?;
    }
    reindex(conn, project_id, on_progress)
}

/// Drop the materialized index; roots, prompts, and folders stay for rebuild.
pub fn purge_index(conn: &Connection, project_id: &str) -> Result<usize, String> {
    let _ = conn.execute(
        "DELETE FROM context_chunks WHERE project_id = ?1",
        [project_id],
    );
    conn.execute(
        "DELETE FROM context_files WHERE project_id = ?1",
        [project_id],
    )
    .map_err(err)
}

/// Wipe user paths and materialized file contents. Prompts stay in SQLite.
pub fn clear(conn: &Connection, project_id: &str) -> Result<usize, String> {
    write_user_paths(project_id, &[])?;
    let _ = conn.execute(
        "DELETE FROM context_chunks WHERE project_id = ?1",
        [project_id],
    );
    conn.execute(
        "DELETE FROM context_files WHERE project_id = ?1",
        [project_id],
    )
    .map_err(err)
}

// -- walking a user-chosen folder (not the whole project by default) --

/// The indexed files of a project, newest-added first, for the Context panel.
pub fn list(conn: &Connection, project_id: &str) -> Vec<Value> {
    conn.prepare(
        "SELECT path, LENGTH(content), at FROM context_files
         WHERE project_id = ?1 ORDER BY at DESC, path",
    )
    .and_then(|mut st| {
        let rows = st.query_map([project_id], |r| {
            Ok(json!({
                "path": r.get::<_, String>(0)?,
                "chars": r.get::<_, i64>(1)?,
                "at": r.get::<_, i64>(2)?,
            }))
        })?;
        rows.collect()
    })
    .unwrap_or_default()
}

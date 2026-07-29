//! SQLite prompt store (`~/.aipub-agent/prompts.db`) with an FTS5 index.
//!
//! Replaces the per-project `prompts` arrays that used to live in store.json:
//! a capture is one INSERT instead of a full-file rewrite, and "related
//! prompts" for enhancement is a BM25-ranked FTS5 query — both stay fast at
//! millions of rows. store.json keeps projects / settings / activeProjectId.
// ponytail: connection opened per operation, no pool — captures are seconds
// apart. WAL + busy_timeout make the GUI and IDE-spawned --mcp processes
// safe concurrent writers.

use std::path::PathBuf;
use std::time::Duration;

use rusqlite::{params, Connection};
use serde_json::{json, Value};

pub fn db_path() -> PathBuf {
    crate::paths::app_data_dir().join("prompts.db")
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Open the shared DB, creating the schema on first use and draining any
/// prompts still living in store.json from pre-SQLite versions.
pub fn open() -> Result<Connection, String> {
    let p = db_path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    let conn = Connection::open(&p).map_err(err)?;
    conn.busy_timeout(Duration::from_secs(3)).map_err(err)?;
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    // Schema setup once per process instead of on every open. Measured: no-op
    // DDL does *not* take a write lock, so this was never the source of a
    // stall — but `migrate_from_json` re-reads and re-parses store.json on
    // every call, and the dashboard polls 30 times a minute. Pure waste.
    //
    // Deliberately not a `Once`: a failed init must be retryable, and both
    // halves are idempotent, so two threads racing here is harmless.
    static READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    use std::sync::atomic::Ordering::{Acquire, Release};
    if !READY.load(Acquire) {
        init_schema(&conn)?;
        migrate_from_json(&conn)?;
        READY.store(true, Release);
    }
    Ok(conn)
}

pub(crate) fn init_schema(conn: &Connection) -> Result<(), String> {
    // baseline v1 was keyed by project_id; v2 is keyed by the workspace
    // folder itself. Old snapshots just get dropped — the next scan re-seeds.
    if conn
        .prepare("SELECT project_id FROM baseline LIMIT 0")
        .is_ok()
    {
        let _ = conn.execute("DROP TABLE baseline", []);
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS prompts(
            id INTEGER PRIMARY KEY,
            project_id TEXT NOT NULL,
            text TEXT NOT NULL,
            source TEXT NOT NULL,
            at INTEGER NOT NULL,
            dedupe_id TEXT UNIQUE,
            favorite INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS prompts_project_at ON prompts(project_id, at);
        CREATE INDEX IF NOT EXISTS prompts_at ON prompts(at);
        CREATE VIRTUAL TABLE IF NOT EXISTS prompts_fts USING fts5(
            text, content='prompts', content_rowid='id'
        );
        CREATE TRIGGER IF NOT EXISTS prompts_ai AFTER INSERT ON prompts BEGIN
            INSERT INTO prompts_fts(rowid, text) VALUES (new.id, new.text);
        END;
        CREATE TRIGGER IF NOT EXISTS prompts_ad AFTER DELETE ON prompts BEGIN
            INSERT INTO prompts_fts(prompts_fts, rowid, text)
                VALUES ('delete', old.id, old.text);
        END;
        -- file-change tracking (see track.rs): last-attributed state of each
        -- workspace folder…
        CREATE TABLE IF NOT EXISTS baseline(
            folder TEXT NOT NULL,
            path TEXT NOT NULL,
            content TEXT NOT NULL,
            PRIMARY KEY(folder, path)
        );
        -- …and per-prompt before/after snapshots (NULL before = created,
        -- NULL after = deleted)
        CREATE TABLE IF NOT EXISTS changes(
            id INTEGER PRIMARY KEY,
            prompt_id INTEGER NOT NULL,
            project_id TEXT NOT NULL,
            folder TEXT,
            path TEXT NOT NULL,
            before TEXT,
            after TEXT,
            reverted INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS changes_prompt ON changes(prompt_id);
        -- files the user indexed into a project's context (see context.rs);
        -- one row per (project, absolute path), refreshed by a context sync
        CREATE TABLE IF NOT EXISTS context_files(
            project_id TEXT NOT NULL,
            path TEXT NOT NULL,
            content TEXT NOT NULL,
            at INTEGER NOT NULL,
            PRIMARY KEY(project_id, path)
        );",
    )
    .map_err(err)?;
    // older DBs: add columns; errors mean they already exist
    let _ = conn.execute(
        "ALTER TABLE prompts ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute("ALTER TABLE prompts ADD COLUMN folder TEXT", []);
    let _ = conn.execute("ALTER TABLE changes ADD COLUMN folder TEXT", []);
    Ok(())
}

/// One-time move of prompts out of store.json into the DB (idempotent:
/// runs only while store.json still has non-empty prompts arrays).
fn migrate_from_json(conn: &Connection) -> Result<(), String> {
    let mut store = crate::store::read_store();
    let has_any = store["projects"].as_array().is_some_and(|a| {
        a.iter()
            .any(|p| p["prompts"].as_array().is_some_and(|x| !x.is_empty()))
    });
    if !has_any {
        return Ok(());
    }
    let Some(projects) = store["projects"].as_array_mut() else {
        return Ok(());
    };
    conn.execute_batch("BEGIN").map_err(err)?;
    for p in projects.iter_mut() {
        let pid = p["id"].as_str().unwrap_or("").to_string();
        for pr in p["prompts"].as_array().into_iter().flatten() {
            insert(
                conn,
                &pid,
                pr["text"].as_str().unwrap_or(""),
                pr["source"].as_str().unwrap_or(""),
                pr["at"].as_u64().unwrap_or(0),
                pr["dedupeId"].as_str(),
                None,
            )?;
        }
        p["prompts"] = json!([]);
    }
    conn.execute_batch("COMMIT").map_err(err)?;
    crate::store::write_store(&store)
}

/// Insert one prompt; Ok(false) means it was dropped as a duplicate
/// (same dedupe rules as the old JSON path).
pub fn insert(
    conn: &Connection,
    project_id: &str,
    text: &str,
    source: &str,
    at: u64,
    dedupe_id: Option<&str>,
    folder: Option<&str>,
) -> Result<bool, String> {
    if text.is_empty() {
        return Ok(false);
    }
    if let Some(did) = dedupe_id {
        // same transcript event seen again → UNIQUE(dedupe_id) drops it
        let n = conn
            .execute(
                "INSERT OR IGNORE INTO prompts(project_id, text, source, at, dedupe_id, folder)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![project_id, text, source, at as i64, did, folder],
            )
            .map_err(err)?;
        return Ok(n > 0);
    }
    // no id (MCP/legacy): coalesce same source+text within 3s only
    let dup: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM prompts
                WHERE text = ?1 AND source = ?2 AND at > ?3)",
            params![text, source, at.saturating_sub(3_000) as i64],
            |r| r.get(0),
        )
        .map_err(err)?;
    if dup {
        return Ok(false);
    }
    conn.execute(
        "INSERT INTO prompts(project_id, text, source, at, folder) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![project_id, text, source, at as i64, folder],
    )
    .map_err(err)?;
    Ok(true)
}

/// Newest `limit` prompts of a project, oldest-first (the shape the UI shows).
pub fn recent_prompts(conn: &Connection, project_id: &str, limit: usize) -> Vec<Value> {
    let mut out: Vec<Value> = conn
        .prepare(
            "SELECT id, text, source, at, favorite,
                    (SELECT COUNT(*) FROM changes c WHERE c.prompt_id = prompts.id),
                    (SELECT COUNT(*) FROM changes c
                      WHERE c.prompt_id = prompts.id AND c.reverted = 1)
             FROM prompts
             WHERE project_id = ?1 ORDER BY at DESC, id DESC LIMIT ?2",
        )
        .and_then(|mut st| {
            let rows = st.query_map(params![project_id, limit as i64], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?.to_string(),
                    "text": r.get::<_, String>(1)?,
                    "source": r.get::<_, String>(2)?,
                    "at": r.get::<_, i64>(3)?,
                    "favorite": r.get::<_, i64>(4)? != 0,
                    "changes": r.get::<_, i64>(5)?,
                    "revertedChanges": r.get::<_, i64>(6)?,
                }))
            })?;
            rows.collect()
        })
        .unwrap_or_default();
    out.reverse();
    out
}

/// One keyset page of prompts strictly older than the (before_at, before_id)
/// cursor, newest first. `project_id` None = all projects. Keyset instead of
/// OFFSET so page N is as cheap as page 1 at any depth.
pub fn prompts_page(
    conn: &Connection,
    project_id: Option<&str>,
    before_at: i64,
    before_id: i64,
    limit: usize,
) -> Vec<Value> {
    conn.prepare(
        "SELECT id, project_id, text, source, at, favorite,
                (SELECT COUNT(*) FROM changes c WHERE c.prompt_id = prompts.id),
                (SELECT COUNT(*) FROM changes c
                  WHERE c.prompt_id = prompts.id AND c.reverted = 1)
         FROM prompts
         WHERE (?1 IS NULL OR project_id = ?1)
           AND (at < ?2 OR (at = ?2 AND id < ?3))
         ORDER BY at DESC, id DESC LIMIT ?4",
    )
    .and_then(|mut st| {
        let rows = st.query_map(
            params![project_id, before_at, before_id, limit as i64],
            |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?.to_string(),
                    "projectId": r.get::<_, String>(1)?,
                    "text": r.get::<_, String>(2)?,
                    "source": r.get::<_, String>(3)?,
                    "at": r.get::<_, i64>(4)?,
                    "favorite": r.get::<_, i64>(5)? != 0,
                    "changes": r.get::<_, i64>(6)?,
                    "revertedChanges": r.get::<_, i64>(7)?,
                }))
            },
        )?;
        rows.collect()
    })
    .unwrap_or_default()
}

pub fn set_favorite(conn: &Connection, prompt_id: i64, favorite: bool) -> Result<(), String> {
    conn.execute(
        "UPDATE prompts SET favorite = ?1 WHERE id = ?2",
        params![favorite as i64, prompt_id],
    )
    .map_err(err)?;
    Ok(())
}

pub fn delete_project_prompts(conn: &Connection, project_id: &str) {
    let _ = conn.execute("DELETE FROM prompts WHERE project_id = ?1", [project_id]);
    let _ = conn.execute("DELETE FROM changes WHERE project_id = ?1", [project_id]);
    let _ = conn.execute("DELETE FROM context_files WHERE project_id = ?1", [project_id]);
    // baselines are per-folder, not per-project — they stay valid
}

/// BM25-ranked prior prompts of one project matching the draft's meaningful
/// words (>3 chars). BM25's IDF weighting keeps common words from dominating.
pub fn search_related(
    conn: &Connection,
    project_id: &str,
    draft: &str,
    limit: usize,
) -> Vec<String> {
    let toks: std::collections::HashSet<String> = draft
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 3)
        .map(|w| format!("\"{w}\"")) // quoted → always valid FTS5 syntax
        .collect();
    if toks.is_empty() {
        return vec![];
    }
    let query = toks.into_iter().collect::<Vec<_>>().join(" OR ");
    conn.prepare(
        "SELECT p.text FROM prompts_fts JOIN prompts p ON p.id = prompts_fts.rowid
         WHERE prompts_fts MATCH ?1 AND p.project_id = ?2 AND p.text != ?3
         ORDER BY prompts_fts.rank LIMIT ?4",
    )
    .and_then(|mut st| {
        let rows = st.query_map(params![query, project_id, draft, limit as i64], |r| {
            r.get::<_, String>(0)
        })?;
        rows.collect()
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_dedupe_and_search() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        let rows = [
            ("p1", "fix the settings page save button styling", 1u64),
            ("p1", "write a poem about autumn leaves", 2),
            ("p1", "settings page should persist via tauri command", 3),
            ("p2", "other project settings page save button", 4),
        ];
        for (pid, text, at) in rows {
            assert!(insert(&conn, pid, text, "cursor", at, None, None).unwrap());
        }
        // dedupe: repeated dedupe_id dropped
        assert!(insert(&conn, "p1", "hello world", "cursor", 5, Some("d1"), None).unwrap());
        assert!(!insert(&conn, "p1", "hello world", "cursor", 6, Some("d1"), None).unwrap());
        // coalesce: same text+source within 3s dropped
        assert!(!insert(
            &conn,
            "p1",
            "write a poem about autumn leaves",
            "cursor",
            4,
            None,
            None
        )
        .unwrap());

        let hits = search_related(&conn, "p1", "add a save button to the settings page", 3);
        assert_eq!(hits.len(), 2); // poem and other-project rows excluded
        assert!(hits[0].contains("save button styling")); // best BM25 match first
        assert!(search_related(&conn, "p1", "hi", 3).is_empty());

        let recent = recent_prompts(&conn, "p1", 2);
        assert_eq!(recent.len(), 2); // capped
        assert!(recent[0]["at"].as_i64().unwrap() < recent[1]["at"].as_i64().unwrap());

        // keyset pagination: newest-first pages, no overlap, no gaps
        let page = prompts_page(&conn, Some("p1"), i64::MAX, i64::MAX, 2);
        assert_eq!(page.len(), 2);
        assert!(page[0]["at"].as_i64().unwrap() >= page[1]["at"].as_i64().unwrap());
        let cursor_at = page[1]["at"].as_i64().unwrap();
        let cursor_id: i64 = page[1]["id"].as_str().unwrap().parse().unwrap();
        let rest = prompts_page(&conn, Some("p1"), cursor_at, cursor_id, 10);
        assert_eq!(page.len() + rest.len(), 4); // all of p1, exactly once
        assert_eq!(prompts_page(&conn, None, i64::MAX, i64::MAX, 10).len(), 5); // all projects
    }
}

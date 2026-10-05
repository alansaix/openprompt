//! SQLite prompt store (`~/.openprompt/prompts.db`) with FTS5.

// ponytail: connection opened per operation, no pool - captures are seconds
// apart. WAL + busy_timeout keep GUI and watcher concurrent.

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

/// Give cached pages and the WAL back to the OS after a heavy write.
pub fn release_memory(conn: &Connection) {
    // Checkpoint returns a row; `execute` would refuse it. Draining the query
    // is what actually runs it.
    if let Ok(mut stmt) = conn.prepare("PRAGMA wal_checkpoint(TRUNCATE)") {
        if let Ok(mut rows) = stmt.query([]) {
            while rows.next().ok().flatten().is_some() {}
        }
    }
    let _ = conn.execute_batch("PRAGMA shrink_memory");
}

/// Open the shared DB, creating the schema and migrating leftover store.json prompts.
pub fn open() -> Result<Connection, String> {
    let p = db_path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    let conn = Connection::open(&p).map_err(err)?;
    conn.busy_timeout(Duration::from_secs(3)).map_err(err)?;
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    // A watched repo's index is a full extra copy of its source. Leave the
    // page cache small and do not mmap the file, or a multi-gigabyte db
    // becomes the process's working set. Temp tables spill to disk for the
    // same reason.
    let _ = conn.pragma_update(None, "cache_size", -4096i64);
    let _ = conn.pragma_update(None, "mmap_size", 0i64);
    let _ = conn.pragma_update(None, "temp_store", "FILE");
    // Schema setup once per process instead of on every open.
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
    // v1 baseline was keyed by project_id; v2 by folder. Old snapshots are dropped.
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
            favorite INTEGER NOT NULL DEFAULT 0,
            -- 1 = a finished Agent Mode turn; later folder scans must not
            -- keep attaching unrelated dirty files to it.
            sealed INTEGER NOT NULL DEFAULT 0,
            -- mini-git SHAs for this prompt's before/after tree (see prompt_git.rs)
            before_sha TEXT,
            after_sha TEXT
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
            reverted INTEGER NOT NULL DEFAULT 0,
            -- lines the change added/removed, counted when the Usage tab first
            -- needs them; NULL = not counted yet
            added INTEGER,
            removed INTEGER
        );
        CREATE INDEX IF NOT EXISTS changes_prompt ON changes(prompt_id);
        CREATE INDEX IF NOT EXISTS changes_prompt_folder_path
            ON changes(prompt_id, folder, path);
        -- a later edit to a change makes its counts stale
        CREATE TRIGGER IF NOT EXISTS changes_counts_stale
            AFTER UPDATE OF before, after ON changes
            WHEN new.added IS NOT NULL BEGIN
            UPDATE changes SET added = NULL, removed = NULL WHERE id = new.id;
        END;
        -- tokens each prompt's turn billed, as the tool's own transcript logs
        -- them (see capture/tokens.rs); one row per prompt, summed over the turn
        CREATE TABLE IF NOT EXISTS prompt_usage(
            prompt_id INTEGER PRIMARY KEY,
            -- the transcript the prompt was read from: the turn's usage lines
            -- follow it there, also after a restart
            transcript TEXT,
            model TEXT,
            input INTEGER NOT NULL DEFAULT 0,
            output INTEGER NOT NULL DEFAULT 0,
            cache_read INTEGER NOT NULL DEFAULT 0,
            cache_write INTEGER NOT NULL DEFAULT 0,
            requests INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS prompt_usage_transcript
            ON prompt_usage(transcript, prompt_id);
        -- files the user indexed into a project's context (see context.rs);
        -- one row per (project, absolute path), refreshed by a context sync
        CREATE TABLE IF NOT EXISTS context_files(
            project_id TEXT NOT NULL,
            path TEXT NOT NULL,
            content TEXT NOT NULL,
            at INTEGER NOT NULL,
            PRIMARY KEY(project_id, path)
        );
        -- …and a BM25 index over them, so Enhance can pick the files that match
        -- a draft instead of taking whatever fits. `path` is a separate column
        -- purely so it can be weighted higher than the body at query time.
        CREATE VIRTUAL TABLE IF NOT EXISTS context_fts USING fts5(
            path, content, content='context_files', content_rowid='rowid'
        );
        CREATE TRIGGER IF NOT EXISTS context_files_ai AFTER INSERT ON context_files BEGIN
            INSERT INTO context_fts(rowid, path, content)
                VALUES (new.rowid, new.path, new.content);
        END;
        CREATE TRIGGER IF NOT EXISTS context_files_ad AFTER DELETE ON context_files BEGIN
            INSERT INTO context_fts(context_fts, rowid, path, content)
                VALUES ('delete', old.rowid, old.path, old.content);
        END;
        CREATE TRIGGER IF NOT EXISTS context_files_au AFTER UPDATE ON context_files BEGIN
            INSERT INTO context_fts(context_fts, rowid, path, content)
                VALUES ('delete', old.rowid, old.path, old.content);
            INSERT INTO context_fts(rowid, path, content)
                VALUES (new.rowid, new.path, new.content);
        END;
        -- ~50-line chunks of the same files, so retrieval ranks the relevant
        -- part of a big file instead of its first N chars.
        CREATE TABLE IF NOT EXISTS context_chunks(
            id INTEGER PRIMARY KEY,
            project_id TEXT NOT NULL,
            path TEXT NOT NULL,
            seq INTEGER NOT NULL,
            content TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS context_chunks_project ON context_chunks(project_id, path);
        CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(
            path, content, content='context_chunks', content_rowid='id'
        );
        CREATE TRIGGER IF NOT EXISTS context_chunks_ai AFTER INSERT ON context_chunks BEGIN
            INSERT INTO chunks_fts(rowid, path, content)
                VALUES (new.id, new.path, new.content);
        END;
        CREATE TRIGGER IF NOT EXISTS context_chunks_ad AFTER DELETE ON context_chunks BEGIN
            INSERT INTO chunks_fts(chunks_fts, rowid, path, content)
                VALUES ('delete', old.id, old.path, old.content);
        END;
        -- OF path, content: other column writes must not churn the text index
        CREATE TRIGGER IF NOT EXISTS context_chunks_au
            AFTER UPDATE OF path, content ON context_chunks BEGIN
            INSERT INTO chunks_fts(chunks_fts, rowid, path, content)
                VALUES ('delete', old.id, old.path, old.content);
            INSERT INTO chunks_fts(rowid, path, content)
                VALUES (new.id, new.path, new.content);
        END;
        CREATE TABLE IF NOT EXISTS notes(
            id INTEGER PRIMARY KEY,
            project_id TEXT NOT NULL,
            title TEXT NOT NULL,
            delta TEXT NOT NULL,
            text TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS notes_project_updated ON notes(project_id, updated_at DESC);
        CREATE TABLE IF NOT EXISTS team_agents(
            id INTEGER PRIMARY KEY,
            project_id TEXT NOT NULL,
            name TEXT NOT NULL,
            description TEXT NOT NULL,
            -- set when the agent is a remote A2A agent we call rather than run
            url TEXT NOT NULL DEFAULT '',
            -- agent (or `agent:model`) this member runs on; empty = pipeline picks
            model TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL
        );
        -- names are the @mention key, so they must be unique inside a project
        CREATE UNIQUE INDEX IF NOT EXISTS team_agents_project_name
            ON team_agents(project_id, name COLLATE NOCASE);
        CREATE TABLE IF NOT EXISTS agent_sessions(
            id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            folder TEXT NOT NULL,
            title TEXT NOT NULL,
            mode TEXT NOT NULL DEFAULT 'build',
            cli TEXT NOT NULL DEFAULT '',
            prompt_id TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS agent_sessions_project
            ON agent_sessions(project_id, updated_at DESC);
        CREATE TABLE IF NOT EXISTS agent_messages(
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            role TEXT NOT NULL,
            parts TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS agent_messages_session
            ON agent_messages(session_id, created_at);",
    )
    .map_err(err)?;
    // Existing context_files rows get chunked so retrieval does not go dark.
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap_or(0);
    if version < 1 {
        conn.execute("INSERT INTO context_fts(context_fts) VALUES('rebuild')", [])
            .map_err(err)?;
        conn.pragma_update(None, "user_version", 1).map_err(err)?;
    }
    if version < 2 {
        // Backfill chunks for pre-chunk indexes; fresh DBs no-op.
        let rows: Vec<(String, String, String)> = conn
            .prepare("SELECT project_id, path, content FROM context_files")
            .and_then(|mut st| {
                let r = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                r.collect()
            })
            .unwrap_or_default();
        for (pid, path, content) in rows {
            replace_chunks(conn, &pid, &path, &content)?;
        }
        conn.pragma_update(None, "user_version", 2).map_err(err)?;
    }
    if version < 3 {
        // Drop OpenPrompt's own asks that landed in the transcript as user turns.
        let like = |head: &str| format!("%{head}%");
        for pat in [
            like(crate::acp::COMMIT_ASK_HEAD),
            like(crate::enhance::ENHANCE_ASK_HEAD),
            "[Request interrupted by user%".to_string(),
        ] {
            let _ = conn.execute(
                "DELETE FROM changes WHERE prompt_id IN
                     (SELECT id FROM prompts WHERE text LIKE ?1)",
                [&pat],
            );
            // the prompts_ad trigger keeps the FTS index in step
            let _ = conn.execute("DELETE FROM prompts WHERE text LIKE ?1", [&pat]);
        }
        conn.pragma_update(None, "user_version", 3).map_err(err)?;
    }
    if version < 4 {
        // Role-brief enhance (and any other local-op ask) that landed as a user turn.
        let like = |head: &str| format!("%{head}%");
        for pat in [
            like(crate::acp::COMMIT_ASK_HEAD),
            like(crate::enhance::ENHANCE_ASK_HEAD),
            like(crate::enhance::ROLE_ASK_HEAD),
            like(crate::agents::PLAN_ASK_HEAD),
            like(crate::agents::SUBTASK_ASK_MARK),
            "[Request interrupted by user%".to_string(),
        ] {
            let _ = conn.execute(
                "DELETE FROM changes WHERE prompt_id IN
                     (SELECT id FROM prompts WHERE text LIKE ?1)",
                [&pat],
            );
            let _ = conn.execute("DELETE FROM prompts WHERE text LIKE ?1", [&pat]);
        }
        conn.pragma_update(None, "user_version", 4).map_err(err)?;
    }
    if version < 5 {
        // The team coordinator's round review landed in Claude's transcript as a
        // user turn before it had a marker the capture knew.
        let pat = format!("%{}%", crate::agents::COORDINATOR_ASK_HEAD);
        let _ = conn.execute(
            "DELETE FROM changes WHERE prompt_id IN
                 (SELECT id FROM prompts WHERE text LIKE ?1)",
            [&pat],
        );
        let _ = conn.execute("DELETE FROM prompts WHERE text LIKE ?1", [&pat]);
        conn.pragma_update(None, "user_version", 5).map_err(err)?;
    }
    if version < 6 {
        // Agent Mode chat and A2A member asks landed in the tool transcripts as
        // user turns before the capture knew their markers.
        for head in [crate::agents::CHAT_ASK_MARK, crate::a2a::A2A_ASK_HEAD] {
            let pat = format!("%{head}%");
            let _ = conn.execute(
                "DELETE FROM changes WHERE prompt_id IN
                     (SELECT id FROM prompts WHERE text LIKE ?1)",
                [&pat],
            );
            let _ = conn.execute("DELETE FROM prompts WHERE text LIKE ?1", [&pat]);
        }
        conn.pragma_update(None, "user_version", 6).map_err(err)?;
    }
    if version < 7 {
        // Agent Mode Plan/Build session asks landed in every IDE transcript as
        // user turns before capture knew their markers.
        for head in [
            crate::session::SESSION_BUILD_ASK_HEAD,
            crate::session::SESSION_PLAN_ASK_HEAD,
        ] {
            let pat = format!("%{head}%");
            let _ = conn.execute(
                "DELETE FROM changes WHERE prompt_id IN
                     (SELECT id FROM prompts WHERE text LIKE ?1)",
                [&pat],
            );
            let _ = conn.execute("DELETE FROM prompts WHERE text LIKE ?1", [&pat]);
        }
        conn.pragma_update(None, "user_version", 7).map_err(err)?;
    }
    // older DBs: add columns; errors mean they already exist
    let _ = conn.execute(
        "ALTER TABLE prompts ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE team_agents ADD COLUMN url TEXT NOT NULL DEFAULT ''",
        [],
    );
    // The agent (optionally `agent:model`) a team member runs on, the way an
    // agent definition names its model in front matter. Empty = the pipeline
    // picks, which is what every member did before this column existed.
    let _ = conn.execute(
        "ALTER TABLE team_agents ADD COLUMN model TEXT NOT NULL DEFAULT ''",
        [],
    );
    let _ = conn.execute("ALTER TABLE prompts ADD COLUMN folder TEXT", []);
    let _ = conn.execute("ALTER TABLE changes ADD COLUMN folder TEXT", []);
    // Branch/SHA the prompt was typed on; NULL for older rows and non-repos.
    let _ = conn.execute("ALTER TABLE prompts ADD COLUMN branch TEXT", []);
    let _ = conn.execute("ALTER TABLE prompts ADD COLUMN commit_sha TEXT", []);
    let _ = conn.execute("ALTER TABLE agent_sessions ADD COLUMN prompt_id TEXT", []);
    let _ = conn.execute(
        "ALTER TABLE prompts ADD COLUMN sealed INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute("ALTER TABLE prompts ADD COLUMN before_sha TEXT", []);
    let _ = conn.execute("ALTER TABLE prompts ADD COLUMN after_sha TEXT", []);
    if version < 8 {
        // Finished Agent Mode turns used to keep collecting later dirty files
        // in the folder. Close the ones already stored.
        let _ = conn.execute("UPDATE prompts SET sealed = 1 WHERE source = 'agent'", []);
        conn.pragma_update(None, "user_version", 8).map_err(err)?;
    }
    if version < 9 {
        let _ = conn.execute("ALTER TABLE prompts ADD COLUMN before_sha TEXT", []);
        let _ = conn.execute("ALTER TABLE prompts ADD COLUMN after_sha TEXT", []);
        let _ = conn.execute(
            "CREATE INDEX IF NOT EXISTS changes_prompt_folder_path
             ON changes(prompt_id, folder, path)",
            [],
        );
        // leftover vector column; ignore if this SQLite cannot drop it
        let _ = conn.execute("ALTER TABLE context_chunks DROP COLUMN embedding", []);
        conn.pragma_update(None, "user_version", 9).map_err(err)?;
    }
    if version < 10 {
        // `upsert` used OR REPLACE, which skips the delete trigger: every
        // re-index left the old copy of each file in `context_fts`, and
        // deleting the project did not take those out. Rebuild from the rows.
        let _ = conn.execute("INSERT INTO context_fts(context_fts) VALUES('rebuild')", []);
        conn.pragma_update(None, "user_version", 10).map_err(err)?;
    }
    Ok(())
}

/// Move leftover store.json prompts into the DB (idempotent).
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
    let (branch, sha) = match folder {
        Some(f) => crate::git::head(f),
        None => (None, None),
    };
    if let Some(did) = dedupe_id {
        // same transcript event seen again → UNIQUE(dedupe_id) drops it
        let n = conn
            .execute(
                "INSERT OR IGNORE INTO prompts(project_id, text, source, at, dedupe_id, folder,
                     branch, commit_sha)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![project_id, text, source, at as i64, did, folder, branch, sha],
            )
            .map_err(err)?;
        if n > 0 {
            crate::usage_sync::changed();
        }
        return Ok(n > 0);
    }
    // no dedupe id: coalesce same source+text within 3s only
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
        "INSERT INTO prompts(project_id, text, source, at, folder, branch, commit_sha)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![project_id, text, source, at as i64, folder, branch, sha],
    )
    .map_err(err)?;
    crate::usage_sync::changed();
    Ok(true)
}

/// Counts the UI poll compares so it can skip reloading prompt text.
pub fn prompt_stamp(conn: &Connection, project_id: &str) -> Result<String, String> {
    conn.query_row(
        "SELECT
            (SELECT COUNT(*) FROM prompts WHERE project_id = ?1),
            (SELECT COALESCE(MAX(id), 0) FROM prompts WHERE project_id = ?1),
            (SELECT COALESCE(SUM(favorite), 0) FROM prompts WHERE project_id = ?1),
            (SELECT COUNT(*) FROM changes c
               JOIN prompts p ON p.id = c.prompt_id
              WHERE p.project_id = ?1),
            (SELECT COALESCE(SUM(c.reverted), 0) FROM changes c
               JOIN prompts p ON p.id = c.prompt_id
              WHERE p.project_id = ?1),
            -- A turn sealing is when its rows are final; a row updated in
            -- place (the same file again) changes no count above.
            (SELECT COALESCE(SUM(sealed), 0) FROM prompts WHERE project_id = ?1)",
        [project_id],
        |r| {
            Ok(format!(
                "{}:{}:{}:{}:{}:{}",
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        },
    )
    .map_err(err)
}

/// Newest `limit` prompts of a project, oldest-first.
pub fn recent_prompts(conn: &Connection, project_id: &str, limit: usize) -> Vec<Value> {
    let mut out: Vec<Value> = conn
        .prepare(
            "SELECT id, text, source, at, favorite,
                    (SELECT COUNT(*) FROM changes c WHERE c.prompt_id = prompts.id),
                    (SELECT COUNT(*) FROM changes c
                      WHERE c.prompt_id = prompts.id AND c.reverted = 1),
                    folder, branch, commit_sha, COALESCE(sealed, 0)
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
                    "folder": r.get::<_, Option<String>>(7)?,
                    "branch": r.get::<_, Option<String>>(8)?,
                    "commit": r.get::<_, Option<String>>(9)?,
                    "sealed": r.get::<_, i64>(10)? != 0,
                }))
            })?;
            rows.collect()
        })
        .unwrap_or_default();
    out.reverse();
    out
}

/// One keyset page of prompts older than `(before_at, before_id)`.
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
                  WHERE c.prompt_id = prompts.id AND c.reverted = 1),
                folder, branch, commit_sha, COALESCE(sealed, 0)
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
                    "folder": r.get::<_, Option<String>>(8)?,
                    "branch": r.get::<_, Option<String>>(9)?,
                    "commit": r.get::<_, Option<String>>(10)?,
                    "sealed": r.get::<_, i64>(11)? != 0,
                }))
            },
        )?;
        rows.collect()
    })
    .unwrap_or_default()
}

/// Drop prompts and the changes they recorded. Returns how many prompts went.
pub fn delete_prompts(conn: &Connection, ids: &[i64]) -> Result<usize, String> {
    let mut gone = 0;
    for id in ids {
        // changes first: they reference the prompt, and the FTS index follows
        // the prompts row via the prompts_ad trigger.
        conn.execute("DELETE FROM changes WHERE prompt_id = ?1", params![id])
            .map_err(err)?;
        conn.execute("DELETE FROM prompt_usage WHERE prompt_id = ?1", params![id])
            .map_err(err)?;
        gone += conn
            .execute("DELETE FROM prompts WHERE id = ?1", params![id])
            .map_err(err)?;
    }
    if gone > 0 {
        crate::usage_sync::changed();
    }
    Ok(gone)
}

pub fn set_favorite(conn: &Connection, prompt_id: i64, favorite: bool) -> Result<(), String> {
    conn.execute(
        "UPDATE prompts SET favorite = ?1 WHERE id = ?2",
        params![favorite as i64, prompt_id],
    )
    .map_err(err)?;
    Ok(())
}

/// Open a prompt's token tally, noting the transcript its turn is logged in.
/// A second call for the same prompt keeps the first row.
pub fn begin_usage(conn: &Connection, prompt_id: i64, transcript: &str) -> Result<(), String> {
    conn.execute(
        "INSERT OR IGNORE INTO prompt_usage(prompt_id, transcript) VALUES (?1, ?2)",
        params![prompt_id, transcript],
    )
    .map_err(err)?;
    Ok(())
}

/// Add tokens to a prompt's tally. `model` replaces the stored one when given.
pub fn add_usage(
    conn: &Connection,
    prompt_id: i64,
    t: &crate::usage::Tokens,
    model: Option<&str>,
) -> Result<(), String> {
    if t.is_empty() {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO prompt_usage(prompt_id, model, input, output, cache_read, cache_write, requests)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(prompt_id) DO UPDATE SET
             model = COALESCE(excluded.model, model),
             input = input + excluded.input,
             output = output + excluded.output,
             cache_read = cache_read + excluded.cache_read,
             cache_write = cache_write + excluded.cache_write,
             requests = requests + excluded.requests",
        params![
            prompt_id,
            model,
            t.input as i64,
            t.output as i64,
            t.cache_read as i64,
            t.cache_write as i64,
            t.requests as i64
        ],
    )
    .map_err(err)?;
    crate::usage_sync::changed();
    Ok(())
}

/// Replace a prompt's tally with a whole run's total - Agent Mode, which counts
/// its own calls rather than reading them from a transcript.
pub fn set_usage(
    conn: &Connection,
    prompt_id: i64,
    t: &crate::usage::Tokens,
    model: Option<&str>,
) -> Result<(), String> {
    conn.execute(
        "INSERT OR REPLACE INTO prompt_usage(prompt_id, model, input, output, cache_read,
             cache_write, requests)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            prompt_id,
            model,
            t.input as i64,
            t.output as i64,
            t.cache_read as i64,
            t.cache_write as i64,
            t.requests as i64
        ],
    )
    .map_err(err)?;
    crate::usage_sync::changed();
    Ok(())
}

/// The newest prompt still on record that was read from `transcript` - where
/// a turn already under way when the app started keeps adding its tokens.
pub fn last_usage_prompt(conn: &Connection, transcript: &str) -> Option<i64> {
    conn.query_row(
        "SELECT u.prompt_id FROM prompt_usage u JOIN prompts p ON p.id = u.prompt_id
         WHERE u.transcript = ?1 ORDER BY u.prompt_id DESC LIMIT 1",
        [transcript],
        |r| r.get(0),
    )
    .ok()
}

/// The stored prompt a transcript line became, by the line's dedupe id.
pub fn prompt_by_dedupe(conn: &Connection, dedupe_id: &str) -> Option<i64> {
    conn.query_row(
        "SELECT id FROM prompts WHERE dedupe_id = ?1",
        [dedupe_id],
        |r| r.get(0),
    )
    .ok()
}

/// Chunk size: enough for a function, small enough a hit points at the relevant part.
const CHUNK_LINES: usize = 50;
/// …and a char ceiling so minified/long-line files can't produce huge chunks.
const CHUNK_MAX_CHARS: usize = 2_500;
/// Candidates each retrieval arm (BM25, vector) feeds into the fusion.
const ARM_CANDIDATES: usize = 50;
/// Reciprocal-rank-fusion constant - the standard 60 from the RRF paper.
const RRF_K: f64 = 60.0;
/// Recency bonus ≈ half a top rank; breaks near-ties, never buries a strong match.
const RECENT_BONUS: f64 = 0.5 / (RRF_K + 1.0);
/// Change rows consulted for that bonus.
const RECENT_CHANGES: usize = 30;
/// Chunks of one file stitched into its excerpt.
const CHUNKS_PER_FILE: usize = 3;
/// Prose every draft is full of ("please make this work with that"). Matching
/// on them pulls in files that share nothing with the request.
const FILLER_WORDS: &[&str] = &[
    "about", "also", "been", "being", "could", "does", "doing", "done", "each", "even", "from",
    "have", "having", "here", "into", "just", "like", "make", "many", "more", "most", "much",
    "need", "needs", "only", "please", "same", "should", "some", "still", "such", "sure", "than",
    "that", "their", "them", "then", "there", "these", "they", "thing", "things", "this", "those",
    "very", "want", "wants", "well", "were", "what", "when", "where", "which", "while", "will",
    "with", "would", "your",
];

fn chunk_lines(content: &str) -> Vec<String> {
    let mut out = vec![];
    let (mut cur, mut lines) = (String::new(), 0usize);
    for line in content.lines() {
        if !cur.is_empty() && (lines >= CHUNK_LINES || cur.len() + line.len() > CHUNK_MAX_CHARS) {
            out.push(std::mem::take(&mut cur));
            lines = 0;
        }
        cur.push_str(line);
        cur.push('\n');
        lines += 1;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    if out.is_empty() {
        // Empty file still gets one chunk so its path stays searchable.
        out.push(String::new());
    }
    out
}

/// Replace the chunk rows for one file. The fts triggers keep `chunks_fts` in step.
pub fn replace_chunks(
    conn: &Connection,
    project_id: &str,
    path: &str,
    content: &str,
) -> Result<(), String> {
    conn.execute(
        "DELETE FROM context_chunks WHERE project_id = ?1 AND path = ?2",
        params![project_id, path],
    )
    .map_err(err)?;
    for (seq, chunk) in chunk_lines(content).iter().enumerate() {
        conn.execute(
            "INSERT INTO context_chunks(project_id, path, seq, content)
             VALUES (?1, ?2, ?3, ?4)",
            params![project_id, path, seq as i64, chunk],
        )
        .map_err(err)?;
    }
    Ok(())
}

/// Paths this project's latest prompts touched, newest first.
fn recent_change_paths(
    conn: &Connection,
    project_id: &str,
    limit: usize,
) -> std::collections::HashSet<String> {
    conn.prepare(
        "SELECT path FROM (SELECT path, MAX(id) AS m FROM changes
          WHERE project_id = ?1 GROUP BY path ORDER BY m DESC LIMIT ?2)",
    )
    .and_then(|mut st| {
        let rows = st.query_map(params![project_id, limit as i64], |r| r.get(0))?;
        rows.collect()
    })
    .unwrap_or_default()
}

/// Weight of a chunk holding every term of the request, against BM25's
/// reciprocal rank: about two top ranks. A chunk with all of the request's
/// words beats one that repeats a single rare one.
const COVERAGE_WEIGHT: f64 = 2.0 / (RRF_K + 1.0);
/// A file whose best chunk holds less than this share of the terms the best
/// file holds shares a word with the request, not its subject. Left out.
const MIN_COVERAGE_SHARE: f64 = 0.5;

/// One word of a request, as it is matched. A word is cut to its stem and
/// matched as a prefix, so `deleting`, `deleted` and `delete` find each other;
/// a short word the stemmer left alone matches whole, so `form` does not find
/// `format`.
#[derive(Clone, Debug, PartialEq)]
pub struct Term {
    pub stem: String,
    pub prefix: bool,
}

impl Term {
    fn of(word: &str) -> Self {
        let stem = stem(word);
        let prefix = stem.len() < word.len() || stem.len() >= 5;
        Self { stem, prefix }
    }

    /// Whether `word` (lowercase) is this term.
    fn matches(&self, word: &str) -> bool {
        if self.prefix {
            word.starts_with(&self.stem)
        } else {
            word == self.stem
        }
    }
}

/// `terms` as one FTS5 query: any of them, each quoted so user text stays
/// valid FTS5, a stem as a prefix.
pub fn fts_query(terms: &[Term]) -> String {
    terms
        .iter()
        .map(|t| format!("\"{}\"{}", t.stem, if t.prefix { "*" } else { "" }))
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// A light English stemmer for matching, not for showing: a plural, past or
/// -ing ending, or a final e, comes off while four letters are left.
fn stem(word: &str) -> String {
    for suffix in ["ing", "ed", "es", "s", "e"] {
        let Some(rest) = word.strip_suffix(suffix) else {
            continue;
        };
        // "class", "process": not plurals
        if suffix == "s" && rest.ends_with('s') {
            continue;
        }
        // -es only after a hiss: "indexes", "caches" - not "notes", "files"
        if suffix == "es"
            && !["s", "x", "z", "ch", "sh"]
                .iter()
                .any(|h| rest.ends_with(h))
        {
            continue;
        }
        if rest.len() >= 4 {
            return rest.to_string();
        }
    }
    word.to_string()
}

/// Words worth matching in a request: more than three letters, not filler,
/// and identifiers split as well as kept whole - `deleteProject` is
/// `deleteproject`, `delete` and `project`, so it finds `delete_project` too.
/// In first-seen order, each stem once.
pub fn query_terms(text: &str) -> Vec<Term> {
    let mut out: Vec<Term> = vec![];
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        let parts = camel_parts(word);
        let split = parts.len() > 1;
        for w in std::iter::once(word).chain(parts.into_iter().filter(|_| split)) {
            let w = w.to_lowercase();
            if w.len() <= 3 || FILLER_WORDS.contains(&w.as_str()) {
                continue;
            }
            let term = Term::of(&w);
            match out.iter_mut().find(|t| t.stem == term.stem) {
                // "form" and "forms": the prefix covers both
                Some(seen) => seen.prefix |= term.prefix,
                None => out.push(term),
            }
        }
    }
    out
}

/// `deleteProjectData` → delete, Project, Data; `HTTPServer` → HTTP, Server.
fn camel_parts(word: &str) -> Vec<&str> {
    let chars: Vec<(usize, char)> = word.char_indices().collect();
    let mut cuts = vec![0];
    for i in 1..chars.len() {
        let (at, c) = chars[i];
        let prev = chars[i - 1].1;
        let next_lower = chars.get(i + 1).is_some_and(|(_, n)| n.is_lowercase());
        if c.is_uppercase()
            && (prev.is_lowercase() || prev.is_ascii_digit() || (prev.is_uppercase() && next_lower))
        {
            cuts.push(at);
        }
    }
    cuts.push(word.len());
    cuts.windows(2)
        .map(|w| &word[w[0]..w[1]])
        .filter(|p| !p.is_empty())
        .collect()
}

/// The words of `text` the way [`query_terms`] splits a request: lowercase,
/// identifiers whole and in parts.
fn text_words(text: &str) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        if word.is_empty() {
            continue;
        }
        out.insert(word.to_lowercase());
        for p in camel_parts(word) {
            out.insert(p.to_lowercase());
        }
    }
    out
}

/// How many of `terms` appear in `text` as words.
pub fn covered_terms(text: &str, terms: &[Term]) -> usize {
    let words = text_words(text);
    terms
        .iter()
        .filter(|t| words.iter().any(|w| t.matches(w)))
        .count()
}

/// One indexed file that matches a request.
pub struct Hit {
    pub path: String,
    /// Its matching chunks in file order, each with the line it starts on (1-based).
    pub chunks: Vec<(usize, String)>,
}

/// The line `seq`'s chunk of `path` starts on: one past the lines before it.
fn chunk_start_line(conn: &Connection, project_id: &str, path: &str, seq: i64) -> usize {
    conn.query_row(
        "SELECT COALESCE(SUM(LENGTH(content) - LENGTH(REPLACE(content, char(10), ''))), 0)
         FROM context_chunks WHERE project_id = ?1 AND path = ?2 AND seq < ?3",
        params![project_id, path, seq],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0) as usize
        + 1
}

/// Indexed files of one project ranked against `request`, best first, with
/// their matching chunks. BM25 over chunks (path weighted 10x), then how many
/// of the request's terms a chunk holds, then recency; near-misses are cut.
pub fn rank_context_hits(
    conn: &Connection,
    project_id: &str,
    request: &str,
    limit: usize,
) -> Vec<Hit> {
    let terms = query_terms(request);
    if terms.is_empty() {
        return vec![];
    }
    let query = fts_query(&terms);
    let bm25: Vec<i64> = conn
        .prepare(
            "SELECT c.id FROM chunks_fts
             JOIN context_chunks c ON c.id = chunks_fts.rowid
             WHERE chunks_fts MATCH ?1 AND c.project_id = ?2
             ORDER BY bm25(chunks_fts, 10.0, 1.0) LIMIT ?3",
        )
        .and_then(|mut st| {
            let rows = st.query_map(params![query, project_id, ARM_CANDIDATES as i64], |r| {
                r.get(0)
            })?;
            rows.collect()
        })
        .unwrap_or_default();

    let mut score: std::collections::HashMap<i64, f64> = std::collections::HashMap::new();
    for (rank, id) in bm25.iter().enumerate() {
        *score.entry(*id).or_default() += 1.0 / (RRF_K + rank as f64 + 1.0);
    }
    if score.is_empty() {
        return vec![];
    }

    // chunk meta for the candidates only - never the whole project's text
    let ids: Vec<String> = score.keys().map(i64::to_string).collect();
    let mut meta: std::collections::HashMap<i64, (String, i64, String)> =
        std::collections::HashMap::new();
    let sql = format!(
        "SELECT id, path, seq, content FROM context_chunks WHERE id IN ({})",
        ids.join(",")
    );
    if let Ok(mut st) = conn.prepare(&sql) {
        if let Ok(rows) = st.query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
        }) {
            for (id, m) in rows.flatten() {
                meta.insert(id, m);
            }
        }
    }

    let recent = recent_change_paths(conn, project_id, RECENT_CHANGES);
    let mut covered: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    for (id, s) in score.iter_mut() {
        let Some((path, _, content)) = meta.get(id) else {
            continue;
        };
        let c = covered_terms(&format!("{path}\n{content}"), &terms);
        covered.insert(*id, c);
        *s += COVERAGE_WEIGHT * c as f64 / terms.len() as f64;
        if recent.contains(path) {
            *s += RECENT_BONUS;
        }
    }
    let best = covered.values().copied().max().unwrap_or(0);
    let floor = ((best as f64 * MIN_COVERAGE_SHARE).ceil() as usize).max(1);

    let mut ranked: Vec<(i64, f64)> = score.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));

    // group chunks under their file: best chunk decides the file's position,
    // and only a chunk above the floor counts
    let mut order: Vec<String> = vec![];
    let mut per_file: std::collections::HashMap<String, Vec<i64>> =
        std::collections::HashMap::new();
    for (id, _) in ranked {
        let Some((path, ..)) = meta.get(&id) else {
            continue;
        };
        if covered.get(&id).copied().unwrap_or(0) < floor {
            continue;
        }
        match per_file.get_mut(path) {
            Some(v) => {
                if v.len() < CHUNKS_PER_FILE {
                    v.push(id);
                }
            }
            None if order.len() < limit => {
                order.push(path.clone());
                per_file.insert(path.clone(), vec![id]);
            }
            None => {}
        }
    }
    order
        .into_iter()
        .map(|path| {
            let mut ids = per_file.remove(&path).unwrap_or_default();
            ids.sort_by_key(|id| meta[id].1); // file order
            let chunks = ids
                .into_iter()
                .map(|id| {
                    let (_, seq, content) = &meta[&id];
                    let line = chunk_start_line(conn, project_id, &path, *seq);
                    (line, content.clone())
                })
                .collect();
            Hit { path, chunks }
        })
        .collect()
}

/// [`rank_context_hits`] with each file's chunks stitched into one excerpt,
/// `…` where they are not adjacent.
pub fn rank_context_files(
    conn: &Connection,
    project_id: &str,
    draft: &str,
    limit: usize,
) -> Vec<(String, String)> {
    rank_context_hits(conn, project_id, draft, limit)
        .into_iter()
        .map(|hit| {
            let mut body = String::new();
            let mut next_line = 0usize;
            for (line, content) in hit.chunks {
                if next_line > 0 && line > next_line {
                    body.push_str("\n…\n"); // a gap: chunks aren't adjacent
                }
                next_line = line + content.lines().count();
                body.push_str(&content);
            }
            (hit.path, body)
        })
        .collect()
}

// Every table that holds user data, children before the rows they hang off.
const DATA_TABLES: [&str; 10] = [
    "prompt_usage",
    "changes",
    "prompts",
    "baseline",
    "context_chunks",
    "context_files",
    "notes",
    "team_agents",
    "agent_messages",
    "agent_sessions",
];

/// The FTS5 indexes. Their shadow tables keep terms of deleted rows until a
/// merge, so a wipe has to empty them itself.
const FTS_TABLES: [&str; 3] = ["prompts_fts", "context_fts", "chunks_fts"];

/// Everything a project owns, across every table.
pub fn delete_project_data(conn: &Connection, project_id: &str, folders: &[String]) -> usize {
    // Zero the freed pages: a deleted prompt's text must not stay readable in
    // the file until SQLite happens to reuse the page.
    let _ = conn.pragma_update(None, "secure_delete", "ON");
    let _ = conn.execute_batch("BEGIN");
    let mut rows = 0;
    for sql in [
        // before the prompts it hangs off, which is how it finds them
        "DELETE FROM prompt_usage WHERE prompt_id IN
             (SELECT id FROM prompts WHERE project_id = ?1)",
        "DELETE FROM prompts WHERE project_id = ?1",
        "DELETE FROM changes WHERE project_id = ?1",
        "DELETE FROM context_files WHERE project_id = ?1",
        "DELETE FROM context_chunks WHERE project_id = ?1",
        "DELETE FROM notes WHERE project_id = ?1",
        "DELETE FROM team_agents WHERE project_id = ?1",
        // Agent Mode chats: messages first, they find theirs through the session
        "DELETE FROM agent_messages WHERE session_id IN
             (SELECT id FROM agent_sessions WHERE project_id = ?1)",
        "DELETE FROM agent_sessions WHERE project_id = ?1",
    ] {
        rows += conn.execute(sql, [project_id]).unwrap_or(0);
    }
    for f in folders {
        rows += conn
            .execute("DELETE FROM baseline WHERE folder = ?1", [f])
            .unwrap_or(0);
    }
    let _ = conn.execute_batch("COMMIT");
    // Prompt text is what the user typed; fold the deleted terms out of its
    // index now rather than at some later merge. It is small, so this is cheap.
    let _ = conn.execute(
        "INSERT INTO prompts_fts(prompts_fts) VALUES('optimize')",
        [],
    );
    let _ = conn.pragma_update(None, "secure_delete", "OFF");
    crate::prompt_git::drop_repo(project_id);
    crate::usage_sync::changed();
    rows
}

/// Anything [`wipe_all`] would take: a row in any table, or free pages that
/// can still hold the text of deleted ones.
pub fn has_leftovers(conn: &Connection) -> bool {
    let any_row = |t: &str| {
        conn.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {t})"), [], |r| {
            r.get::<_, bool>(0)
        })
        .unwrap_or(false)
    };
    let free: i64 = conn
        .query_row("PRAGMA freelist_count", [], |r| r.get(0))
        .unwrap_or(0);
    DATA_TABLES.iter().any(|t| any_row(t)) || free > 0
}

/// Empty every table and index and shrink the file - the last project is
/// gone, so nothing in the database belongs to anyone. Unassigned prompts and
/// rows earlier versions orphaned go too.
pub fn wipe_all(conn: &Connection) -> Result<usize, String> {
    conn.execute_batch("BEGIN").map_err(err)?;
    let mut rows = 0;
    let done = (|| -> Result<(), String> {
        for t in DATA_TABLES {
            rows += conn.execute(&format!("DELETE FROM {t}"), []).map_err(err)?;
        }
        // Rows deleted above already left the indexes; what is left is terms
        // of rows removed without their trigger (`context_fts` collected
        // those from every re-index before `upsert` stopped using REPLACE).
        for t in FTS_TABLES {
            conn.execute(&format!("INSERT INTO {t}({t}) VALUES('delete-all')"), [])
                .map_err(err)?;
        }
        Ok(())
    })();
    if let Err(e) = done {
        let _ = conn.execute_batch("ROLLBACK");
        return Err(e);
    }
    conn.execute_batch("COMMIT").map_err(err)?;
    // Rewrite the file so the old pages - and the text in them - are gone,
    // then empty the WAL, which can hold copies of them too.
    conn.execute_batch("VACUUM").map_err(err)?;
    release_memory(conn);
    crate::usage_sync::changed();
    Ok(rows)
}

const EMPTY_NOTE_DELTA: &str = r#"{"ops":[{"insert":"\n"}]}"#;

fn note_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, i64>(0)?.to_string(),
        "projectId": r.get::<_, String>(1)?,
        "title": r.get::<_, String>(2)?,
        "delta": r.get::<_, String>(3)?,
        "text": r.get::<_, String>(4)?,
        "updatedAt": r.get::<_, i64>(5)?,
    }))
}

pub fn create_note(conn: &Connection, project_id: &str) -> Result<Value, String> {
    let at = crate::store::now_ms() as i64;
    conn.execute(
        "INSERT INTO notes(project_id, title, delta, text, updated_at)
         VALUES (?1, '', ?2, '', ?3)",
        params![project_id, EMPTY_NOTE_DELTA, at],
    )
    .map_err(err)?;
    get_note(conn, conn.last_insert_rowid())
}

pub fn list_notes(conn: &Connection, project_id: &str) -> Vec<Value> {
    conn.prepare(
        "SELECT id, title, updated_at FROM notes
         WHERE project_id = ?1 ORDER BY id DESC",
    )
    .and_then(|mut st| {
        let rows = st.query_map([project_id], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?.to_string(),
                "title": r.get::<_, String>(1)?,
                "updatedAt": r.get::<_, i64>(2)?,
            }))
        })?;
        rows.collect()
    })
    .unwrap_or_default()
}

pub fn get_note(conn: &Connection, id: i64) -> Result<Value, String> {
    conn.query_row(
        "SELECT id, project_id, title, delta, text, updated_at FROM notes WHERE id = ?1",
        [id],
        note_row,
    )
    .map_err(|_| "Note not found".into())
}

pub fn save_note(
    conn: &Connection,
    id: i64,
    title: &str,
    delta: &str,
    text: &str,
) -> Result<Value, String> {
    let n = conn
        .execute(
            "UPDATE notes SET title = ?1, delta = ?2, text = ?3, updated_at = ?4 WHERE id = ?5",
            params![title, delta, text, crate::store::now_ms() as i64, id],
        )
        .map_err(err)?;
    if n == 0 {
        return Err("Note not found".into());
    }
    get_note(conn, id)
}

pub fn rename_note(conn: &Connection, id: i64, title: &str) -> Result<Value, String> {
    let n = conn
        .execute(
            "UPDATE notes SET title = ?1, updated_at = ?2 WHERE id = ?3",
            params![title, crate::store::now_ms() as i64, id],
        )
        .map_err(err)?;
    if n == 0 {
        return Err("Note not found".into());
    }
    get_note(conn, id)
}

pub fn delete_note(conn: &Connection, id: i64) -> Result<(), String> {
    let n = conn
        .execute("DELETE FROM notes WHERE id = ?1", [id])
        .map_err(err)?;
    if n == 0 {
        return Err("Note not found".into());
    }
    Ok(())
}

// -- Team agents: named roles ("Frontend Developer") a project's user can @mention --

fn team_agent_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, i64>(0)?.to_string(),
        "projectId": r.get::<_, String>(1)?,
        "name": r.get::<_, String>(2)?,
        "description": r.get::<_, String>(3)?,
        "url": r.get::<_, String>(4)?,
        "model": r.get::<_, String>(5)?,
        "createdAt": r.get::<_, i64>(6)?,
    }))
}

pub fn list_team_agents(conn: &Connection, project_id: &str) -> Vec<Value> {
    conn.prepare(
        "SELECT id, project_id, name, description, url, model, created_at FROM team_agents
         WHERE project_id = ?1 ORDER BY name COLLATE NOCASE",
    )
    .and_then(|mut st| st.query_map([project_id], team_agent_row)?.collect())
    .unwrap_or_default()
}

/// Create (`id` None) or rename one team agent. Names are unique per project.
pub fn save_team_agent(
    conn: &Connection,
    id: Option<i64>,
    project_id: &str,
    name: &str,
    description: &str,
    url: &str,
    // `agent` or `agent:model`, as an agent definition names its model in
    // front matter. Empty leaves the choice to the pipeline.
    model: &str,
) -> Result<Value, String> {
    let name = name.trim();
    let description = description.trim();
    let url = url.trim();
    // A remote agent is reached over the network; anything else is a typo, not a host.
    if !url.is_empty() && !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("A remote agent URL must start with http:// or https://.".into());
    }
    if name.is_empty() {
        return Err("Give the agent a name.".into());
    }
    // Names are typed after `@`; spaces or `@` in a name cannot match back.
    if name.contains('@') || name.contains('\n') {
        return Err("Agent names can't contain @ or line breaks.".into());
    }
    let taken = |e: rusqlite::Error| match e {
        rusqlite::Error::SqliteFailure(f, _)
            if f.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            format!("\"{name}\" is already an agent in this project.")
        }
        e => err(e),
    };
    let id = match id {
        Some(id) => {
            let n = conn
                .execute(
                    "UPDATE team_agents SET name = ?1, description = ?2, url = ?3, model = ?4
                     WHERE id = ?5",
                    params![name, description, url, model, id],
                )
                .map_err(taken)?;
            if n == 0 {
                return Err("Agent not found".into());
            }
            id
        }
        None => {
            conn.execute(
                "INSERT INTO team_agents(project_id, name, description, url, model, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    project_id,
                    name,
                    description,
                    url,
                    model,
                    crate::store::now_ms() as i64
                ],
            )
            .map_err(taken)?;
            conn.last_insert_rowid()
        }
    };
    conn.query_row(
        "SELECT id, project_id, name, description, url, model, created_at FROM team_agents WHERE id = ?1",
        [id],
        team_agent_row,
    )
    .map_err(|_| "Agent not found".into())
}

pub fn delete_team_agent(conn: &Connection, id: i64) -> Result<(), String> {
    let n = conn
        .execute("DELETE FROM team_agents WHERE id = ?1", [id])
        .map_err(err)?;
    if n == 0 {
        return Err("Agent not found".into());
    }
    Ok(())
}

/// Drop baseline snapshots for folders no project owns any more.
pub fn gc_baselines(conn: &Connection, owned: &[String]) -> usize {
    let all: Vec<String> = conn
        .prepare("SELECT DISTINCT folder FROM baseline")
        .and_then(|mut st| {
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<Vec<String>, _>>()
        })
        .unwrap_or_default();
    let stale: Vec<String> = all
        .into_iter()
        .filter(|f| !owned.iter().any(|o| o == f))
        .collect();
    let mut rows = 0;
    for f in &stale {
        rows += conn
            .execute("DELETE FROM baseline WHERE folder = ?1", [f])
            .unwrap_or(0);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(conn: &Connection, project: &str, folder: &str) {
        // distinct text per project: same source+text within 3s coalesces
        insert(conn, project, project, "cursor", 1, None, Some(folder)).unwrap();
        conn.execute(
            "INSERT INTO changes(prompt_id, project_id, folder, path, before, after)
             VALUES (1, ?1, ?2, 'a.rs', 'x', 'y')",
            params![project, folder],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO context_files(project_id, path, content, at) VALUES (?1, 'a.rs', 'x', 1)",
            [project],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO baseline(folder, path, content) VALUES (?1, 'a.rs', 'x')",
            [folder],
        )
        .unwrap();
    }

    fn counts(conn: &Connection) -> (i64, i64, i64, i64) {
        let n = |t: &str| {
            conn.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
        };
        (
            n("prompts"),
            n("changes"),
            n("context_files"),
            n("baseline"),
        )
    }

    /// Deleting a project leaves nothing behind in any table.
    #[test]
    fn delete_project_leaves_nothing() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        seed(&conn, "gone", "/code/gone");
        seed(&conn, "kept", "/code/kept");
        assert_eq!(counts(&conn), (2, 2, 2, 2));

        let removed = delete_project_data(&conn, "gone", &["/code/gone".to_string()]);
        assert!(removed >= 4, "every table contributed, got {removed}");
        // the other project is untouched
        assert_eq!(counts(&conn), (1, 1, 1, 1));
        let folder: String = conn
            .query_row("SELECT folder FROM baseline", [], |r| r.get(0))
            .unwrap();
        assert_eq!(folder, "/code/kept");
    }

    fn count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    /// What Agent Mode and the Team tab keep for a project.
    fn seed_agent_rows(conn: &Connection, project: &str) {
        let session = format!("s-{project}");
        conn.execute(
            "INSERT INTO agent_sessions(id, project_id, folder, title, created_at, updated_at)
             VALUES (?1, ?2, '/w', 'chat', 1, 1)",
            params![session, project],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agent_messages(id, session_id, role, parts, created_at)
             VALUES (?1, ?2, 'user', '[]', 1)",
            params![format!("m-{project}"), session],
        )
        .unwrap();
        save_team_agent(conn, None, project, "Reviewer", "reviews", "", "").unwrap();
        let note = create_note(conn, project).unwrap();
        let note_id: i64 = note["id"].as_str().unwrap().parse().unwrap();
        save_note(conn, note_id, "Plan", "{}", "secret plan").unwrap();
    }

    /// Chats, their messages and team agents go with the project too - they
    /// used to stay, and the next re-index put the chats back in the index.
    #[test]
    fn delete_project_takes_agent_chats_and_team() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        seed_agent_rows(&conn, "gone");
        seed_agent_rows(&conn, "kept");

        delete_project_data(&conn, "gone", &[]);
        for table in ["agent_sessions", "agent_messages", "team_agents", "notes"] {
            assert_eq!(
                count(&conn, table),
                1,
                "{table}: only the kept project's row"
            );
        }
        let left: String = conn
            .query_row("SELECT project_id FROM agent_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, "kept");
        assert_eq!(count(&conn, "agent_messages"), 1);
    }

    /// The last project gone: every table, every index and the orphans an
    /// earlier build left (unassigned prompts, stale FTS entries) are emptied.
    #[test]
    fn wipe_all_leaves_an_empty_database() {
        let dir = std::env::temp_dir().join(format!("op-wipe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // a file, not memory: VACUUM and the WAL are part of what is tested
        let conn = Connection::open(dir.join("prompts.db")).unwrap();
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        init_schema(&conn).unwrap();
        seed(&conn, "p1", "/code/p1");
        seed_agent_rows(&conn, "p1");
        insert(
            &conn,
            "__unassigned__",
            "loose prompt",
            "cursor",
            5,
            None,
            None,
        )
        .unwrap();
        put(
            &conn,
            "p1",
            "/code/p1/big.rs",
            &"fn filler() {}\n".repeat(2_000),
        );
        // what REPLACE used to leave: an FTS entry whose row is gone
        conn.execute(
            "INSERT INTO context_fts(rowid, path, content) VALUES (999, '/ghost.rs', 'ghost')",
            [],
        )
        .unwrap();

        assert!(has_leftovers(&conn));
        wipe_all(&conn).unwrap();
        assert!(!has_leftovers(&conn), "nothing for a startup wipe to redo");
        for table in DATA_TABLES {
            assert_eq!(count(&conn, table), 0, "{table} not empty");
        }
        for fts in FTS_TABLES {
            let terms: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {fts}_data"), [], |r| {
                    r.get(0)
                })
                .unwrap();
            // FTS5 keeps a structure record or two even when empty
            assert!(terms <= 2, "{fts} still holds {terms} index rows");
        }
        let free: i64 = conn
            .query_row("PRAGMA freelist_count", [], |r| r.get(0))
            .unwrap();
        assert_eq!(free, 0, "vacuumed: no free pages holding old text");
        // the schema is still there for the next project
        insert(&conn, "p2", "fresh start", "cursor", 6, None, None).unwrap();
        assert_eq!(count(&conn, "prompts"), 1);

        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `upsert` updates in place, so the FTS mirror holds one copy per file.
    #[test]
    fn reindexing_a_file_leaves_no_stale_fts_entry() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        for body in ["first version", "second version", "third version"] {
            crate::context::upsert(&conn, "p1", "/src/a.rs", body).unwrap();
        }
        let docs: i64 = conn
            .query_row("SELECT COUNT(*) FROM context_fts_docsize", [], |r| r.get(0))
            .unwrap();
        assert_eq!(docs, 1, "one indexed copy of one file");
        delete_project_data(&conn, "p1", &[]);
        let docs: i64 = conn
            .query_row("SELECT COUNT(*) FROM context_fts_docsize", [], |r| r.get(0))
            .unwrap();
        assert_eq!(docs, 0, "and deleting the project takes it out");
    }

    fn put(conn: &Connection, project: &str, path: &str, content: &str) {
        conn.execute(
            "INSERT INTO context_files(project_id, path, content, at) VALUES (?1, ?2, ?3, 1)
             ON CONFLICT(project_id, path) DO UPDATE SET content = excluded.content",
            params![project, path, content],
        )
        .unwrap();
        replace_chunks(conn, project, path, content).unwrap();
    }

    /// Path beats body; the index tracks edits.
    #[test]
    fn ranks_by_path_then_body() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        put(
            &conn,
            "p1",
            "/src/login_form.tsx",
            "export function Form() {}",
        );
        put(
            &conn,
            "p1",
            "/src/notes.md",
            "the login flow is described here, login login",
        );
        put(&conn, "p1", "/src/unrelated.rs", "fn helper() {}");
        // another project's file must never surface
        put(&conn, "p2", "/other/login.ts", "login");

        let hits = rank_context_files(&conn, "p1", "fix the login form validation", 5);
        let paths: Vec<&str> = hits.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths[0], "/src/login_form.tsx", "path match outranks body");
        assert!(paths.contains(&"/src/notes.md"));
        assert!(!paths.contains(&"/src/unrelated.rs"), "no term, no hit");
        assert!(
            !paths.iter().any(|p| p.starts_with("/other")),
            "project-scoped"
        );

        // the chunk index tracks an edit and a delete
        put(
            &conn,
            "p1",
            "/src/login_form.tsx",
            "export function Renamed() {}",
        );
        let (_, body) = &rank_context_files(&conn, "p1", "login form", 5)[0];
        assert!(body.contains("Renamed"), "update reindexed, got {body:?}");
        conn.execute(
            "DELETE FROM context_chunks WHERE path = '/src/login_form.tsx'",
            [],
        )
        .unwrap();
        assert!(!rank_context_files(&conn, "p1", "login form", 5)
            .iter()
            .any(|(p, _)| p.contains("login_form")));

        // a draft with nothing to match on retrieves nothing rather than noise
        assert!(rank_context_files(&conn, "p1", "do it", 5).is_empty());

        // filler words are not the request: they never pull a file in
        put(
            &conn,
            "p1",
            "/src/prose.md",
            "please make this with that thing",
        );
        assert!(rank_context_files(&conn, "p1", "please make this like that", 5).is_empty());
        let hits = rank_context_files(&conn, "p1", "please make this login thing better", 5);
        assert!(hits.iter().any(|(p, _)| p == "/src/notes.md"));
        assert!(hits.iter().all(|(p, _)| p != "/src/prose.md"));
    }

    /// Big files return the matching chunk, not the file head.
    #[test]
    fn ranks_the_relevant_chunk_of_a_big_file() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        // 300 lines of filler with the payload buried near the end
        let mut big = String::new();
        for i in 0..300 {
            big.push_str(&format!("fn filler_{i}() {{}}\n"));
        }
        big.push_str("fn validate_login_password(form: &Form) {}\n");
        put(&conn, "p1", "/src/huge.rs", &big);

        let chunks = chunk_lines(&big);
        assert!(chunks.len() > 1, "a 300-line file must split");
        assert!(chunks.iter().all(|c| c.len() <= CHUNK_MAX_CHARS + 200));
        assert_eq!(chunks.join(""), big, "chunks reassemble the file exactly");
        assert_eq!(
            chunk_lines(""),
            vec![""],
            "empty file keeps a path-searchable row"
        );

        let hits = rank_context_files(&conn, "p1", "validate the login password", 5);
        assert_eq!(hits.len(), 1);
        let (_, excerpt) = &hits[0];
        assert!(
            excerpt.contains("validate_login_password"),
            "payload chunk included"
        );
        assert!(
            excerpt.len() < big.len(),
            "excerpt ({}) must not be the whole file ({})",
            excerpt.len(),
            big.len()
        );
    }

    /// Recent changes win a near-tie; the bonus never conjures a non-match.
    #[test]
    fn recency_breaks_ties_without_injecting() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        // identical bodies → identical BM25; recency is the only difference
        put(&conn, "p1", "/src/a_login.rs", "fn login() {}");
        put(&conn, "p1", "/src/b_login.rs", "fn login() {}");
        put(&conn, "p1", "/src/untouched.rs", "fn other() {}");
        conn.execute(
            "INSERT INTO changes(prompt_id, project_id, path, before, after)
             VALUES (1, 'p1', '/src/b_login.rs', 'x', 'y')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO changes(prompt_id, project_id, path, before, after)
             VALUES (1, 'p1', '/src/untouched.rs', 'x', 'y')",
            [],
        )
        .unwrap();

        let hits = rank_context_files(&conn, "p1", "fix the login flow", 5);
        let paths: Vec<&str> = hits.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths[0], "/src/b_login.rs", "recently-changed wins the tie");
        assert!(
            !paths.contains(&"/src/untouched.rs"),
            "recency alone must not inject a non-matching file"
        );
    }

    /// GC drops baselines for folders no project owns.
    #[test]
    fn gc_drops_only_unowned_baselines() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        for f in ["/code/live", "/code/paused", "/code/orphan", "/code/old"] {
            conn.execute(
                "INSERT INTO baseline(folder, path, content) VALUES (?1, 'a.rs', 'x')",
                [f],
            )
            .unwrap();
        }
        // A paused project still owns its folder; dropping it would rescan the whole tree.
        let owned = ["/code/live".to_string(), "/code/paused".to_string()];
        assert_eq!(gc_baselines(&conn, &owned), 2);
        let left: Vec<String> = conn
            .prepare("SELECT folder FROM baseline ORDER BY folder")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(left, ["/code/live", "/code/paused"]);
        assert_eq!(gc_baselines(&conn, &owned), 0, "idempotent");
    }

    /// Agent Mode names the row it just wrote so the chat can show its diff;
    /// `insert` only reports *whether* it stored, so the id comes from the conn.
    #[test]
    fn last_insert_rowid_names_the_prompt_just_stored() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        assert!(insert(
            &conn,
            "p1",
            "ship the thing",
            "agent",
            1,
            None,
            Some("/code")
        )
        .unwrap());
        let id = conn.last_insert_rowid();
        let text: String = conn
            .query_row("SELECT text FROM prompts WHERE id = ?1", [id], |r| r.get(0))
            .unwrap();
        assert_eq!(text, "ship the thing");
    }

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

    #[test]
    fn notes_are_scoped_to_project() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        let a = create_note(&conn, "p1").unwrap();
        let _b = create_note(&conn, "p1").unwrap();
        let _c = create_note(&conn, "p2").unwrap();
        assert_eq!(a["title"], "");
        assert_eq!(a["text"], "");
        assert_eq!(a["projectId"], "p1");
        let list = list_notes(&conn, "p1");
        assert_eq!(list.len(), 2);
        assert_eq!(list_notes(&conn, "p2").len(), 1);
        assert!(list_notes(&conn, "none").is_empty());
        // created order: newest note stays at the top, clicks do not reshuffle
        let first: i64 = list[0]["id"].as_str().unwrap().parse().unwrap();
        let second: i64 = list[1]["id"].as_str().unwrap().parse().unwrap();
        assert!(first > second);
    }

    #[test]
    fn save_note_updates_fields() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        let created = create_note(&conn, "p1").unwrap();
        let id: i64 = created["id"].as_str().unwrap().parse().unwrap();
        conn.execute("UPDATE notes SET updated_at = 1 WHERE id = ?1", [id])
            .unwrap();
        let saved = save_note(
            &conn,
            id,
            "Todo",
            r#"{"ops":[{"insert":"- [ ] ship\n"}]}"#,
            "- [ ] ship",
        )
        .unwrap();
        assert_eq!(saved["title"], "Todo");
        assert_eq!(saved["text"], "- [ ] ship");
        assert!(saved["delta"].as_str().unwrap().contains("ship"));
        assert!(saved["updatedAt"].as_i64().unwrap() > 1);
        let got = get_note(&conn, id).unwrap();
        assert_eq!(got["title"], "Todo");
        assert_eq!(got["projectId"], "p1");
    }

    #[test]
    fn delete_note_removes_row() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        let created = create_note(&conn, "p1").unwrap();
        let id: i64 = created["id"].as_str().unwrap().parse().unwrap();
        delete_note(&conn, id).unwrap();
        assert!(get_note(&conn, id).is_err());
        assert!(list_notes(&conn, "p1").is_empty());
        assert!(delete_note(&conn, id).is_err());
    }

    #[test]
    fn prompt_stamp_counts_one_project() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        seed(&conn, "p", "/code/p");
        assert_eq!(prompt_stamp(&conn, "p").unwrap(), "1:1:0:1:0:0");
        assert_eq!(prompt_stamp(&conn, "other").unwrap(), "0:0:0:0:0:0");
        // The turn ending moves the stamp, so an open diff reloads its final rows.
        conn.execute("UPDATE prompts SET sealed = 1", []).unwrap();
        assert_eq!(prompt_stamp(&conn, "p").unwrap(), "1:1:0:1:0:1");
    }

    #[test]
    fn delete_project_removes_its_notes() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        create_note(&conn, "gone").unwrap();
        create_note(&conn, "kept").unwrap();
        delete_project_data(&conn, "gone", &[]);
        assert!(list_notes(&conn, "gone").is_empty());
        assert_eq!(list_notes(&conn, "kept").len(), 1);
    }
}

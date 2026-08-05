//! SQLite prompt store (`~/.openprompt/prompts.db`) with an FTS5 index.
//!
//! Replaces the per-project `prompts` arrays that used to live in store.json:
//! a capture is one INSERT instead of a full-file rewrite, which stays fast at
//! millions of rows. store.json keeps projects and settings.
//!
//! ponytail: `prompts_fts` is still maintained by triggers but nothing queries
//! it since Enhance moved to reading the context file. Kept because the UI's
//! client-side prompt search is the obvious thing to move onto it; drop the
//! table and its triggers if that never happens.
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
        -- part of a big file instead of its first N chars. `embedding` is a
        -- little-endian f32 vector (see embed.rs), NULL until the model runs.
        CREATE TABLE IF NOT EXISTS context_chunks(
            id INTEGER PRIMARY KEY,
            project_id TEXT NOT NULL,
            path TEXT NOT NULL,
            seq INTEGER NOT NULL,
            content TEXT NOT NULL,
            embedding BLOB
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
        -- OF path, content: writing an embedding must not churn the text index
        CREATE TRIGGER IF NOT EXISTS context_chunks_au
            AFTER UPDATE OF path, content ON context_chunks BEGIN
            INSERT INTO chunks_fts(chunks_fts, rowid, path, content)
                VALUES ('delete', old.id, old.path, old.content);
            INSERT INTO chunks_fts(rowid, path, content)
                VALUES (new.id, new.path, new.content);
        END;",
    )
    .map_err(err)?;
    // A database that already had context_files rows gets an empty index — the
    // triggers only cover writes from here on — so backfill once.
    //
    // Gated on user_version, not on a row count: `COUNT(*)` against an
    // external-content FTS5 table reads the *content* table, so it reports
    // every row while the index itself is still empty. That check silently
    // never fired, and retrieval returned nothing at all.
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap_or(0);
    if version < 1 {
        conn.execute("INSERT INTO context_fts(context_fts) VALUES('rebuild')", [])
            .map_err(err)?;
        conn.pragma_update(None, "user_version", 1).map_err(err)?;
    }
    if version < 2 {
        // chunk whatever was indexed before chunks existed, so retrieval
        // doesn't go dark until the next reindex; fresh DBs no-op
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
        // Until capture::parse learned to drop them, OpenPrompt's own asks to
        // the Claude CLI came back through the transcript watcher as user
        // prompts. Delete what already landed, so the work log and the
        // generated context file stop quoting our instructions at the user.
        // Their `changes` rows go too — the file edits belong to whatever the
        // agent did for that ask, not to anything the user asked for.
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
    // older DBs: add columns; errors mean they already exist
    let _ = conn.execute(
        "ALTER TABLE prompts ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute("ALTER TABLE prompts ADD COLUMN folder TEXT", []);
    let _ = conn.execute("ALTER TABLE changes ADD COLUMN folder TEXT", []);
    // the git branch and commit the prompt was typed on (see git.rs); NULL for
    // prompts captured before this, and for folders that aren't repositories
    let _ = conn.execute("ALTER TABLE prompts ADD COLUMN branch TEXT", []);
    let _ = conn.execute("ALTER TABLE prompts ADD COLUMN commit_sha TEXT", []);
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
///
/// The branch and commit are read here rather than passed in: "which branch was
/// this typed on" is only true at capture time, and every capture path (IDE
/// transcripts, MCP, Enhance) goes through this one function.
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
        "INSERT INTO prompts(project_id, text, source, at, folder, branch, commit_sha)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![project_id, text, source, at as i64, folder, branch, sha],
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
                      WHERE c.prompt_id = prompts.id AND c.reverted = 1),
                    folder, branch, commit_sha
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
                  WHERE c.prompt_id = prompts.id AND c.reverted = 1),
                folder, branch, commit_sha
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

/// Chunk size: enough lines to carry a whole function, small enough that a
/// hit points at the relevant part of a big file rather than all of it.
const CHUNK_LINES: usize = 50;
/// …and a char ceiling so minified/long-line files can't produce huge chunks.
const CHUNK_MAX_CHARS: usize = 2_500;
/// Candidates each retrieval arm (BM25, vector) feeds into the fusion.
const ARM_CANDIDATES: usize = 50;
/// Reciprocal-rank-fusion constant — the standard 60 from the RRF paper.
const RRF_K: f64 = 60.0;
/// Recency bonus ≈ half a top rank: enough to break near-ties toward files
/// the user's prompts just touched, never enough to bury a strong text match.
const RECENT_BONUS: f64 = 0.5 / (RRF_K + 1.0);
/// Change rows consulted for that bonus.
const RECENT_CHANGES: usize = 30;
/// Chunks of one file stitched into its excerpt.
const CHUNKS_PER_FILE: usize = 3;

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
        // an empty file still gets one (empty) chunk so its path stays
        // searchable — the fts `path` column only exists on chunk rows
        out.push(String::new());
    }
    out
}

/// Replace the chunk rows for one file. The fts triggers keep `chunks_fts`
/// in step; embeddings start NULL and are filled by [`crate::embed`].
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

/// Paths this project's latest prompts touched — the recency signal for
/// ranking, newest changes first.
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

/// Indexed files of one project ranked against `draft`, best first. Each hit
/// is `(path, excerpt)` — the file's best-matching chunks in file order, not
/// the whole file.
///
/// Three signals, fused by reciprocal rank: BM25 over ~50-line chunks (`path`
/// weighted 10× the body), cosine similarity against chunk embeddings when
/// `query_vec` is available (see [`crate::embed`]), and a small bonus for
/// files the project's recent prompts changed. Recency only boosts chunks
/// that already matched — it must never inject an unrelated file.
pub fn rank_context_files(
    conn: &Connection,
    project_id: &str,
    draft: &str,
    query_vec: Option<&[f32]>,
    limit: usize,
) -> Vec<(String, String)> {
    // >3 chars keeps "the"/"fix" from matching everything; quoting makes any
    // user text valid FTS5 syntax rather than a query-language injection
    let toks: std::collections::HashSet<String> = draft
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 3)
        .map(|w| format!("\"{w}\""))
        .collect();
    if toks.is_empty() {
        return vec![];
    }
    let query = toks.into_iter().collect::<Vec<_>>().join(" OR ");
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

    // ponytail: brute-force cosine over every stored vector — a project is a
    // few thousand chunks at most; an ANN index earns its keep never, here.
    let by_vec: Vec<i64> = query_vec
        .map(|q| {
            let mut scored: Vec<(f32, i64)> = conn
                .prepare(
                    "SELECT id, embedding FROM context_chunks
                     WHERE project_id = ?1 AND embedding IS NOT NULL",
                )
                .and_then(|mut st| {
                    let rows = st.query_map([project_id], |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
                    })?;
                    rows.collect::<Result<Vec<_>, _>>()
                })
                .unwrap_or_default()
                .into_iter()
                .map(|(id, blob)| (crate::embed::dot(q, &crate::embed::from_blob(&blob)), id))
                .collect();
            // zero/negative cosine = unrelated; giving it rank credit lets a
            // symmetric pair of files cancel each other out in the fusion
            scored.retain(|(s, _)| *s > 0.0);
            scored.sort_by(|a, b| b.0.total_cmp(&a.0));
            scored.truncate(ARM_CANDIDATES);
            scored.into_iter().map(|(_, id)| id).collect()
        })
        .unwrap_or_default();

    let mut score: std::collections::HashMap<i64, f64> = std::collections::HashMap::new();
    for arm in [&bm25, &by_vec] {
        for (rank, id) in arm.iter().enumerate() {
            *score.entry(*id).or_default() += 1.0 / (RRF_K + rank as f64 + 1.0);
        }
    }
    if score.is_empty() {
        return vec![];
    }

    // chunk meta for the candidates only — never the whole project's text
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
    for (id, s) in score.iter_mut() {
        if meta.get(id).is_some_and(|(path, ..)| recent.contains(path)) {
            *s += RECENT_BONUS;
        }
    }

    let mut ranked: Vec<(i64, f64)> = score.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));

    // group chunks under their file: best chunk decides the file's position
    let mut order: Vec<String> = vec![];
    let mut per_file: std::collections::HashMap<String, Vec<i64>> =
        std::collections::HashMap::new();
    for (id, _) in ranked {
        let Some((path, ..)) = meta.get(&id) else { continue };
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
            ids.sort_by_key(|id| meta[id].1); // stitch in file order
            let mut body = String::new();
            let mut prev_seq = -2i64;
            for id in ids {
                let (_, seq, content) = &meta[&id];
                if prev_seq >= 0 && seq - prev_seq > 1 {
                    body.push_str("\n…\n"); // a gap: chunks aren't adjacent
                }
                body.push_str(content);
                prev_seq = *seq;
            }
            (path, body)
        })
        .collect()
}

/// Everything a project owns, across every table. `folders` is the project's
/// folder list, read *before* it leaves store.json — the baseline table is
/// keyed by folder, so once the project is gone there is nothing left to
/// identify its snapshots by.
///
/// The baseline used to be left behind on purpose ("per-folder, not
/// per-project — they stay valid"), which was true when folders were global.
/// Since folders belong to projects it just leaks: a full text snapshot of
/// every file, kept forever. That one comment cost 260 MB on the author's
/// machine before anyone noticed.
pub fn delete_project_data(conn: &Connection, project_id: &str, folders: &[String]) -> usize {
    let mut rows = 0;
    for sql in [
        "DELETE FROM prompts WHERE project_id = ?1",
        "DELETE FROM changes WHERE project_id = ?1",
        "DELETE FROM context_files WHERE project_id = ?1",
        "DELETE FROM context_chunks WHERE project_id = ?1",
    ] {
        rows += conn.execute(sql, [project_id]).unwrap_or(0);
    }
    for f in folders {
        rows += conn
            .execute("DELETE FROM baseline WHERE folder = ?1", [f])
            .unwrap_or(0);
    }
    rows
}

/// Drop baseline snapshots for folders no project owns any more — the arrears
/// of every folder ever pointed at a project and later removed.
///
/// `owned` must include **paused** projects: pausing is temporary, and dropping
/// a paused project's baseline would make the first scan after resuming report
/// the whole tree as changed.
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
            conn.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        (n("prompts"), n("changes"), n("context_files"), n("baseline"))
    }

    /// Deleting a project must leave nothing behind in any table — the baseline
    /// especially, which holds a full text snapshot per file and used to be
    /// kept on purpose.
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

    fn put(conn: &Connection, project: &str, path: &str, content: &str) {
        conn.execute(
            "INSERT OR REPLACE INTO context_files(project_id, path, content, at)
             VALUES (?1, ?2, ?3, 1)",
            params![project, path, content],
        )
        .unwrap();
        replace_chunks(conn, project, path, content).unwrap();
    }

    /// Retrieval is what decides which code reaches the model, so the ordering
    /// rule — path beats body — has to hold, and the index has to track edits.
    #[test]
    fn ranks_by_path_then_body() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        put(&conn, "p1", "/src/login_form.tsx", "export function Form() {}");
        put(&conn, "p1", "/src/notes.md", "the login flow is described here, login login");
        put(&conn, "p1", "/src/unrelated.rs", "fn helper() {}");
        // another project's file must never surface
        put(&conn, "p2", "/other/login.ts", "login");

        let hits = rank_context_files(&conn, "p1", "fix the login form validation", None, 5);
        let paths: Vec<&str> = hits.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths[0], "/src/login_form.tsx", "path match outranks body");
        assert!(paths.contains(&"/src/notes.md"));
        assert!(!paths.contains(&"/src/unrelated.rs"), "no term, no hit");
        assert!(!paths.iter().any(|p| p.starts_with("/other")), "project-scoped");

        // the chunk index tracks an edit and a delete
        put(&conn, "p1", "/src/login_form.tsx", "export function Renamed() {}");
        let (_, body) = &rank_context_files(&conn, "p1", "login form", None, 5)[0];
        assert!(body.contains("Renamed"), "update reindexed, got {body:?}");
        conn.execute(
            "DELETE FROM context_chunks WHERE path = '/src/login_form.tsx'",
            [],
        )
        .unwrap();
        assert!(!rank_context_files(&conn, "p1", "login form", None, 5)
            .iter()
            .any(|(p, _)| p.contains("login_form")));

        // a draft with nothing to match on retrieves nothing rather than noise
        assert!(rank_context_files(&conn, "p1", "do it", None, 5).is_empty());
    }

    /// Big files come back as the matching chunk, not the file head — the
    /// whole point of chunking.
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
        assert_eq!(chunk_lines(""), vec![""], "empty file keeps a path-searchable row");

        let hits = rank_context_files(&conn, "p1", "validate the login password", None, 5);
        assert_eq!(hits.len(), 1);
        let (_, excerpt) = &hits[0];
        assert!(excerpt.contains("validate_login_password"), "payload chunk included");
        assert!(
            excerpt.len() < big.len(),
            "excerpt ({}) must not be the whole file ({})",
            excerpt.len(),
            big.len()
        );
    }

    /// A file the project's recent prompts changed wins a near-tie, and the
    /// bonus never conjures a file that didn't match the draft at all.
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

        let hits = rank_context_files(&conn, "p1", "fix the login flow", None, 5);
        let paths: Vec<&str> = hits.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths[0], "/src/b_login.rs", "recently-changed wins the tie");
        assert!(
            !paths.contains(&"/src/untouched.rs"),
            "recency alone must not inject a non-matching file"
        );
    }

    /// With embeddings present, the vector arm reorders what BM25 alone can't
    /// tell apart; without a query vector the same call still works.
    #[test]
    fn vector_arm_breaks_bm25_ties() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        put(&conn, "p1", "/src/auth.rs", "fn login() {}");
        put(&conn, "p1", "/src/menu.rs", "fn login() {}");
        let set = |path: &str, v: &[f32]| {
            conn.execute(
                "UPDATE context_chunks SET embedding = ?1 WHERE path = ?2",
                params![crate::embed::to_blob(v), path],
            )
            .unwrap();
        };
        set("/src/auth.rs", &[1.0, 0.0]);
        set("/src/menu.rs", &[0.0, 1.0]);

        let q = [1.0f32, 0.0];
        let hits = rank_context_files(&conn, "p1", "fix the login flow", Some(&q), 5);
        assert_eq!(hits[0].0, "/src/auth.rs", "closer vector wins the tie");
        // flipped query flips the order — the arm is live, not decorative
        let q = [0.0f32, 1.0];
        let hits = rank_context_files(&conn, "p1", "fix the login flow", Some(&q), 5);
        assert_eq!(hits[0].0, "/src/menu.rs");
    }

    /// The sweep for folders that stopped being owned some other way — removed
    /// from a project, or deleted while the app was closed.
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
        // a paused project still *owns* its folder, so it must be passed in as
        // owned — dropping it would make the first scan after resuming report
        // the entire tree as changed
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
}

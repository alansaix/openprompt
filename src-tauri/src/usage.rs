//! The Usage tab: how each AI tool was used to build a project, per pit batch.
//!
//! Tokens come from `prompt_usage`, which the transcript watcher fills from
//! each tool's own usage lines (`capture/tokens.rs`). Code comes from the
//! prompt-attributed `changes` rows (`track.rs`), counted into lines
//! added/removed once and cached on the row. The batch and commit are pit's
//! own (`pit.rs`). Git is not read: pit and git are kept apart.
//!
//! The report is every prompt of the project as a compact row, so the page can
//! slice by time range and tool without asking again.

use std::collections::HashMap;

use rusqlite::{params, Connection};
use serde_json::{json, Value};

/// Tokens a turn billed, split the way the providers bill them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tokens {
    /// Input not served from the prompt cache.
    pub input: u64,
    /// Output, reasoning included.
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Model calls the turn made.
    pub requests: u64,
}

impl Tokens {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0 && self.requests == 0
    }

    pub fn add(&mut self, o: &Tokens) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
        self.requests += o.requests;
    }

    /// Field by field, floored at zero: what `self` has on top of `o`.
    pub fn minus(&self, o: &Tokens) -> Tokens {
        Tokens {
            input: self.input.saturating_sub(o.input),
            output: self.output.saturating_sub(o.output),
            cache_read: self.cache_read.saturating_sub(o.cache_read),
            cache_write: self.cache_write.saturating_sub(o.cache_write),
            requests: self.requests.saturating_sub(o.requests),
        }
    }

    pub fn max(&self, o: &Tokens) -> Tokens {
        Tokens {
            input: self.input.max(o.input),
            output: self.output.max(o.output),
            cache_read: self.cache_read.max(o.cache_read),
            cache_write: self.cache_write.max(o.cache_write),
            requests: self.requests.max(o.requests),
        }
    }
}

/// Lines added and removed between two versions of a file (`None` = absent).
///
/// The shared head and tail are cut off first; inside the changed middle a
/// line present on both sides counts as kept wherever it moved to. That is a
/// shade under what a full diff reports for reordered code, which suits a
/// usage figure better than a slow exact diff of every file ever touched.
pub fn line_counts(before: Option<&str>, after: Option<&str>) -> (u64, u64) {
    let a: Vec<&str> = before.map(|s| s.lines().collect()).unwrap_or_default();
    let b: Vec<&str> = after.map(|s| s.lines().collect()).unwrap_or_default();
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a, b) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut pool: HashMap<&str, usize> = HashMap::new();
    for l in a {
        *pool.entry(l).or_default() += 1;
    }
    let mut added = 0u64;
    for l in b {
        match pool.get_mut(l) {
            Some(n) if *n > 0 => *n -= 1,
            _ => added += 1,
        }
    }
    let kept = b.len() as u64 - added;
    (added, a.len() as u64 - kept)
}

/// Count the lines of every change row of the project not counted yet.
/// One file's text in memory at a time; only the counts are collected.
pub(crate) fn fill_line_counts(conn: &Connection, project_id: &str) {
    let counted: Vec<(i64, u64, u64)> = conn
        .prepare(
            "SELECT c.id, c.before, c.after FROM changes c
             JOIN prompts p ON p.id = c.prompt_id
             WHERE p.project_id = ?1 AND c.added IS NULL",
        )
        .and_then(|mut st| {
            let rows = st.query_map([project_id], |r| {
                let (added, removed) = line_counts(
                    r.get::<_, Option<String>>(1)?.as_deref(),
                    r.get::<_, Option<String>>(2)?.as_deref(),
                );
                Ok((r.get::<_, i64>(0)?, added, removed))
            })?;
            rows.collect()
        })
        .unwrap_or_default();
    if counted.is_empty() || conn.execute_batch("BEGIN").is_err() {
        return;
    }
    for (id, added, removed) in counted {
        let _ = conn.execute(
            "UPDATE changes SET added = ?1, removed = ?2 WHERE id = ?3",
            params![added as i64, removed as i64, id],
        );
    }
    let _ = conn.execute_batch("COMMIT");
}

struct PromptRow {
    id: i64,
    source: String,
    at: i64,
    text: String,
    folder: Option<String>,
    model: Option<String>,
    tokens: Tokens,
    /// A usage row exists: the tool reports tokens for this prompt.
    tallied: bool,
    /// The name of the pit batch it is in; None is the project's main.
    batch: Option<String>,
    /// The pit commit it is in; None = not committed.
    commit: Option<String>,
}

struct FileRow {
    folder: Option<String>,
    path: String,
    added: i64,
    removed: i64,
    reverted: bool,
}

/// Keys the same folder the same way however a transcript spelled it.
fn key(folder: &str) -> String {
    crate::paths::folder_key(folder)
}

/// Index of the project folder that is `path` or contains it.
///
/// A prompt typed in `repo/docs` belongs to `repo`, not to a new folder. The
/// longest match wins, so `repo/pkg` is not claimed by `repo`.
fn project_folder(path: &str, folders: &[String]) -> Option<usize> {
    let path = key(path);
    let mut best: Option<(usize, usize)> = None;
    for (i, folder) in folders.iter().enumerate() {
        let folder = key(folder);
        let inside = path == folder || path.starts_with(&format!("{folder}/"));
        if inside && best.is_none_or(|(n, _)| folder.len() > n) {
            best = Some((folder.len(), i));
        }
    }
    best.map(|(_, i)| i)
}

/// When a project's usage last started over on this device (epoch ms; 0 =
/// never): its own reset, or one of the whole device that an earlier version
/// made, whichever is later. Only prompts captured from then on count in the
/// Usage tab. The prompts themselves stay: capture history, diffs and revert
/// are not usage.
pub fn counted_from(project: &str) -> i64 {
    let store = crate::store::read_store();
    let own = store["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["id"].as_str() == Some(project))
        .and_then(|p| p["usageResetAt"].as_i64())
        .unwrap_or(0);
    own.max(store["settings"]["usageResetAt"].as_i64().unwrap_or(0))
}

/// Count a project's usage from `at` (epoch ms) on. Never moves back: a
/// later reset wins.
pub fn count_from(project: &str, at: i64) -> Result<(), String> {
    crate::store::update(|s| {
        let p = s["projects"]
            .as_array_mut()
            .and_then(|a| a.iter_mut().find(|p| p["id"].as_str() == Some(project)))
            .ok_or("That project is not on this device.")?;
        let had = p["usageResetAt"].as_i64().unwrap_or(0);
        p["usageResetAt"] = json!(had.max(at));
        Ok(())
    })
}

/// Everything the Usage tab shows for one project, since usage last started over.
pub fn report(conn: &Connection, project_id: &str) -> Value {
    report_since(conn, project_id, counted_from(project_id))
}

/// [`report`], counting only prompts captured at or after `from_ms` (epoch ms).
pub fn report_since(conn: &Connection, project_id: &str, from_ms: i64) -> Value {
    fill_line_counts(conn, project_id);

    let prompts: Vec<PromptRow> = conn
        .prepare(
            "SELECT p.id, p.source, p.at, substr(p.text, 1, 240), p.folder, u.model,
                    COALESCE(u.input, 0), COALESCE(u.output, 0),
                    COALESCE(u.cache_read, 0), COALESCE(u.cache_write, 0),
                    COALESCE(u.requests, 0), u.prompt_id IS NOT NULL,
                    (SELECT b.title FROM batches b WHERE b.id = p.batch_id), p.pit_commit
             FROM prompts p LEFT JOIN prompt_usage u ON u.prompt_id = p.id
             WHERE p.project_id = ?1 AND p.at >= ?2 ORDER BY p.at, p.id",
        )
        .and_then(|mut st| {
            let rows = st.query_map(rusqlite::params![project_id, from_ms], |r| {
                let n = |i: usize| r.get::<_, i64>(i).map(|v| v.max(0) as u64);
                Ok(PromptRow {
                    id: r.get(0)?,
                    source: r.get(1)?,
                    at: r.get(2)?,
                    text: r.get(3)?,
                    folder: r.get(4)?,
                    model: r.get(5)?,
                    tokens: Tokens {
                        input: n(6)?,
                        output: n(7)?,
                        cache_read: n(8)?,
                        cache_write: n(9)?,
                        requests: n(10)?,
                    },
                    tallied: r.get::<_, i64>(11)? != 0,
                    batch: r.get(12)?,
                    commit: r.get(13)?,
                })
            })?;
            rows.collect()
        })
        .unwrap_or_default();

    let mut files: HashMap<i64, Vec<FileRow>> = HashMap::new();
    if let Ok(mut st) = conn.prepare(
        "SELECT c.prompt_id, c.folder, c.path, COALESCE(c.added, 0), COALESCE(c.removed, 0),
                c.reverted
         FROM changes c JOIN prompts p ON p.id = c.prompt_id
         WHERE p.project_id = ?1 AND p.at >= ?2 ORDER BY c.id",
    ) {
        if let Ok(rows) = st.query_map(rusqlite::params![project_id, from_ms], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                FileRow {
                    folder: r.get(1)?,
                    path: r.get::<_, String>(2)?.replace('\\', "/"),
                    added: r.get(3)?,
                    removed: r.get(4)?,
                    reverted: r.get::<_, i64>(5)? != 0,
                },
            ))
        }) {
            for (id, f) in rows.flatten() {
                files.entry(id).or_default().push(f);
            }
        }
    }

    // Folder table: the project's own folders first, then any a prompt names.
    let mut folders: Vec<String> =
        crate::store::project_folders(&crate::store::read_store(), project_id);
    let mut folder_ix: HashMap<String, usize> = folders
        .iter()
        .enumerate()
        .map(|(i, f)| (key(f), i))
        .collect();
    let connected = folders.len();
    let mut folder_of = |f: &str, folders: &mut Vec<String>| -> usize {
        // A nested path stays on the project repo that contains it.
        if let Some(i) = project_folder(f, &folders[..connected]) {
            return i;
        }
        *folder_ix.entry(key(f)).or_insert_with(|| {
            folders.push(f.to_string());
            folders.len() - 1
        })
    };

    let mut paths: Vec<String> = vec![];
    let mut path_ix: HashMap<String, usize> = HashMap::new();
    let mut rows = Vec::with_capacity(prompts.len());
    for p in &prompts {
        let folder = p.folder.as_deref().map(|f| folder_of(f, &mut folders));
        let mine = files.get(&p.id).map(Vec::as_slice).unwrap_or(&[]);
        let mut out_files = vec![];
        for f in mine {
            let fx = f.folder.as_deref().map(|d| folder_of(d, &mut folders));
            let px = *path_ix.entry(f.path.clone()).or_insert_with(|| {
                paths.push(f.path.clone());
                paths.len() - 1
            });
            out_files.push(json!([px, fx, f.added, f.removed, f.reverted as u8]));
        }
        rows.push(json!({
            "id": p.id.to_string(),
            "source": p.source,
            "at": p.at,
            "text": p.text,
            "folder": folder,
            "model": p.model,
            "input": p.tokens.input,
            "output": p.tokens.output,
            "cacheRead": p.tokens.cache_read,
            "cacheWrite": p.tokens.cache_write,
            "requests": p.tokens.requests,
            "tallied": p.tallied,
            "batch": p.batch,
            "files": out_files,
            "commit": p.commit,
        }));
    }

    json!({
        "generatedAt": crate::store::now_ms(),
        // when usage last started over, for the tab to say so
        "countedFrom": (from_ms > 0).then_some(from_ms),
        "folders": folders,
        "paths": paths,
        "prompts": rows,
    })
}

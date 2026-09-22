//! Per-prompt file-change tracking. Mini-git snapshots the tree when a prompt
//! begins and when that same turn ends — not when the next prompt starts.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{LazyLock, Mutex};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::capture::parse::{Change, Edit};
use crate::prompt_git::{self, list_text_files};

/// Abandoned IDE prompts (no turn-end seen) seal after this so later hand
/// edits stay on the Git tab.
const ATTR_WINDOW_MS: u64 = 10 * 60 * 1000;
/// Quiet after the assistant's last text before we treat the turn as finished.
const TURN_QUIET_MS: u64 = 2_500;
/// How often a still-working turn refreshes its mini-git file list.
const WORK_SYNC_MS: u64 = 3_000;

struct OpenTurn {
    prompt_id: i64,
    last_ms: u64,
    last_sync_ms: u64,
    saw_tools: bool,
    closing: bool,
}

static OPEN_TURNS: LazyLock<Mutex<HashMap<(String, String), OpenTurn>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Walk `root` → (relative path, content). Skips hidden, SKIP_DIRS, binary, oversized.
fn list_files(root: &Path) -> Vec<(String, String)> {
    list_text_files(root)
}

/// Diff `folder` against its baseline. Updates the snapshot only — disk walks
/// never attach files to a capture. A prompt owns files from its own tools
/// and from the mini-git window that starts and ends with that turn.
pub fn scan(conn: &Connection, folder: &str) -> Result<usize, String> {
    let project = project_id_for_folder(conn, folder);
    scan_folder(conn, folder, project.as_deref())
}

/// Same walk as [`scan`], pinned to a project so sibling folders share one prompt.
pub fn scan_in_project(conn: &Connection, folder: &str, project_id: &str) -> Result<usize, String> {
    scan_folder(conn, folder, Some(project_id))
}

/// Scan every folder the project watches (or any folder already on its prompts).
pub fn scan_project(conn: &Connection, project_id: &str) -> Result<usize, String> {
    if project_id.is_empty() {
        return Ok(0);
    }
    let mut n = 0;
    for f in folders_for_project(conn, project_id) {
        n += scan_folder(conn, &f, Some(project_id))?;
    }
    Ok(n)
}

fn folders_for_project(conn: &Connection, project_id: &str) -> Vec<String> {
    let mut folders = crate::store::project_folders(&crate::store::read_store(), project_id);
    if folders.is_empty() {
        folders = conn
            .prepare(
                "SELECT DISTINCT folder FROM prompts WHERE project_id = ?1 AND folder IS NOT NULL
                 UNION
                 SELECT DISTINCT folder FROM changes WHERE project_id = ?1 AND folder IS NOT NULL",
            )
            .and_then(|mut st| {
                let rows = st.query_map([project_id], |r| r.get::<_, String>(0))?;
                rows.collect()
            })
            .unwrap_or_default();
    }
    folders
}

fn project_id_for_folder(conn: &Connection, folder: &str) -> Option<String> {
    crate::store::project_for_folder(&crate::store::read_store(), folder).or_else(|| {
        conn.query_row(
            "SELECT project_id FROM prompts WHERE folder = ?1 ORDER BY at DESC, id DESC LIMIT 1",
            [folder],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
    })
}

fn scan_folder(
    conn: &Connection,
    folder: &str,
    _project_id: Option<&str>,
) -> Result<usize, String> {
    let root = Path::new(folder);
    if !root.is_dir() {
        return Err(format!("Folder not found: {folder}"));
    }
    let current = list_files(root);
    let mut baseline: HashMap<String, String> = conn
        .prepare("SELECT path, content FROM baseline WHERE folder = ?1")
        .map_err(err)?
        .query_map([folder], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(err)?
        .filter_map(Result::ok)
        .collect();
    // Empty baseline = first visit; seed it without treating the tree as new files.
    let seeded = !baseline.is_empty();

    let mut n = 0;
    conn.execute_batch("BEGIN").map_err(err)?;
    let done = (|| -> Result<(), String> {
        for (path, content) in &current {
            let before = baseline.remove(path);
            if before.as_deref() == Some(content.as_str()) {
                continue;
            }
            if seeded {
                n += 1;
            }
            conn.execute(
                "INSERT OR REPLACE INTO baseline(folder, path, content) VALUES (?1, ?2, ?3)",
                params![folder, path, content],
            )
            .map_err(err)?;
        }
        for (path, _) in baseline {
            if root.join(&path).exists() {
                continue;
            }
            if seeded {
                n += 1;
            }
            conn.execute(
                "DELETE FROM baseline WHERE folder = ?1 AND path = ?2",
                params![folder, path],
            )
            .map_err(err)?;
        }
        Ok(())
    })();
    match done {
        Ok(()) => conn.execute_batch("COMMIT").map_err(err)?,
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            return Err(e);
        }
    }
    Ok(n)
}

/// Newest open prompt for this project (edits in any of its folders land here).
fn latest_prompt(
    conn: &Connection,
    folder: &str,
    project_id: Option<&str>,
) -> Result<Option<i64>, String> {
    if let Some(pid) = project_id.filter(|s| !s.is_empty()) {
        return conn
            .query_row(
                "SELECT id FROM prompts
                 WHERE project_id = ?1 AND COALESCE(sealed, 0) = 0 AND folder IS NOT NULL
                 ORDER BY at DESC, id DESC LIMIT 1",
                [pid],
                |r| r.get(0),
            )
            .optional()
            .map_err(err);
    }
    conn.query_row(
        "SELECT id FROM prompts WHERE folder = ?1 AND COALESCE(sealed, 0) = 0
         ORDER BY at DESC, id DESC LIMIT 1",
        [folder],
        |r| r.get(0),
    )
    .optional()
    .map_err(err)
}

/// Stop attributing later folder scans to this prompt. Agent Mode calls this
/// after the turn's own scan, so the chat's file list stays that turn's edits.
pub fn seal_prompt(conn: &Connection, prompt_id: i64) -> Result<(), String> {
    conn.execute("UPDATE prompts SET sealed = 1 WHERE id = ?1", [prompt_id])
        .map_err(err)?;
    Ok(())
}

/// Seal leftover open prompts without importing later hand edits. Call before
/// inserting the next prompt — the previous turn should already have settled.
pub fn close_open_prompts(conn: &Connection, project_id: &str) -> Result<(), String> {
    if project_id.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = conn
        .prepare("SELECT id FROM prompts WHERE project_id = ?1 AND COALESCE(sealed, 0) = 0")
        .map_err(err)?
        .query_map([project_id], |r| r.get(0))
        .map_err(err)?
        .filter_map(Result::ok)
        .collect();
    for id in ids {
        finish_prompt(conn, project_id, id, false)?;
    }
    forget_project_turns(project_id);
    Ok(())
}

/// Close IDE captures that have been open past the attribution window so
/// later hand edits stay on the Git tab. Agent Mode turns seal themselves.
pub fn seal_idle_prompts(conn: &Connection) -> Result<usize, String> {
    let cutoff = crate::store::now_ms().saturating_sub(ATTR_WINDOW_MS) as i64;
    conn.execute(
        "UPDATE prompts SET sealed = 1
         WHERE COALESCE(sealed, 0) = 0 AND source != 'agent' AND at < ?1",
        [cutoff],
    )
    .map_err(err)
}

/// Snapshot all project folders as this prompt's starting tree (mini-git before).
pub fn begin_prompt(conn: &Connection, project_id: &str, prompt_id: i64) -> Result<(), String> {
    if project_id.is_empty() {
        return Ok(());
    }
    let folders = folders_for_project(conn, project_id);
    if folders.is_empty() {
        return Ok(());
    }
    match prompt_git::commit_snapshot(project_id, &folders) {
        Ok(sha) => {
            conn.execute(
                "UPDATE prompts SET before_sha = ?1 WHERE id = ?2",
                params![sha, prompt_id],
            )
            .map_err(err)?;
        }
        Err(e) => crate::paths::log_line(&format!("mini-git begin {project_id}: {e}")),
    }
    Ok(())
}

/// Diff the mini-git window (begin → now), merge into `changes`, then seal.
/// The tree between those two snapshots is this turn — call when it ends.
pub fn settle_prompt(conn: &Connection, project_id: &str, prompt_id: i64) -> Result<(), String> {
    finish_prompt(conn, project_id, prompt_id, true)
}

fn prompt_is_sealed(conn: &Connection, prompt_id: i64) -> bool {
    conn.query_row(
        "SELECT COALESCE(sealed, 0) FROM prompts WHERE id = ?1",
        [prompt_id],
        |r| r.get::<_, i64>(0),
    )
    .ok()
    .is_some_and(|s| s != 0)
}

fn finish_prompt(
    conn: &Connection,
    project_id: &str,
    prompt_id: i64,
    import_tree: bool,
) -> Result<(), String> {
    if prompt_is_sealed(conn, prompt_id) {
        forget_prompt_turn(prompt_id);
        return Ok(());
    }
    let _ = scan_project(conn, project_id);
    apply_minigit(conn, project_id, prompt_id, import_tree);
    forget_prompt_turn(prompt_id);
    seal_prompt(conn, prompt_id)?;
    crate::commands::scan::mark_dirty(project_id);
    Ok(())
}

fn apply_minigit(conn: &Connection, project_id: &str, prompt_id: i64, import_tree: bool) {
    let folders = folders_for_project(conn, project_id);
    if project_id.is_empty() || folders.is_empty() {
        return;
    }
    match prompt_git::commit_snapshot(project_id, &folders) {
        Ok(after) => {
            let _ = conn.execute(
                "UPDATE prompts SET after_sha = ?1 WHERE id = ?2",
                params![after, prompt_id],
            );
            let before: Option<String> = conn
                .query_row(
                    "SELECT before_sha FROM prompts WHERE id = ?1",
                    [prompt_id],
                    |r| r.get::<_, Option<String>>(0),
                )
                .unwrap_or(None);
            let Some(before) = before else {
                return;
            };
            let Ok(diffs) = prompt_git::diff_snapshots(project_id, &before, &after) else {
                return;
            };
            let known = change_keys(conn, prompt_id);
            for d in diffs {
                if !import_tree && !known.contains(&(d.folder.clone(), d.path.clone())) {
                    continue;
                }
                let _ = record(
                    conn,
                    prompt_id,
                    &d.folder,
                    &d.path,
                    d.before.as_deref(),
                    d.after.as_deref(),
                );
            }
        }
        Err(e) => crate::paths::log_line(&format!("mini-git settle {project_id}: {e}")),
    }
}

fn with_turns<T>(f: impl FnOnce(&mut HashMap<(String, String), OpenTurn>) -> T) -> T {
    let mut g = OPEN_TURNS.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut g)
}

fn forget_prompt_turn(prompt_id: i64) {
    with_turns(|m| m.retain(|_, t| t.prompt_id != prompt_id));
}

fn forget_project_turns(project_id: &str) {
    with_turns(|m| m.retain(|(pid, _), _| pid != project_id));
}

/// Start watching this IDE turn so it can seal when the assistant finishes.
pub fn watch_turn(project_id: &str, source: &str, prompt_id: i64) {
    if project_id.is_empty() || source == "agent" {
        return;
    }
    let now = crate::store::now_ms();
    with_turns(|m| {
        m.insert(
            (project_id.to_string(), source.to_string()),
            OpenTurn {
                prompt_id,
                last_ms: now,
                last_sync_ms: 0,
                saw_tools: false,
                closing: false,
            },
        );
    });
}

fn watch_turn_if_absent(project_id: &str, source: &str, prompt_id: i64) {
    if project_id.is_empty() || source == "agent" {
        return;
    }
    let now = crate::store::now_ms();
    with_turns(|m| {
        m.entry((project_id.to_string(), source.to_string()))
            .or_insert(OpenTurn {
                prompt_id,
                last_ms: now,
                last_sync_ms: 0,
                saw_tools: false,
                closing: false,
            });
    });
}

/// A transcript tool line — keep the turn open and remember it changed files.
pub fn note_turn_tools(project_id: &str, source: &str) {
    if project_id.is_empty() || source == "agent" {
        return;
    }
    let now = crate::store::now_ms();
    with_turns(|m| {
        if let Some(t) = m.get_mut(&(project_id.to_string(), source.to_string())) {
            t.saw_tools = true;
            t.closing = false;
            t.last_ms = now;
        }
    });
}

/// Assistant text after tools (or a reply with no tools) — the turn is ending.
pub fn note_turn_closing(project_id: &str, source: &str) {
    if project_id.is_empty() || source == "agent" {
        return;
    }
    let now = crate::store::now_ms();
    with_turns(|m| {
        if let Some(t) = m.get_mut(&(project_id.to_string(), source.to_string())) {
            t.closing = true;
            t.last_ms = now;
        }
    });
}

/// The IDE marked this turn finished. Import the mini-git window and seal.
pub fn end_turn(conn: &Connection, project_id: &str, source: &str) -> Result<(), String> {
    if project_id.is_empty() {
        return Ok(());
    }
    let prompt_id = with_turns(|m| {
        m.remove(&(project_id.to_string(), source.to_string()))
            .map(|t| t.prompt_id)
    });
    let Some(prompt_id) = prompt_id.or_else(|| latest_unsealed_of_source(conn, project_id, source))
    else {
        return Ok(());
    };
    finish_prompt(conn, project_id, prompt_id, true)
}

/// [`end_turn`] from a workspace folder (hooks / transcripts).
pub fn end_turn_in_folder(conn: &Connection, folder: &str, source: &str) -> Result<(), String> {
    let Some(pid) = project_id_for_folder(conn, folder) else {
        return Ok(());
    };
    end_turn(conn, &pid, source)
}

fn latest_unsealed_of_source(conn: &Connection, project_id: &str, source: &str) -> Option<i64> {
    conn.query_row(
        "SELECT id FROM prompts
         WHERE project_id = ?1 AND source = ?2 AND COALESCE(sealed, 0) = 0
         ORDER BY at DESC, id DESC LIMIT 1",
        params![project_id, source],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

/// Seal IDE turns that have been quiet after their last assistant text.
/// While a turn is still writing, refresh its mini-git file list.
pub fn flush_turns(conn: &Connection) -> Result<usize, String> {
    let now = crate::store::now_ms();
    let working: Vec<(String, i64)> = with_turns(|m| {
        let mut out = vec![];
        for ((pid, _), t) in m.iter_mut() {
            if t.saw_tools && !t.closing && now.saturating_sub(t.last_sync_ms) >= WORK_SYNC_MS {
                t.last_sync_ms = now;
                out.push((pid.clone(), t.prompt_id));
            }
        }
        out
    });
    for (project_id, prompt_id) in working {
        if !prompt_is_sealed(conn, prompt_id) {
            apply_minigit(conn, &project_id, prompt_id, true);
        }
    }
    let due: Vec<(String, i64, bool)> = with_turns(|m| {
        let keys: Vec<_> = m
            .iter()
            .filter(|(_, t)| t.closing && now.saturating_sub(t.last_ms) >= TURN_QUIET_MS)
            .map(|(k, t)| (k.clone(), t.prompt_id, t.saw_tools))
            .collect();
        for (k, _, _) in &keys {
            m.remove(k);
        }
        keys.into_iter()
            .map(|((pid, _), prompt_id, saw_tools)| (pid, prompt_id, saw_tools))
            .collect()
    });
    let n = due.len();
    for (project_id, prompt_id, saw_tools) in due {
        finish_prompt(conn, &project_id, prompt_id, saw_tools)?;
    }
    Ok(n)
}

fn change_keys(conn: &Connection, prompt_id: i64) -> HashSet<(String, String)> {
    conn.prepare("SELECT folder, path FROM changes WHERE prompt_id = ?1 AND reverted = 0")
        .and_then(|mut st| {
            let rows = st.query_map([prompt_id], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    r.get::<_, String>(1)?,
                ))
            })?;
            Ok(rows
                .filter_map(Result::ok)
                .filter(|(folder, _)| !folder.is_empty())
                .collect())
        })
        .unwrap_or_default()
}

/// Record tool-reported file paths on a prompt (Agent Mode live files).
pub fn record_paths(
    conn: &Connection,
    project_id: &str,
    prompt_id: i64,
    paths: &[String],
) -> Result<usize, String> {
    if paths.is_empty() {
        return Ok(0);
    }
    let store = crate::store::read_store();
    let folders = folders_for_project(conn, project_id);
    let mut n = 0;
    for raw in paths {
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        let Some((folder, rel)) = resolve_tracked_path(&store, &folders, raw) else {
            continue;
        };
        let abs = Path::new(&folder).join(&rel);
        let after = std::fs::read_to_string(&abs).ok();
        let before: Option<String> = conn
            .query_row(
                "SELECT content FROM baseline WHERE folder = ?1 AND path = ?2",
                params![folder, rel],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)?;
        if before.as_deref() == after.as_deref() {
            continue;
        }
        record(
            conn,
            prompt_id,
            &folder,
            &rel,
            before.as_deref(),
            after.as_deref(),
        )?;
        match &after {
            Some(text) => {
                conn.execute(
                    "INSERT OR REPLACE INTO baseline(folder, path, content) VALUES (?1, ?2, ?3)",
                    params![folder, rel, text],
                )
                .map_err(err)?;
            }
            None => {
                conn.execute(
                    "DELETE FROM baseline WHERE folder = ?1 AND path = ?2",
                    params![folder, rel],
                )
                .map_err(err)?;
            }
        }
        n += 1;
    }
    Ok(n)
}

fn resolve_tracked_path(store: &Value, folders: &[String], raw: &str) -> Option<(String, String)> {
    let p = Path::new(raw);
    if p.is_absolute() || raw.starts_with('/') {
        let folder = folder_for_path(store, raw)?;
        let rel = crate::paths::relative_to(&folder, raw)?;
        return Some((folder, rel));
    }
    let rel = crate::paths::relative_to("", raw)?;
    folders.iter().find_map(|folder| {
        let abs = Path::new(folder).join(&rel);
        if abs.exists() {
            Some((folder.clone(), rel.clone()))
        } else {
            None
        }
    })
}

/// Watched folder containing `abs_path` (longest prefix).
pub fn folder_for_path(store: &Value, abs_path: &str) -> Option<String> {
    // Use the project's watched folders, not whatever prompts happened to list.
    crate::store::all_watched_folders(store)
        .into_iter()
        .map(|(f, _)| f)
        .filter(|f| Path::new(abs_path).starts_with(f))
        .max_by_key(String::len)
}

/// Prompt for an edit: newest located, else a recent unlocated of that source.
// ponytail: ten minutes, and still a guess if two windows of the same IDE
// run against different repos at once.
fn prompt_for_edit(
    conn: &Connection,
    folder: &str,
    project_id: &str,
    source: &str,
) -> Result<Option<i64>, String> {
    let located: Option<(i64, i64)> = if project_id.is_empty() {
        conn.query_row(
            "SELECT id, at FROM prompts WHERE folder = ?1 AND COALESCE(sealed, 0) = 0
             ORDER BY at DESC, id DESC LIMIT 1",
            [folder],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(err)?
    } else {
        conn.query_row(
            "SELECT id, at FROM prompts
             WHERE project_id = ?1 AND COALESCE(sealed, 0) = 0 AND folder IS NOT NULL
             ORDER BY at DESC, id DESC LIMIT 1",
            [project_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(err)?
    };
    let cutoff = crate::store::now_ms().saturating_sub(10 * 60 * 1000);
    let unlocated: Option<(i64, i64)> = conn
        .query_row(
            "SELECT id, at FROM prompts WHERE folder IS NULL AND source = ?1 AND at >= ?2
             ORDER BY at DESC, id DESC LIMIT 1",
            params![source, cutoff],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(err)?;
    // Unlocated prompt only wins if it is strictly newer.
    let take_unlocated = match (&located, &unlocated) {
        (Some((lid, lat)), Some((uid, uat))) => (*uat, *uid) > (*lat, *lid),
        (None, Some(_)) => true,
        _ => false,
    };
    if take_unlocated {
        let id = unlocated.unwrap().0;
        // Locating the folder also assigns the project.
        conn.execute(
            "UPDATE prompts SET folder = ?1, project_id = ?2 WHERE id = ?3",
            params![folder, project_id, id],
        )
        .map_err(err)?;
        return Ok(Some(id));
    }
    Ok(located.map(|(id, _)| id))
}

/// Re-home recent unassigned prompts of `source` into `folder`.
pub fn adopt_unassigned(
    conn: &Connection,
    folder: &str,
    project_id: &str,
    source: &str,
) -> Result<usize, String> {
    let cutoff = crate::store::now_ms().saturating_sub(10 * 60 * 1000);
    conn.execute(
        "UPDATE prompts SET folder = ?1, project_id = ?2
         WHERE project_id = ?3 AND source = ?4 AND at >= ?5",
        params![folder, project_id, crate::store::UNASSIGNED, source, cutoff],
    )
    .map_err(err)
}

/// Record one transcript-reported edit.
pub fn record_edit(
    conn: &Connection,
    folder: &str,
    project_id: &str,
    source: &str,
    edit: &Edit,
) -> Result<(), String> {
    let Some(rel) = crate::paths::relative_to(folder, &edit.path) else {
        return Ok(()); // agent touched a file outside the workspace
    };
    // Read the baseline before applying this edit.
    let base: Option<String> = conn
        .query_row(
            "SELECT content FROM baseline WHERE folder = ?1 AND path = ?2",
            params![folder, &rel],
            |r| r.get(0),
        )
        .optional()
        .map_err(err)?
        .or_else(|| edit.before.clone());
    // an unseeded folder would make the next scan call every *other* file new
    let seeded: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM baseline WHERE folder = ?1)",
            [folder],
            |r| r.get(0),
        )
        .map_err(err)?;
    if !seeded {
        scan(conn, folder)?;
    }
    let Some(prompt_id) = prompt_for_edit(conn, folder, project_id, source)? else {
        return Ok(()); // no prompt to attribute this to
    };
    watch_turn_if_absent(project_id, source, prompt_id);
    let (before, after) = match &edit.change {
        Change::Write(content) => (base, Some(content.clone())),
        Change::Delete => (
            base.or_else(|| std::fs::read_to_string(&edit.path).ok()),
            None,
        ),
        // Touch with no baseline: do not guess; a null before would look like "created".
        Change::Touch => match (base, std::fs::read_to_string(&edit.path)) {
            (Some(b), Ok(disk)) => (Some(b), Some(disk)),
            _ => return Ok(()),
        },
        Change::Replace { old, new, all } => match base {
            Some(b) => {
                let after = if *all {
                    b.replace(old, new)
                } else {
                    b.replacen(old, new, 1)
                };
                (Some(b), Some(after))
            }
            // Cursor sends the substitution; undo it on disk for pre-edit content.
            None => {
                let disk = std::fs::read_to_string(&edit.path).map_err(err)?;
                let before = disk.replacen(new, old, 1);
                (Some(before), Some(disk))
            }
        },
    };
    // Nothing to show: no prior content, or first edit in a freshly seeded folder.
    if before == after {
        return Ok(());
    }
    record(
        conn,
        prompt_id,
        folder,
        &rel,
        before.as_deref(),
        after.as_deref(),
    )?;
    note_turn_tools(project_id, source);
    match &after {
        Some(a) => conn.execute(
            "INSERT OR REPLACE INTO baseline(folder, path, content) VALUES (?1, ?2, ?3)",
            params![folder, rel, a],
        ),
        None => conn.execute(
            "DELETE FROM baseline WHERE folder = ?1 AND path = ?2",
            params![folder, rel],
        ),
    }
    .map_err(err)?;
    Ok(())
}

/// One change row per (prompt, file); later edits of the same file coalesce.
fn record(
    conn: &Connection,
    prompt_id: i64,
    folder: &str,
    path: &str,
    before: Option<&str>,
    after: Option<&str>,
) -> Result<(), String> {
    let existing: Option<i64> = conn
        .query_row(
            "SELECT id FROM changes
             WHERE prompt_id = ?1 AND folder = ?2 AND path = ?3 AND reverted = 0",
            params![prompt_id, folder, path],
            |r| r.get(0),
        )
        .optional()
        .map_err(err)?;
    match existing {
        Some(id) => {
            conn.execute(
                "UPDATE changes SET after = ?1 WHERE id = ?2",
                params![after, id],
            )
            .map_err(err)?;
            conn.execute(
                "DELETE FROM changes WHERE id = ?1 AND before IS after",
                [id],
            )
            .map_err(err)?;
        }
        None => {
            conn.execute(
                "INSERT INTO changes(prompt_id, project_id, folder, path, before, after)
                 VALUES (?1, (SELECT project_id FROM prompts WHERE id = ?1), ?2, ?3, ?4, ?5)",
                params![prompt_id, folder, path, before, after],
            )
            .map_err(err)?;
        }
    }
    Ok(())
}

fn resolve_change_path(folder: Option<&str>, path: &str) -> Option<String> {
    let p = Path::new(path);
    if p.is_absolute() {
        return Some(path.to_string());
    }
    folder.map(|f| Path::new(f).join(path).to_string_lossy().into_owned())
}

/// Whether the file is back at the row's `before`: the edit was undone (git
/// checkout / reset, a manual undo) rather than built on. A later edit by the
/// next prompt or by hand leaves the file matching neither side - that is
/// "superseded", which is not reverted and is left alone.
fn change_undone(folder: &str, path: &str, before: Option<&str>) -> bool {
    if path.contains("..") {
        return false;
    }
    let file = Path::new(folder).join(path);
    match before {
        // a created file, gone again
        None => !file.exists(),
        Some(text) => std::fs::read_to_string(&file).ok().as_deref() == Some(text),
    }
}

/// Mark a change reverted when the working tree is back at its `before` (git
/// reset, checkout, a manual undo outside OpenPrompt). This is the same meaning
/// `reverted` has when the user presses Revert; the Changes pane hides the
/// button on these rows, so a row must not be marked merely because a later
/// edit moved the file on.
pub fn reconcile_project_changes(conn: &Connection, project_id: &str) -> Result<usize, String> {
    // (id, folder, path, before, after)
    type Row = (i64, Option<String>, String, Option<String>, Option<String>);
    let rows: Vec<Row> = conn
        .prepare(
            "SELECT c.id, c.folder, c.path, c.before, c.after FROM changes c
             JOIN prompts p ON p.id = c.prompt_id
             WHERE p.project_id = ?1 AND c.reverted = 0",
        )
        .map_err(err)?
        .query_map([project_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map_err(err)?
        .filter_map(Result::ok)
        .collect();
    let mut n = 0;
    for (id, folder, path, before, after) in rows {
        let Some(folder) = folder else { continue };
        // A no-op row (same text both sides) cannot tell undone from applied.
        if before == after || !change_undone(&folder, &path, before.as_deref()) {
            continue;
        }
        conn.execute("UPDATE changes SET reverted = 1 WHERE id = ?1", [id])
            .map_err(err)?;
        n += 1;
    }
    Ok(n)
}

/// Absolute paths of prompt-attributed files still on disk, newest change
/// first. A file edited again since - by the next prompt or by hand - is still
/// the project's own work and keeps its place; only deleted files and undone
/// rows drop out. One disk check per file, not per row.
pub fn active_change_paths(conn: &Connection, project_id: &str) -> Vec<String> {
    let rows: Vec<(Option<String>, String, Option<String>)> = conn
        .prepare(
            "SELECT c.folder, c.path, c.after FROM changes c
             JOIN prompts p ON p.id = c.prompt_id
             WHERE p.project_id = ?1 AND c.reverted = 0
             ORDER BY c.id DESC",
        )
        .and_then(|mut st| {
            let rows = st.query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect()
        })
        .unwrap_or_default();
    let mut out = vec![];
    let mut seen = std::collections::HashSet::new();
    for (folder, path, after) in rows {
        let Some(folder) = folder else { continue };
        if path.contains("..") {
            continue;
        }
        let Some(abs) = resolve_change_path(Some(&folder), &path) else {
            continue;
        };
        // the newest row per file decides; older rows for it are superseded
        if !seen.insert(abs.clone()) {
            continue;
        }
        // a deletion has nothing to index, and neither does a file gone since
        if after.is_none() || !Path::new(&abs).is_file() {
            continue;
        }
        out.push(abs);
    }
    out.sort();
    out
}

/// One prompt's diffs. `before`/`after` null = created/deleted.
pub fn changes_for_prompt(conn: &Connection, prompt_id: i64) -> Vec<Value> {
    conn.prepare(
        "SELECT id, path, before, after, reverted, folder FROM changes
         WHERE prompt_id = ?1 ORDER BY folder, path",
    )
    .and_then(|mut st| {
        let rows = st.query_map([prompt_id], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?.to_string(),
                "path": r.get::<_, String>(1)?,
                "before": r.get::<_, Option<String>>(2)?,
                "after": r.get::<_, Option<String>>(3)?,
                "reverted": r.get::<_, i64>(4)? != 0,
                "folder": r.get::<_, Option<String>>(5)?,
            }))
        })?;
        rows.collect()
    })
    .unwrap_or_default()
}

type ChangeRow = (i64, String, String, Option<String>, Option<String>);

/// Undo one prompt's changes in whichever folder each file belongs to.
pub fn revert_prompt(conn: &Connection, folder: &str, prompt_id: i64) -> Result<Value, String> {
    let rows: Vec<ChangeRow> = conn
        .prepare(
            "SELECT id, COALESCE(folder, ?2), path, before, after FROM changes
             WHERE prompt_id = ?1 AND reverted = 0",
        )
        .map_err(err)?
        .query_map(params![prompt_id, folder], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map_err(err)?
        .filter_map(Result::ok)
        .collect();
    revert_rows(conn, rows)
}

/// Undo one file change; same disk-must-match guard as [`revert_prompt`].
pub fn revert_change(conn: &Connection, folder: &str, change_id: i64) -> Result<Value, String> {
    let rows: Vec<ChangeRow> = conn
        .prepare(
            "SELECT id, COALESCE(folder, ?2), path, before, after FROM changes
             WHERE id = ?1 AND reverted = 0",
        )
        .map_err(err)?
        .query_map(params![change_id, folder], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map_err(err)?
        .filter_map(Result::ok)
        .collect();
    if rows.is_empty() {
        return Err("Change not found or already reverted".into());
    }
    revert_rows(conn, rows)
}

/// Restore each row's `before` in its own folder, roll the baseline, mark reverted.
fn revert_rows(conn: &Connection, rows: Vec<ChangeRow>) -> Result<Value, String> {
    let mut reverted = vec![];
    let mut skipped = vec![];
    for (id, folder, path, before, after) in rows {
        if path.contains("..") {
            skipped.push(path);
            continue;
        }
        let file = Path::new(&folder).join(&path);
        if std::fs::read_to_string(&file).ok() != after {
            skipped.push(path);
            continue;
        }
        match &before {
            Some(text) => {
                if let Some(dir) = file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                std::fs::write(&file, text).map_err(err)?;
                conn.execute(
                    "INSERT OR REPLACE INTO baseline(folder, path, content) VALUES (?1, ?2, ?3)",
                    params![folder, path, text],
                )
                .map_err(err)?;
            }
            None => {
                let _ = std::fs::remove_file(&file);
                conn.execute(
                    "DELETE FROM baseline WHERE folder = ?1 AND path = ?2",
                    params![folder, path],
                )
                .map_err(err)?;
            }
        }
        conn.execute("UPDATE changes SET reverted = 1 WHERE id = ?1", [id])
            .map_err(err)?;
        reverted.push(path);
    }
    Ok(json!({ "reverted": reverted, "skipped": skipped }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `name` keeps concurrently running tests out of each other's tree.
    fn setup(name: &str) -> (Connection, std::path::PathBuf) {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let dir = std::env::temp_dir().join(format!("track-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (conn, dir)
    }

    fn write_recorded(conn: &Connection, folder: &str, rel: &str, after: &str) {
        let abs = Path::new(folder).join(rel);
        let before = std::fs::read_to_string(&abs).ok();
        if let Some(parent) = abs.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&abs, after).unwrap();
        record_edit(
            conn,
            folder,
            "p1",
            "cursor",
            &Edit {
                path: abs.to_string_lossy().into_owned(),
                before,
                change: Change::Write(after.to_string()),
            },
        )
        .unwrap();
    }

    /// Chat-only sessions never re-home unassigned prompts.
    #[test]
    fn proven_workspace_adopts_chat_only_prompts() {
        let (conn, dir) = setup("adopt-chat");
        let folder = dir.to_string_lossy().into_owned();
        let now = crate::store::now_ms();
        let ins = |text: &str, source: &str, at: u64| {
            crate::db::insert(
                &conn,
                crate::store::UNASSIGNED,
                text,
                source,
                at,
                None,
                None,
            )
            .unwrap();
        };
        ins("alive check", "antigravity", now);
        ins("second ask", "antigravity", now - 1000);
        ins("someone else's", "cursor", now); // other source stays put
        ins("stale", "antigravity", now - 20 * 60 * 1000); // outside the window

        let n = adopt_unassigned(&conn, &folder, "p1", "antigravity").unwrap();
        assert_eq!(n, 2, "both recent antigravity prompts move");
        let texts: Vec<String> = crate::db::recent_prompts(&conn, "p1", 10)
            .iter()
            .map(|p| p["text"].as_str().unwrap().to_string())
            .collect();
        assert!(texts.contains(&"alive check".to_string()));
        assert!(texts.contains(&"second ask".to_string()));
        assert!(!texts.contains(&"someone else's".to_string()));
        assert!(!texts.contains(&"stale".to_string()));
        // idempotent: nothing left to adopt on the next mention
        assert_eq!(
            adopt_unassigned(&conn, &folder, "p1", "antigravity").unwrap(),
            0
        );
    }

    /// Transcript edits attribute per tool call; the disk scan must not re-blame them.
    #[test]
    fn transcript_edit_attribution() {
        let (conn, dir) = setup("transcript");
        let folder = dir.to_string_lossy().into_owned();
        let ins = |text: &str, at: u64| {
            crate::db::insert(&conn, "p1", text, "claude", at, None, Some(&folder)).unwrap()
        };
        std::fs::write(dir.join("a.md"), "one").unwrap();
        scan(&conn, &folder).unwrap(); // seed

        let at = |p: &std::path::Path| p.to_string_lossy().into_owned();
        let edit = |p: String, before: Option<&str>, change| Edit {
            path: p,
            before: before.map(str::to_string),
            change,
        };

        ins("rewrite a.md", 1);
        std::fs::write(dir.join("a.md"), "two").unwrap();
        let e = edit(
            at(&dir.join("a.md")),
            Some("one"),
            Change::Replace {
                old: "one".into(),
                new: "two".into(),
                all: false,
            },
        );
        record_edit(&conn, &folder, "p1", "claude", &e).unwrap();
        // created file, reported before it is ever scanned
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/b.md"), "new").unwrap();
        let e = edit(at(&dir.join("sub/b.md")), None, Change::Write("new".into()));
        record_edit(&conn, &folder, "p1", "claude", &e).unwrap();
        // Cursor omits pre-edit content; recover from disk (scan skips dotfiles).
        std::fs::write(dir.join(".env"), "KEY=new").unwrap();
        let e = edit(
            at(&dir.join(".env")),
            None,
            Change::Replace {
                old: "KEY=old".into(),
                new: "KEY=new".into(),
                all: false,
            },
        );
        record_edit(&conn, &folder, "p1", "claude", &e).unwrap();
        // node_modules is a scan blind spot, so only this path tracks it
        std::fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
        std::fs::write(dir.join("node_modules/pkg/x.js"), "patched").unwrap();
        let nm = at(&dir.join("node_modules/pkg/x.js"));
        let e = edit(nm.clone(), Some("orig"), Change::Write("patched".into()));
        record_edit(&conn, &folder, "p1", "claude", &e).unwrap();
        // Drop a Touch with no prior content; don't guess a baseline.
        std::fs::write(&nm, "patched twice").unwrap();
        record_edit(
            &conn,
            &folder,
            "p1",
            "claude",
            &edit(nm, None, Change::Touch),
        )
        .unwrap();
        let unknown = at(&dir.join("node_modules/pkg/unseen.js"));
        std::fs::write(&unknown, "x").unwrap();
        record_edit(
            &conn,
            &folder,
            "p1",
            "claude",
            &edit(unknown, None, Change::Touch),
        )
        .unwrap();
        // Folder from the file path vs watched folders, not prompts.
        let store = json!({ "projects": [{ "id": "p1", "folders": [&folder] }] });
        assert_eq!(
            folder_for_path(&store, &at(&dir.join("a.md"))).as_deref(),
            Some(folder.as_str())
        );
        assert_eq!(folder_for_path(&store, "/elsewhere/c.md"), None);

        // a file outside the workspace is ignored
        let e = edit("/elsewhere/c.md".into(), Some("x"), Change::Delete);
        record_edit(&conn, &folder, "p1", "claude", &e).unwrap();

        let id1 = crate::db::recent_prompts(&conn, "p1", 10)[0]["id"]
            .as_str()
            .unwrap()
            .parse::<i64>()
            .unwrap();
        let c = changes_for_prompt(&conn, id1);
        assert_eq!(c.len(), 4);
        assert_eq!(c[0]["path"], ".env");
        assert_eq!(c[0]["before"], "KEY=old");
        assert_eq!(c[0]["after"], "KEY=new");
        assert_eq!(c[1]["path"], "a.md");
        assert_eq!(c[1]["before"], "one");
        assert_eq!(c[1]["after"], "two");
        assert_eq!(c[2]["path"], "node_modules/pkg/x.js");
        assert_eq!(c[2]["before"], "orig");
        assert_eq!(c[2]["after"], "patched twice"); // Touch extended the row
        assert_eq!(c[3]["path"], "sub/b.md");
        assert_eq!(c[3]["before"], Value::Null);

        // baseline was rolled forward → a later prompt inherits nothing
        ins("next prompt", 2);
        assert_eq!(scan(&conn, &folder).unwrap(), 0);
        // and the recorded before/after still reverts
        let r = revert_prompt(&conn, &folder, id1).unwrap();
        assert!(r["skipped"].as_array().unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), "one");
        assert_eq!(
            std::fs::read_to_string(dir.join(".env")).unwrap(),
            "KEY=old"
        );
        assert!(!dir.join("sub/b.md").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cursor/Codex on Windows often send `src/a.ts`, not `C:\proj\src\a.ts`.
    #[test]
    fn transcript_edit_accepts_relative_path() {
        let (conn, dir) = setup("rel-path");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("a.md"), "one").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(&conn, "p1", "edit a", "cursor", 1, None, Some(&folder)).unwrap();
        record_edit(
            &conn,
            &folder,
            "p1",
            "cursor",
            &Edit {
                path: "a.md".into(),
                before: Some("one".into()),
                change: Change::Write("two".into()),
            },
        )
        .unwrap();
        let id = crate::db::recent_prompts(&conn, "p1", 10)[0]["id"]
            .as_str()
            .unwrap()
            .parse::<i64>()
            .unwrap();
        let c = changes_for_prompt(&conn, id);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["path"], "a.md");
        assert_eq!(c[0]["after"], "two");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Antigravity names no workspace; first edit locates the prompt.
    #[test]
    fn unlocated_prompt_adopts_folder() {
        let (conn, dir) = setup("adopt");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("a.md"), "one").unwrap();
        // parked unassigned: neither folder nor project known at capture time
        crate::db::insert(
            &conn,
            crate::store::UNASSIGNED,
            "rename the thing",
            "antigravity",
            crate::store::now_ms(),
            None,
            None,
        )
        .unwrap();

        let abs = dir.join("a.md").to_string_lossy().into_owned();
        let store = json!({ "projects": [{ "id": "p1", "folders": [&folder] }] });
        assert_eq!(
            folder_for_path(&store, &abs).as_deref(),
            Some(folder.as_str())
        );
        // a file under no project's folder resolves to nothing at all
        assert_eq!(folder_for_path(&store, "/elsewhere/x.md"), None);
        let touch = |p: &str| Edit {
            path: p.to_string(),
            before: None,
            change: Change::Touch,
        };

        // First edit in a new folder: no prior content, but the prompt is located.
        std::fs::write(&abs, "two").unwrap();
        record_edit(&conn, &folder, "p1", "antigravity", &touch(&abs)).unwrap();
        let p = &crate::db::recent_prompts(&conn, "p1", 5)[0];
        assert_eq!(p["changes"], 0);
        let id = p["id"].as_str().unwrap().parse::<i64>().unwrap();
        assert_eq!(latest_prompt(&conn, &folder, Some("p1")).unwrap(), Some(id));

        // now that the folder is tracked, edits attribute normally
        std::fs::write(&abs, "three").unwrap();
        record_edit(&conn, &folder, "p1", "antigravity", &touch(&abs)).unwrap();
        let c = changes_for_prompt(&conn, id);
        assert_eq!(c[0]["path"], "a.md");
        assert_eq!(c[0]["before"], "two");
        assert_eq!(c[0]["after"], "three");
        assert_eq!(crate::db::recent_prompts(&conn, "p1", 5)[0]["changes"], 1);

        // The next Antigravity prompt stays unlocated until its own edit.
        crate::db::insert(
            &conn,
            "p1",
            "and again",
            "antigravity",
            crate::store::now_ms() + 1,
            None,
            None,
        )
        .unwrap();
        std::fs::write(&abs, "four").unwrap();
        record_edit(&conn, &folder, "p1", "antigravity", &touch(&abs)).unwrap();
        let all = crate::db::recent_prompts(&conn, "p1", 5); // oldest-first
        let p2 = all.last().unwrap();
        assert_eq!(p2["text"], "and again");
        assert_eq!(p2["changes"], 1);
        let id2 = p2["id"].as_str().unwrap().parse::<i64>().unwrap();
        assert_eq!(changes_for_prompt(&conn, id2)[0]["before"], "three");
        assert_eq!(changes_for_prompt(&conn, id).len(), 1); // first prompt untouched

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One IDE's edits must never claim another IDE's unlocated prompt.
    #[test]
    fn foreign_source_cannot_adopt_prompt() {
        let (conn, dir) = setup("foreign");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("a.md"), "one").unwrap();
        crate::db::insert(
            &conn,
            "p1",
            "antigravity prompt, no folder",
            "antigravity",
            crate::store::now_ms(),
            None,
            None,
        )
        .unwrap();

        let abs = dir.join("a.md").to_string_lossy().into_owned();
        std::fs::write(&abs, "two").unwrap();
        record_edit(
            &conn,
            &folder,
            "p1",
            "claude",
            &Edit {
                path: abs,
                before: Some("one".into()),
                change: Change::Touch,
            },
        )
        .unwrap();
        assert_eq!(latest_prompt(&conn, &folder, Some("p1")).unwrap(), None); // not adopted
        assert_eq!(crate::db::recent_prompts(&conn, "p1", 5)[0]["changes"], 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Per-file discard reverts one file; the rest of the prompt stays.
    #[test]
    fn single_change_reverts_alone() {
        let (conn, dir) = setup("one-file");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("a.md"), "a1").unwrap();
        std::fs::write(dir.join("b.md"), "b1").unwrap();
        scan(&conn, &folder).unwrap(); // seed
        crate::db::insert(&conn, "p1", "edit both", "cursor", 1, None, Some(&folder)).unwrap();
        write_recorded(&conn, &folder, "a.md", "a2");
        write_recorded(&conn, &folder, "b.md", "b2");

        let id = crate::db::recent_prompts(&conn, "p1", 1)[0]["id"]
            .as_str()
            .unwrap()
            .parse::<i64>()
            .unwrap();
        let changes = changes_for_prompt(&conn, id);
        let a_row: i64 = changes[0]["id"].as_str().unwrap().parse().unwrap();
        assert_eq!(changes[0]["path"], "a.md");

        let r = revert_change(&conn, &folder, a_row).unwrap();
        assert_eq!(r["reverted"].as_array().unwrap().len(), 1);
        assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), "a1");
        assert_eq!(std::fs::read_to_string(dir.join("b.md")).unwrap(), "b2");

        // already reverted: a second discard of the same row refuses
        assert!(revert_change(&conn, &folder, a_row).is_err());
        // revert-all only touches what's left (b.md)
        let r = revert_prompt(&conn, &folder, id).unwrap();
        assert_eq!(r["reverted"].as_array().unwrap(), &vec![json!("b.md")]);
        assert_eq!(std::fs::read_to_string(dir.join("b.md")).unwrap(), "b1");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Three prompts, three files; each reverts without touching the others.
    #[test]
    fn scan_attribute_revert() {
        let (conn, dir) = setup("scan");
        let folder = dir.to_string_lossy().into_owned();
        let ins = |text: &str, at: u64| {
            crate::db::insert(&conn, "p1", text, "cursor", at, None, Some(&folder)).unwrap()
        };
        for i in 1..=3 {
            std::fs::write(dir.join(format!("file0{i}.md")), format!("file 0{i}")).unwrap();
        }
        // seed baseline (no prompts yet → nothing attributed)
        assert_eq!(scan(&conn, &folder).unwrap(), 0);

        ins("change file01 to file 04", 1);
        write_recorded(&conn, &folder, "file01.md", "file 04");
        ins("change file02 to file 05", 2);
        write_recorded(&conn, &folder, "file02.md", "file 05");
        write_recorded(&conn, &folder, "extra.md", "new file");

        let prompts = crate::db::recent_prompts(&conn, "p1", 10);
        let (id1, id2) = (
            prompts[0]["id"].as_str().unwrap().parse::<i64>().unwrap(),
            prompts[1]["id"].as_str().unwrap().parse::<i64>().unwrap(),
        );
        assert_eq!(prompts[0]["changes"], 1);
        assert_eq!(prompts[1]["changes"], 2);
        let c1 = changes_for_prompt(&conn, id1);
        assert_eq!(c1[0]["path"], "file01.md");
        assert_eq!(c1[0]["before"], "file 01");
        assert_eq!(c1[0]["after"], "file 04");
        assert_eq!(c1[0]["folder"], folder.as_str());
        let c2 = changes_for_prompt(&conn, id2);
        assert_eq!(c2[0]["before"], Value::Null); // extra.md was created

        // revert prompt 2 only: file02 + extra restored, file01 untouched
        let r = revert_prompt(&conn, &folder, id2).unwrap();
        assert_eq!(r["reverted"].as_array().unwrap().len(), 2);
        assert!(r["skipped"].as_array().unwrap().is_empty());
        assert_eq!(
            std::fs::read_to_string(dir.join("file02.md")).unwrap(),
            "file 02"
        );
        assert!(!dir.join("extra.md").exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("file01.md")).unwrap(),
            "file 04"
        );
        // reverting rolled the baseline back too → no phantom change next scan
        assert_eq!(scan(&conn, &folder).unwrap(), 0);

        // conflict: file01 edited again after prompt 1 → revert skips it
        std::fs::write(dir.join("file01.md"), "later edit").unwrap();
        let r = revert_prompt(&conn, &folder, id1).unwrap();
        assert_eq!(r["skipped"].as_array().unwrap().len(), 1);
        assert_eq!(
            std::fs::read_to_string(dir.join("file01.md")).unwrap(),
            "later edit"
        );

        // Hand edits are not attributed to the open prompt.
        assert!(scan(&conn, &folder).unwrap() >= 1);
        std::fs::write(dir.join("file01.md"), "file 04").unwrap();
        scan(&conn, &folder).unwrap();
        let c2 = changes_for_prompt(&conn, id2);
        assert!(c2
            .iter()
            .all(|c| c["reverted"] == true || c["path"] != "file01.md"));

        // file deletion is tracked when the prompt's tool reports it
        std::fs::remove_file(dir.join("file03.md")).unwrap();
        record_edit(
            &conn,
            &folder,
            "p1",
            "cursor",
            &Edit {
                path: dir.join("file03.md").to_string_lossy().into_owned(),
                before: Some("file 03".into()),
                change: Change::Delete,
            },
        )
        .unwrap();
        let c2 = changes_for_prompt(&conn, id2);
        let del = c2.iter().find(|c| c["path"] == "file03.md").unwrap();
        assert_eq!(del["after"], Value::Null);
        revert_prompt(&conn, &folder, id2).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("file03.md")).unwrap(),
            "file 03"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Git reset / manual undo: stale change rows drop out of the active index set.
    /// Reconcile marks a change reverted only when the file is back at its
    /// `before` (git reset, manual undo). A later edit on top is superseded, not
    /// reverted: the row keeps its Revert button and the file stays indexed.
    #[test]
    fn reconcile_tells_undone_from_superseded() {
        let (conn, dir) = setup("reconcile");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("a.md"), "v1").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(&conn, "p1", "edit a", "cursor", 1, None, Some(&folder)).unwrap();
        write_recorded(&conn, &folder, "a.md", "v2");
        assert_eq!(active_change_paths(&conn, "p1").len(), 1);

        // edited again by hand: superseded - still the project's file, not reverted
        std::fs::write(dir.join("a.md"), "v3").unwrap();
        assert_eq!(reconcile_project_changes(&conn, "p1").unwrap(), 0);
        assert_eq!(active_change_paths(&conn, "p1").len(), 1);

        // git reset - disk back to v1: undone, so reverted, and out of the index
        std::fs::write(dir.join("a.md"), "v1").unwrap();
        assert_eq!(reconcile_project_changes(&conn, "p1").unwrap(), 1);
        assert!(active_change_paths(&conn, "p1").is_empty());
        // idempotent
        assert_eq!(reconcile_project_changes(&conn, "p1").unwrap(), 0);

        // a created file that was deleted again is undone too; a file that is
        // gone drops out of the index either way
        scan(&conn, &folder).unwrap(); // absorb the hand edits above
        crate::db::insert(&conn, "p1", "add b", "cursor", 2, None, Some(&folder)).unwrap();
        write_recorded(&conn, &folder, "b.md", "new");
        let b = dir.join("b.md").to_string_lossy().into_owned();
        assert!(active_change_paths(&conn, "p1").contains(&b));
        std::fs::remove_file(dir.join("b.md")).unwrap();
        assert!(!active_change_paths(&conn, "p1").contains(&b));
        assert!(reconcile_project_changes(&conn, "p1").unwrap() >= 1);
        assert_eq!(reconcile_project_changes(&conn, "p1").unwrap(), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A finished Agent Mode turn must not keep collecting every later dirty
    /// file in the folder. Scan, then seal: only files from that turn stay.
    #[test]
    fn sealed_prompt_keeps_only_its_own_edits() {
        let (conn, dir) = setup("seal");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("keep.md"), "a").unwrap();
        std::fs::write(dir.join("noise.md"), "n").unwrap();
        scan(&conn, &folder).unwrap();

        crate::db::insert(&conn, "p1", "edit keep", "agent", 1, None, Some(&folder)).unwrap();
        let id = conn.last_insert_rowid();
        write_recorded(&conn, &folder, "keep.md", "b");
        seal_prompt(&conn, id).unwrap();

        std::fs::write(dir.join("noise.md"), "later").unwrap();
        std::fs::write(dir.join("other.md"), "new").unwrap();
        scan(&conn, &folder).unwrap();
        let c = changes_for_prompt(&conn, id);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["path"], "keep.md");
        assert_eq!(latest_prompt(&conn, &folder, Some("p1")).unwrap(), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One prompt in a project with two folders records (and reverts) both trees.
    #[test]
    fn one_prompt_tracks_every_project_folder() {
        let (conn, dir_a) = setup("multi-a");
        let dir_b = std::env::temp_dir().join(format!("track-test-{}-multi-b", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir_b);
        std::fs::create_dir_all(&dir_b).unwrap();
        let a = dir_a.to_string_lossy().into_owned();
        let b = dir_b.to_string_lossy().into_owned();

        std::fs::write(dir_a.join("src.ts"), "a0").unwrap();
        std::fs::write(dir_b.join("src.ts"), "b0").unwrap();
        scan_in_project(&conn, &a, "p1").unwrap();
        scan_in_project(&conn, &b, "p1").unwrap();

        crate::db::insert(&conn, "p1", "edit both", "cursor", 1, None, Some(&a)).unwrap();
        let id = conn.last_insert_rowid();
        write_recorded(&conn, &a, "src.ts", "a1");
        write_recorded(&conn, &b, "src.ts", "b1");

        let mut cs = changes_for_prompt(&conn, id);
        cs.sort_by(|x, y| x["folder"].as_str().cmp(&y["folder"].as_str()));
        assert_eq!(cs.len(), 2);
        assert_eq!(cs[0]["path"], "src.ts");
        assert_eq!(cs[1]["path"], "src.ts");
        assert_ne!(cs[0]["folder"], cs[1]["folder"]);

        let r = revert_prompt(&conn, &a, id).unwrap();
        assert_eq!(r["reverted"].as_array().unwrap().len(), 2);
        assert_eq!(std::fs::read_to_string(dir_a.join("src.ts")).unwrap(), "a0");
        assert_eq!(std::fs::read_to_string(dir_b.join("src.ts")).unwrap(), "b0");

        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    /// A hand edit after a prompt is git-tab work, not a capture file change.
    #[test]
    fn scan_does_not_attribute_hand_edits() {
        let (conn, dir) = setup("hand");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("keep.md"), "a").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(&conn, "p1", "only keep", "cursor", 1, None, Some(&folder)).unwrap();
        let id = conn.last_insert_rowid();
        write_recorded(&conn, &folder, "keep.md", "b");

        std::fs::write(dir.join("manual.md"), "typed by hand").unwrap();
        assert!(scan(&conn, &folder).unwrap() >= 1);
        let c = changes_for_prompt(&conn, id);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["path"], "keep.md");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A "hello" that never wrote files must not own later hand edits, even if
    /// those land before the next prompt (late close does not import the tree).
    #[test]
    fn hello_prompt_does_not_take_hand_edits() {
        let (conn, dir) = setup("hello");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("keep.md"), "a").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(&conn, "p-hello", "hello", "cursor", 1, None, Some(&folder)).unwrap();
        let id = conn.last_insert_rowid();
        begin_prompt(&conn, "p-hello", id).unwrap();
        watch_turn("p-hello", "cursor", id);

        std::fs::write(dir.join("manual.md"), "typed by hand").unwrap();
        close_open_prompts(&conn, "p-hello").unwrap();
        assert!(changes_for_prompt(&conn, id).is_empty());
        assert!(prompt_is_sealed(&conn, id));

        let _ = std::fs::remove_dir_all(&dir);
        prompt_git::drop_repo("p-hello");
    }

    /// When the IDE turn actually ends, mini-git owns files changed in that
    /// window — including writes the transcript never named.
    #[test]
    fn turn_end_imports_minigit_window() {
        let (conn, dir) = setup("turn-end");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("keep.md"), "a").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(
            &conn,
            "p-turn-end",
            "edit keep",
            "cursor",
            1,
            None,
            Some(&folder),
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        begin_prompt(&conn, "p-turn-end", id).unwrap();
        watch_turn("p-turn-end", "cursor", id);

        std::fs::write(dir.join("keep.md"), "b").unwrap();
        end_turn(&conn, "p-turn-end", "cursor").unwrap();
        let c = changes_for_prompt(&conn, id);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["path"], "keep.md");
        assert_eq!(c[0]["after"], "b");
        assert!(prompt_is_sealed(&conn, id));

        std::fs::write(dir.join("later.md"), "after the turn").unwrap();
        scan(&conn, &folder).unwrap();
        assert_eq!(changes_for_prompt(&conn, id).len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
        prompt_git::drop_repo("p-turn-end");
    }

    /// Quiet after a no-tool reply seals without importing the tree, so a
    /// "hello" plus an immediate hand edit still stays empty.
    #[test]
    fn quiet_hello_does_not_import_tree() {
        let (conn, dir) = setup("quiet-hello");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("keep.md"), "a").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(&conn, "p-quiet", "hello", "cursor", 1, None, Some(&folder)).unwrap();
        let id = conn.last_insert_rowid();
        begin_prompt(&conn, "p-quiet", id).unwrap();
        watch_turn("p-quiet", "cursor", id);
        note_turn_closing("p-quiet", "cursor");
        std::fs::write(dir.join("manual.md"), "typed by hand").unwrap();
        finish_prompt(&conn, "p-quiet", id, false).unwrap();
        assert!(changes_for_prompt(&conn, id).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
        prompt_git::drop_repo("p-quiet");
    }
}

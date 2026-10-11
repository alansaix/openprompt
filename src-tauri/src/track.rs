//! Per-prompt file-change tracking. Mini-git snapshots the tree when a prompt
//! begins and when that same turn ends — not when the next prompt starts.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{LazyLock, Mutex};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::capture::parse::{Change, Edit};
use crate::prompt_git;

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
    // Empty baseline = first visit; seed it without treating the tree as new files.
    let seeded = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM baseline WHERE folder = ?1)",
            [folder],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
        != 0;

    let mut seen = HashSet::new();
    let mut n = 0;
    conn.execute_batch("BEGIN").map_err(err)?;
    let done = (|| -> Result<(), String> {
        // One file at a time. Holding every file plus the baseline table was
        // the whole project in memory twice.
        prompt_git::for_each_text_file(root, |path, content| {
            if !seen.insert(path.to_string()) {
                return Ok(());
            }
            let before: Option<String> = conn
                .query_row(
                    "SELECT content FROM baseline WHERE folder = ?1 AND path = ?2",
                    params![folder, path],
                    |r| r.get(0),
                )
                .optional()
                .map_err(err)?;
            if before.as_deref() == Some(content) {
                return Ok(());
            }
            if seeded {
                n += 1;
            }
            conn.execute(
                "INSERT OR REPLACE INTO baseline(folder, path, content) VALUES (?1, ?2, ?3)",
                params![folder, path, content],
            )
            .map_err(err)?;
            Ok(())
        })?;
        let stale: Vec<String> = conn
            .prepare("SELECT path FROM baseline WHERE folder = ?1")
            .map_err(err)?
            .query_map([folder], |r| r.get::<_, String>(0))
            .map_err(err)?
            .filter_map(Result::ok)
            .filter(|path| !seen.contains(path))
            .collect();
        for path in stale {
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
#[cfg(test)]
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
    close_open(conn, project_id, None)
}

/// Seal only this IDE's open prompts. Another IDE's turn is still writing files;
/// closing it here dropped those edits (Antigravity's diff arrived after Codex started).
pub fn close_open_source(conn: &Connection, project_id: &str, source: &str) -> Result<(), String> {
    close_open(conn, project_id, Some(source))
}

fn close_open(conn: &Connection, project_id: &str, source: Option<&str>) -> Result<(), String> {
    if project_id.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = match source {
        Some(source) => conn
            .prepare(
                "SELECT id FROM prompts
                 WHERE project_id = ?1 AND source = ?2 AND COALESCE(sealed, 0) = 0",
            )
            .map_err(err)?
            .query_map(params![project_id, source], |r| r.get(0))
            .map_err(err)?
            .filter_map(Result::ok)
            .collect(),
        None => conn
            .prepare("SELECT id FROM prompts WHERE project_id = ?1 AND COALESCE(sealed, 0) = 0")
            .map_err(err)?
            .query_map([project_id], |r| r.get(0))
            .map_err(err)?
            .filter_map(Result::ok)
            .collect(),
    };
    for id in ids {
        // Copilot's reply patches may not have gone quiet yet. The files it
        // wrote since this prompt's opening snapshot still belong to it.
        let import = source == Some("vscode");
        finish_prompt(conn, project_id, id, import)?;
    }
    match source {
        Some(source) => forget_source_turns(project_id, source),
        None => forget_project_turns(project_id),
    }
    Ok(())
}

/// Close IDE captures that have been quiet past the attribution window so
/// later hand edits stay on the Git tab. Agent Mode turns seal themselves.
///
/// A turn the transcript is still writing is timed from its last line, not
/// from when the prompt was sent. Claude often writes the first file many
/// minutes into the turn; sealing from the send time dropped that whole turn.
pub fn seal_idle_prompts(conn: &Connection) -> Result<usize, String> {
    let now = crate::store::now_ms();
    let cutoff = now.saturating_sub(ATTR_WINDOW_MS) as i64;
    let (live, stale) = split_open_turns(now);
    let mut n = 0;
    for (project_id, prompt_id, saw_tools) in stale {
        if prompt_is_sealed(conn, prompt_id) {
            continue;
        }
        finish_prompt(conn, &project_id, prompt_id, saw_tools)?;
        n += 1;
    }
    let ids: Vec<i64> = conn
        .prepare(
            "SELECT id FROM prompts
             WHERE COALESCE(sealed, 0) = 0 AND source != 'agent' AND at < ?1",
        )
        .map_err(err)?
        .query_map([cutoff], |r| r.get(0))
        .map_err(err)?
        .filter_map(Result::ok)
        .collect();
    for id in ids {
        if live.contains(&id) {
            continue;
        }
        seal_prompt(conn, id)?;
        n += 1;
    }
    Ok(n)
}

/// Turns still receiving transcript lines, and turns quiet long enough to close.
/// The quiet ones are removed from the open set.
fn split_open_turns(now: u64) -> (HashSet<i64>, Vec<(String, i64, bool)>) {
    with_turns(|m| {
        let mut live = HashSet::new();
        let mut quiet = Vec::new();
        for (key, turn) in m.iter() {
            if now.saturating_sub(turn.last_ms) < ATTR_WINDOW_MS {
                live.insert(turn.prompt_id);
            } else {
                quiet.push(key.clone());
            }
        }
        let stale = quiet
            .into_iter()
            .filter_map(|key| {
                let turn = m.remove(&key)?;
                Some((key.0, turn.prompt_id, turn.saw_tools))
            })
            .collect();
        (live, stale)
    })
}

/// A transcript line arrived for this turn. Keeps a long tool loop from being
/// sealed as idle while Claude is still working.
pub fn note_turn_seen(project_id: &str, source: &str) {
    if project_id.is_empty() || source == "agent" {
        return;
    }
    let now = crate::store::now_ms();
    with_turns(|m| {
        if let Some(turn) = m.get_mut(&(project_id.to_string(), source.to_string())) {
            turn.last_ms = now;
        }
    });
}

/// Snapshot all project folders as this prompt's starting tree (mini-git before).
pub fn begin_prompt(conn: &Connection, project_id: &str, prompt_id: i64) -> Result<(), String> {
    begin_prompts(conn, project_id, &[prompt_id], false, None)
}

/// Like [`begin_prompt`], for a prompt the IDE may log after its agent has
/// already written files (VS Code can append the request late). Files changed
/// since the previous snapshot and written on disk at or after `sent_ms` (else
/// the prompt's own time) are recorded on it. Older uncommitted work is not:
/// taking the whole previous window handed every hand edit since the last
/// prompt to this one.
pub fn begin_prompt_late(
    conn: &Connection,
    project_id: &str,
    prompt_id: i64,
    sent_ms: Option<u64>,
) -> Result<(), String> {
    begin_prompts(conn, project_id, &[prompt_id], true, sent_ms)
}

/// How far before a prompt was sent a write still counts as its own: file
/// times on FAT and network drives are only good to about two seconds.
const SENT_SLACK_MS: u64 = 2_000;

fn begin_prompts(
    conn: &Connection,
    project_id: &str,
    ids: &[i64],
    late: bool,
    sent_ms: Option<u64>,
) -> Result<(), String> {
    if project_id.is_empty() || ids.is_empty() {
        return Ok(());
    }
    let folders = folders_for_project(conn, project_id);
    if folders.is_empty() {
        return Ok(());
    }
    let (prev, sha) = match prompt_git::snapshot(project_id, &folders) {
        Ok(s) => s,
        Err(e) => {
            crate::paths::log_line(&format!("mini-git begin {project_id}: {e}"));
            return Ok(());
        }
    };
    for id in ids {
        conn.execute(
            "UPDATE prompts SET before_sha = ?1 WHERE id = ?2",
            params![sha, id],
        )
        .map_err(err)?;
    }
    if !late {
        return Ok(());
    }
    // The tree as it stood when the first of these was sent. `prev` (HEAD
    // before this capture) is only a fallback: Cursor logs a turn when it is
    // over, and by then a background or other-agent snapshot often already
    // held the turn's writes, or there was no snapshot at all.
    let base = earliest_sent(conn, ids, sent_ms)
        .and_then(|at| prompt_git::snapshot_before(project_id, at.saturating_sub(SENT_SLACK_MS)))
        .or(prev);
    match base.filter(|b| *b != sha) {
        Some(base) => record_late_writes(conn, project_id, ids, &base, &sha, sent_ms),
        None => Ok(()),
    }
}

fn earliest_sent(conn: &Connection, ids: &[i64], sent_ms: Option<u64>) -> Option<u64> {
    if sent_ms.is_some() {
        return sent_ms;
    }
    ids.iter()
        .filter_map(|id| {
            conn.query_row("SELECT at FROM prompts WHERE id = ?1", [id], |r| {
                r.get::<_, i64>(0)
            })
            .ok()
        })
        .min()
        .map(|at| at.max(0) as u64)
}

/// Files changed between `prev` and `sha` that were written after one of
/// `ids` was sent: each goes to the newest prompt sent before its write.
/// Deletions carry no time to judge by and are left to the transcript.
fn record_late_writes(
    conn: &Connection,
    project_id: &str,
    ids: &[i64],
    prev: &str,
    sha: &str,
    sent_ms: Option<u64>,
) -> Result<(), String> {
    let mut sent: Vec<(u64, i64)> = ids
        .iter()
        .filter_map(|id| {
            let at: i64 = conn
                .query_row("SELECT at FROM prompts WHERE id = ?1", [id], |r| r.get(0))
                .ok()?;
            Some((sent_ms.unwrap_or(at.max(0) as u64), *id))
        })
        .collect();
    sent.sort();
    let diffs = match prompt_git::diff_snapshots(project_id, prev, sha) {
        Ok(d) => d,
        Err(e) => {
            crate::paths::log_line(&format!("mini-git late {project_id}: {e}"));
            return Ok(());
        }
    };
    for d in diffs {
        if d.after.is_none() {
            continue;
        }
        let Some(written) = modified_ms(&Path::new(&d.folder).join(&d.path)) else {
            continue;
        };
        let Some((_, id)) = sent
            .iter()
            .rev()
            .find(|(at, _)| written + SENT_SLACK_MS >= *at)
        else {
            continue; // hand work from before the prompt
        };
        record(
            conn,
            *id,
            &d.folder,
            &d.path,
            d.before.as_deref(),
            d.after.as_deref(),
        )?;
    }
    Ok(())
}

fn modified_ms(path: &Path) -> Option<u64> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64)
}

/// Adopted prompts were saved before a workspace was known, so they never
/// took a starting snapshot. Snapshot the ones still open. The workspace is
/// proved by an edit that is already on disk, so these are late for every IDE.
// Called from the watcher's adoption, which tests replace with a recorder.
#[cfg_attr(test, allow(dead_code))]
pub fn snapshot_unstarted(conn: &Connection, project_id: &str, source: &str) -> Result<(), String> {
    let cutoff = crate::store::now_ms().saturating_sub(ATTR_WINDOW_MS);
    let ids: Vec<i64> = conn
        .prepare(
            "SELECT id FROM prompts
             WHERE project_id = ?1 AND source = ?2 AND before_sha IS NULL
               AND COALESCE(sealed, 0) = 0 AND at >= ?3
             ORDER BY at ASC, id ASC",
        )
        .map_err(err)?
        .query_map(params![project_id, source, cutoff], |r| r.get(0))
        .map_err(err)?
        .filter_map(Result::ok)
        .collect();
    // One snapshot for all of them; each late write goes to the newest prompt
    // sent before it.
    begin_prompts(conn, project_id, &ids, true, None)?;
    if let Some(id) = ids.last() {
        watch_turn_if_absent(project_id, source, *id);
    }
    Ok(())
}

/// Diff the mini-git window (begin → now), merge into `changes`, then seal.
/// The tree between those two snapshots is this turn — call when it ends.
pub fn settle_prompt(conn: &Connection, project_id: &str, prompt_id: i64) -> Result<(), String> {
    finish_prompt(conn, project_id, prompt_id, true)
}

/// Agent Mode's end of turn, given the files its tools named. The mini-git
/// window goes first: it holds the tree as the turn found it. Tool-named files
/// come after, and add only what snapshots skip (node_modules, dotfiles, big
/// files). The other way round, a baseline the background scan had already
/// moved mid-turn became the file's `before`, and the diff lost the start of
/// the turn.
pub fn settle_prompt_with_paths(
    conn: &Connection,
    project_id: &str,
    prompt_id: i64,
    paths: &[String],
) -> Result<(), String> {
    // Deleted from Captures while the agent worked: nothing to record on.
    if !prompt_exists(conn, prompt_id) {
        return Ok(());
    }
    settle_prompt(conn, project_id, prompt_id)?;
    if !paths.is_empty() {
        record_paths(conn, project_id, prompt_id, paths)?;
    }
    Ok(())
}

pub fn prompt_exists(conn: &Connection, prompt_id: i64) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM prompts WHERE id = ?1)",
        [prompt_id],
        |r| r.get::<_, i64>(0),
    )
    .is_ok_and(|n| n != 0)
}

/// Bring an open prompt's file list up to now from its mini-git window, the
/// way an IDE turn refreshes while it works. A sealed prompt is left alone.
pub fn sync_open_prompt(conn: &Connection, prompt_id: i64) -> Result<(), String> {
    let _apply = APPLY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT project_id, COALESCE(sealed, 0) FROM prompts WHERE id = ?1",
            [prompt_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(err)?;
    if let Some((project_id, 0)) = row {
        apply_minigit_locked(conn, &project_id, prompt_id, true);
    }
    Ok(())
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

/// One import at a time: the chat's live refresh and the turn's own settle
/// both record into the same prompt, and two at once could each insert a row
/// for the same file.
static APPLY_LOCK: Mutex<()> = Mutex::new(());

fn apply_minigit(conn: &Connection, project_id: &str, prompt_id: i64, import_tree: bool) {
    let _apply = APPLY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    apply_minigit_locked(conn, project_id, prompt_id, import_tree);
}

fn apply_minigit_locked(conn: &Connection, project_id: &str, prompt_id: i64, import_tree: bool) {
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

/// A deleted project's open turns go with it, so none seals into a dead id.
pub fn forget_project(project_id: &str) {
    forget_project_turns(project_id);
}

fn forget_project_turns(project_id: &str) {
    with_turns(|m| m.retain(|(pid, _), _| pid != project_id));
}

fn forget_source_turns(project_id: &str, source: &str) {
    with_turns(|m| m.retain(|(pid, src), _| pid != project_id || src != source));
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

/// A later transcript line arrived while this turn was already winding down.
/// Keeps the quiet timer from sealing in the middle of Copilot's reply patches.
pub fn nudge_closing_turn(project_id: &str, source: &str) {
    if project_id.is_empty() || source == "agent" {
        return;
    }
    let now = crate::store::now_ms();
    with_turns(|m| {
        if let Some(t) = m.get_mut(&(project_id.to_string(), source.to_string())) {
            if t.closing {
                t.last_ms = now;
            }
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
    if crate::paths::is_absolute(raw) {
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

/// Watched folder containing `abs_path` (longest prefix), however either is spelt.
pub fn folder_for_path(store: &Value, abs_path: &str) -> Option<String> {
    // Use the project's watched folders, not whatever prompts happened to list.
    crate::store::all_watched_folders(store)
        .into_iter()
        .map(|(f, _)| f)
        .filter(|f| crate::paths::is_within(f, abs_path))
        .max_by_key(|f| crate::paths::folder_key(f).len())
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
    // Same IDE only. An open Codex prompt must not take Antigravity's edit.
    let located: Option<(i64, i64)> = if project_id.is_empty() {
        conn.query_row(
            "SELECT id, at FROM prompts
             WHERE folder = ?1 AND source = ?2 AND COALESCE(sealed, 0) = 0
             ORDER BY at DESC, id DESC LIMIT 1",
            params![folder, source],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(err)?
    } else {
        conn.query_row(
            "SELECT id, at FROM prompts
             WHERE project_id = ?1 AND source = ?2 AND COALESCE(sealed, 0) = 0
               AND folder IS NOT NULL
             ORDER BY at DESC, id DESC LIMIT 1",
            params![project_id, source],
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
    if let Some((id, _)) = located {
        return Ok(Some(id));
    }
    // FileChange / GENERIC diffs often land after a quiet seal or after another
    // IDE's prompt closed this one. Keep them on this IDE's latest prompt.
    let sealed: Option<i64> = if project_id.is_empty() {
        conn.query_row(
            "SELECT id FROM prompts
             WHERE folder = ?1 AND source = ?2 AND at >= ?3
             ORDER BY at DESC, id DESC LIMIT 1",
            params![folder, source, cutoff],
            |r| r.get(0),
        )
        .optional()
        .map_err(err)?
    } else {
        conn.query_row(
            "SELECT id FROM prompts
             WHERE project_id = ?1 AND source = ?2 AND at >= ?3 AND folder IS NOT NULL
             ORDER BY at DESC, id DESC LIMIT 1",
            params![project_id, source, cutoff],
            |r| r.get(0),
        )
        .optional()
        .map_err(err)?
    };
    Ok(sealed)
}

/// Re-home recent unassigned prompts of `source` into `folder`.
pub fn adopt_unassigned(
    conn: &Connection,
    folder: &str,
    project_id: &str,
    source: &str,
) -> Result<usize, String> {
    let cutoff = crate::store::now_ms().saturating_sub(10 * 60 * 1000);
    let waiting: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM prompts
                WHERE project_id = ?1 AND source = ?2 AND at >= ?3)",
            params![crate::store::UNASSIGNED, source, cutoff],
            |r| r.get(0),
        )
        .map_err(err)?;
    if !waiting {
        return Ok(0);
    }
    // Captured with no folder, so with no branch either: the one the folder is
    // on now is the one it was typed on, minutes ago.
    let (branch, sha) = crate::git::head(folder);
    let adopted = conn
        .execute(
            "UPDATE prompts SET folder = ?1, project_id = ?2,
             branch = COALESCE(branch, ?6), commit_sha = COALESCE(commit_sha, ?7)
         WHERE project_id = ?3 AND source = ?4 AND at >= ?5",
            params![
                folder,
                project_id,
                crate::store::UNASSIGNED,
                source,
                cutoff,
                branch,
                sha
            ],
        )
        .map_err(err)?;
    if adopted > 0 {
        crate::usage_sync::changed();
    }
    Ok(adopted)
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
    if !prompt_is_sealed(conn, prompt_id) {
        watch_turn_if_absent(project_id, source, prompt_id);
    }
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
            // The hunk may arrive before the file is written (Codex, Antigravity)
            // or after (Cursor). Apply it in whichever direction matches disk.
            None => {
                let disk = std::fs::read_to_string(&edit.path).map_err(err)?;
                let forward = if *all {
                    disk.replace(old, new)
                } else {
                    disk.replacen(old, new, 1)
                };
                if forward != disk {
                    (Some(disk), Some(forward))
                } else {
                    let back = if *all {
                        disk.replace(new, old)
                    } else {
                        disk.replacen(new, old, 1)
                    };
                    (Some(back), Some(disk))
                }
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

/// Files a turn's transcript named, `(folder, relative path)`, each with the
/// changes it logged for that file, in order.
pub type Named = std::collections::BTreeMap<(String, String), Vec<Change>>;

/// Rescan: what a past turn did to the files `keep` (folder, relative path)
/// says are its own, as the mini-git window `base` → `end` holds them. Other
/// files in that window may be another agent's or the user's.
///
/// No `base` means no snapshot predates the turn (the project's first). Then
/// each `named` file the turn only replaced text in is rebuilt by undoing
/// those replacements, newest first, on the `end` tree.
pub fn recover_changes(
    conn: &Connection,
    project_id: &str,
    prompt_id: i64,
    window: (Option<&str>, &str),
    named: &Named,
    keep: impl Fn(&str, &str) -> bool,
) -> usize {
    let (base, end) = window;
    let mut n = 0;
    if let Some(base) = base {
        for d in prompt_git::diff_snapshots(project_id, base, end).unwrap_or_default() {
            if !keep(&d.folder, &d.path) {
                continue;
            }
            let (b, a) = (d.before.as_deref(), d.after.as_deref());
            if record(conn, prompt_id, &d.folder, &d.path, b, a).is_ok() {
                n += 1;
            }
        }
        return n;
    }
    for ((folder, rel), changes) in named {
        let Some(after) = prompt_git::file_at(project_id, end, folder, rel) else {
            continue;
        };
        let Some(before) = undo_replacements(&after, changes) else {
            continue;
        };
        if record(conn, prompt_id, folder, rel, Some(&before), Some(&after)).is_ok() {
            n += 1;
        }
    }
    n
}

/// `after` with `changes` undone, newest first. `None` unless every change is
/// a replacement whose new text is still there to take back.
fn undo_replacements(after: &str, changes: &[Change]) -> Option<String> {
    let mut text = after.to_string();
    for c in changes.iter().rev() {
        let Change::Replace { old, new, all } = c else {
            return None;
        };
        if new.is_empty() || !text.contains(new.as_str()) {
            return None;
        }
        text = if *all {
            text.replace(new.as_str(), old)
        } else {
            text.replacen(new.as_str(), old, 1)
        };
    }
    (text != after).then_some(text)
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
    crate::usage_sync::changed();
    Ok(())
}

fn resolve_change_path(folder: Option<&str>, path: &str) -> Option<String> {
    if crate::paths::is_absolute(path) {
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
    if n > 0 {
        crate::usage_sync::changed();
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
    if !reverted.is_empty() {
        crate::usage_sync::changed();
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

    /// A sealed prompt keeps only the edits recorded on that turn. A later
    /// scan must not attach new files to it.
    #[test]
    fn sealed_prompt_keeps_only_its_own_edits() {
        let (conn, dir) = setup("seal");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("keep.md"), "a").unwrap();
        std::fs::write(dir.join("noise.md"), "n").unwrap();
        scan(&conn, &folder).unwrap();

        crate::db::insert(&conn, "p1", "edit keep", "cursor", 1, None, Some(&folder)).unwrap();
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

    /// A Claude turn is still the open one long after the prompt was sent.
    /// Sealing from the send time dropped every file it wrote after minute ten.
    #[test]
    fn a_live_turn_is_not_sealed_for_being_old() {
        let (conn, dir) = setup("idle-live");
        let folder = dir.to_string_lossy().into_owned();
        crate::db::insert(
            &conn,
            "p-idle-live",
            "still working",
            "claude",
            1,
            None,
            Some(&folder),
        )
        .unwrap();
        let live_id = conn.last_insert_rowid();
        super::watch_turn("p-idle-live", "claude", live_id);
        crate::db::insert(
            &conn,
            "p-idle-live",
            "abandoned",
            "claude",
            1,
            None,
            Some(&folder),
        )
        .unwrap();
        let old_id = conn.last_insert_rowid();
        super::seal_idle_prompts(&conn).unwrap();
        assert!(!super::prompt_is_sealed(&conn, live_id));
        assert!(super::prompt_is_sealed(&conn, old_id));
        let _ = std::fs::remove_dir_all(&dir);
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

    /// The reported Cursor bug: Cursor logs a turn once it is over, and a
    /// snapshot taken mid-turn (the background tick, another agent's turn)
    /// already held its write, so HEAD before the capture showed nothing. The
    /// window starts at the snapshot from before the prompt was sent.
    #[test]
    fn late_turn_counts_from_the_snapshot_before_it_was_sent() {
        let (conn, dir) = setup("late-base");
        let project = "p-late-base";
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("index.html"), "<h1>Claude</h1>").unwrap();
        scan(&conn, &folder).unwrap();
        prompt_git::commit_snapshot(project, std::slice::from_ref(&folder)).unwrap();
        // Commit times are whole seconds; the send is clear of the first one.
        std::thread::sleep(std::time::Duration::from_millis(3_100));
        let sent = crate::store::now_ms();
        std::fs::write(dir.join("index.html"), "<h1>cursor</h1>").unwrap();
        prompt_git::commit_snapshot(project, std::slice::from_ref(&folder)).unwrap();

        crate::db::insert(
            &conn,
            project,
            "rename",
            "cursor",
            sent + 90_000,
            None,
            Some(&folder),
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        begin_prompt_late(&conn, project, id, Some(sent)).unwrap();

        let c = changes_for_prompt(&conn, id);
        assert_eq!(c.len(), 1, "the turn's write is the prompt's: {c:?}");
        assert_eq!(c[0]["before"], "<h1>Claude</h1>");
        assert_eq!(c[0]["after"], "<h1>cursor</h1>");
        let _ = std::fs::remove_dir_all(&dir);
        prompt_git::drop_repo(project);
    }

    /// Rescan of a turn older than every snapshot: its logged replacements,
    /// undone newest first on the later tree, give the file it started from.
    #[test]
    fn a_turn_before_any_snapshot_is_rebuilt_from_its_replacements() {
        let (conn, dir) = setup("undo");
        let project = "p-undo";
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(
            dir.join("index.html"),
            "<title>cursor</title><h1>cursor</h1>",
        )
        .unwrap();
        let end = prompt_git::commit_snapshot(project, std::slice::from_ref(&folder)).unwrap();
        crate::db::insert(&conn, project, "rename", "cursor", 1, None, Some(&folder)).unwrap();
        let id = conn.last_insert_rowid();
        let replace = |old: &str, new: &str| Change::Replace {
            old: old.into(),
            new: new.into(),
            all: false,
        };
        let mut named = Named::new();
        named.insert(
            (folder.clone(), "index.html".into()),
            vec![
                replace("<title>Claude</title>", "<title>cursor</title>"),
                replace("<h1>Claude</h1>", "<h1>cursor</h1>"),
            ],
        );
        let none = |_: &str, _: &str| false;
        assert_eq!(
            recover_changes(&conn, project, id, (None, &end), &named, none),
            1
        );
        let c = changes_for_prompt(&conn, id);
        assert_eq!(c[0]["before"], "<title>Claude</title><h1>Claude</h1>");
        assert_eq!(c[0]["after"], "<title>cursor</title><h1>cursor</h1>");

        // A replacement whose new text is gone (edited since) is not guessed at.
        let mut stale = Named::new();
        stale.insert(
            (folder.clone(), "index.html".into()),
            vec![replace("a", "<b>gone</b>")],
        );
        assert_eq!(
            recover_changes(&conn, project, id, (None, &end), &stale, none),
            0
        );
        let _ = std::fs::remove_dir_all(&dir);
        prompt_git::drop_repo(project);
    }

    /// VS Code writes the prompt line after the agent has already edited.
    /// The opening snapshot is the end of the window; the parent tree is the start.
    #[test]
    fn vscode_prompt_after_the_edit_owns_that_edit() {
        let (conn, dir) = setup("vscode-late");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("keep.md"), "a").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(
            &conn,
            "p-vscode-late",
            "earlier",
            "cursor",
            1,
            None,
            Some(&folder),
        )
        .unwrap();
        let earlier = conn.last_insert_rowid();
        begin_prompt(&conn, "p-vscode-late", earlier).unwrap();

        std::fs::write(dir.join("keep.md"), "from vscode").unwrap();
        crate::db::insert(
            &conn,
            "p-vscode-late",
            "change it",
            "vscode",
            2,
            None,
            Some(&folder),
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        begin_prompt_late(&conn, "p-vscode-late", id, None).unwrap();
        watch_turn("p-vscode-late", "vscode", id);
        end_turn(&conn, "p-vscode-late", "vscode").unwrap();

        let c = changes_for_prompt(&conn, id);
        assert_eq!(
            c.len(),
            1,
            "vscode prompt should own the edit already on disk"
        );
        assert_eq!(c[0]["path"], "keep.md");
        assert_eq!(c[0]["before"], "a");
        assert_eq!(c[0]["after"], "from vscode");
        assert!(
            changes_for_prompt(&conn, earlier).is_empty(),
            "the previous prompt does not receive the vscode edit"
        );

        let _ = std::fs::remove_dir_all(&dir);
        prompt_git::drop_repo("p-vscode-late");
    }

    /// A VS Code prompt that changed nothing must not inherit the previous tree,
    /// and an early IDE must not claim edits that were already on disk.
    #[test]
    fn late_hello_and_early_prompt_do_not_steal_a_tree() {
        let (conn, dir) = setup("late-hello");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("keep.md"), "a").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(
            &conn,
            "p-late-hello",
            "seed",
            "cursor",
            1,
            None,
            Some(&folder),
        )
        .unwrap();
        begin_prompt(&conn, "p-late-hello", conn.last_insert_rowid()).unwrap();

        crate::db::insert(
            &conn,
            "p-late-hello",
            "hello from vscode",
            "vscode",
            2,
            None,
            Some(&folder),
        )
        .unwrap();
        let hello = conn.last_insert_rowid();
        begin_prompt_late(&conn, "p-late-hello", hello, None).unwrap();
        watch_turn("p-late-hello", "vscode", hello);
        end_turn(&conn, "p-late-hello", "vscode").unwrap();
        assert!(changes_for_prompt(&conn, hello).is_empty());

        std::fs::write(dir.join("keep.md"), "already written").unwrap();
        crate::db::insert(
            &conn,
            "p-late-hello",
            "next cursor prompt",
            "cursor",
            3,
            None,
            Some(&folder),
        )
        .unwrap();
        let cursor = conn.last_insert_rowid();
        begin_prompt(&conn, "p-late-hello", cursor).unwrap();
        watch_turn("p-late-hello", "cursor", cursor);
        end_turn(&conn, "p-late-hello", "cursor").unwrap();
        assert!(
            changes_for_prompt(&conn, cursor).is_empty(),
            "an early prompt starts at the tree it found, including edits already there"
        );

        let _ = std::fs::remove_dir_all(&dir);
        prompt_git::drop_repo("p-late-hello");
    }

    /// Codex and Antigravity can report the hunk before the file is saved.
    #[test]
    fn replace_applies_when_disk_still_has_the_old_text() {
        let (conn, dir) = setup("replace-old");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("keep.md"), "seed").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(&conn, "p1", "edit server", "codex", 1, None, Some(&folder)).unwrap();
        let id = conn.last_insert_rowid();
        let path = dir.join("fresh.txt");
        std::fs::write(&path, "old line\n").unwrap();
        record_edit(
            &conn,
            &folder,
            "p1",
            "codex",
            &Edit {
                path: path.to_string_lossy().into_owned(),
                before: None,
                change: Change::Replace {
                    old: "old line".into(),
                    new: "new line".into(),
                    all: false,
                },
            },
        )
        .unwrap();
        let c = changes_for_prompt(&conn, id);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["path"], "fresh.txt");
        assert_eq!(c[0]["before"], "old line\n");
        assert_eq!(c[0]["after"], "new line\n");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file diff that arrives after the prompt was sealed still belongs to that IDE.
    #[test]
    fn edit_after_seal_stays_on_that_sources_prompt() {
        let (conn, dir) = setup("after-seal");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("server.js"), "console.log(\"old\");\n").unwrap();
        scan(&conn, &folder).unwrap();
        let now = crate::store::now_ms();
        crate::db::insert(
            &conn,
            "p-after-seal",
            "use antigravity",
            "antigravity",
            now,
            None,
            Some(&folder),
        )
        .unwrap();
        let anti = conn.last_insert_rowid();
        seal_prompt(&conn, anti).unwrap();
        crate::db::insert(
            &conn,
            "p-after-seal",
            "use codex",
            "codex",
            now + 1,
            None,
            Some(&folder),
        )
        .unwrap();
        let codex = conn.last_insert_rowid();

        let path = dir.join("server.js");
        std::fs::write(&path, "console.log(\"Anti\");\n").unwrap();
        record_edit(
            &conn,
            &folder,
            "p-after-seal",
            "antigravity",
            &Edit {
                path: path.to_string_lossy().into_owned(),
                before: None,
                change: Change::Replace {
                    old: "console.log(\"old\");".into(),
                    new: "console.log(\"Anti\");".into(),
                    all: false,
                },
            },
        )
        .unwrap();

        let anti_changes = changes_for_prompt(&conn, anti);
        assert_eq!(anti_changes.len(), 1);
        assert_eq!(anti_changes[0]["path"], "server.js");
        assert_eq!(anti_changes[0]["after"], "console.log(\"Anti\");\n");
        assert!(changes_for_prompt(&conn, codex).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Starting a prompt in one IDE must not close another IDE's open turn.
    #[test]
    fn another_ides_prompt_does_not_seal_this_turn() {
        let (conn, dir) = setup("cross-seal");
        let folder = dir.to_string_lossy().into_owned();
        let now = crate::store::now_ms();
        crate::db::insert(
            &conn,
            "p-cross",
            "from anti",
            "antigravity",
            now,
            None,
            Some(&folder),
        )
        .unwrap();
        let anti = conn.last_insert_rowid();
        crate::db::insert(
            &conn,
            "p-cross",
            "from codex",
            "codex",
            now + 1,
            None,
            Some(&folder),
        )
        .unwrap();
        let codex = conn.last_insert_rowid();
        close_open_source(&conn, "p-cross", "codex").unwrap();
        assert!(!prompt_is_sealed(&conn, anti));
        assert!(prompt_is_sealed(&conn, codex));

        let _ = std::fs::remove_dir_all(&dir);
        prompt_git::drop_repo("p-cross");
    }

    /// Uncommitted hand work from before a VS Code prompt stays on the Git tab.
    /// Only what was written after the request was sent is that prompt's.
    #[test]
    fn vscode_prompt_does_not_take_earlier_hand_work() {
        let (conn, dir) = setup("vscode-hand");
        let pid = "p-vscode-hand";
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("keep.md"), "a\n").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(&conn, pid, "earlier", "cursor", 1, None, Some(&folder)).unwrap();
        begin_prompt(&conn, pid, conn.last_insert_rowid()).unwrap();

        // Typed by hand ten minutes before the prompt, never committed.
        let draft = dir.join("draft.md");
        std::fs::write(&draft, "my own work\n").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
        std::fs::File::options()
            .write(true)
            .open(&draft)
            .unwrap()
            .set_modified(old)
            .unwrap();
        // The agent's first write lands before VS Code logs the request.
        std::fs::write(dir.join("keep.md"), "from the agent\n").unwrap();

        let now = crate::store::now_ms();
        crate::db::insert(&conn, pid, "change it", "vscode", now, None, Some(&folder)).unwrap();
        let id = conn.last_insert_rowid();
        begin_prompt_late(&conn, pid, id, Some(now - 1_000)).unwrap();
        watch_turn(pid, "vscode", id);
        end_turn(&conn, pid, "vscode").unwrap();

        let c = changes_for_prompt(&conn, id);
        assert_eq!(c.len(), 1, "only the agent's file: {c:?}");
        assert_eq!(c[0]["path"], "keep.md");
        assert_eq!(c[0]["before"], "a\n");
        assert_eq!(c[0]["after"], "from the agent\n");

        let _ = std::fs::remove_dir_all(&dir);
        prompt_git::drop_repo(pid);
    }

    /// Cursor logs a turn once it is over: its prompt arrives after the files
    /// changed, and after the background scan took them as the baseline, so
    /// the transcript's own hunk no longer applies. The edit is still its own.
    #[test]
    fn cursor_turn_logged_after_its_edits_keeps_them() {
        let (conn, dir) = setup("cursor-late");
        let pid = "p-cursor-late";
        let folder = dir.to_string_lossy().into_owned();
        let page = dir.join("index.html");
        std::fs::write(&page, "<title>codex text</title>\n").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(&conn, pid, "earlier", "codex", 1, None, Some(&folder)).unwrap();
        begin_prompt(&conn, pid, conn.last_insert_rowid()).unwrap();

        // Sent, then edited - and the 15 s scan got there before the transcript.
        let sent = crate::store::now_ms();
        std::fs::write(&page, "<title>cursor text</title>\n").unwrap();
        scan(&conn, &folder).unwrap();

        let now = crate::store::now_ms();
        crate::db::insert(&conn, pid, "rename it", "cursor", now, None, Some(&folder)).unwrap();
        let id = conn.last_insert_rowid();
        begin_prompt_late(&conn, pid, id, Some(sent)).unwrap();
        watch_turn(pid, "cursor", id);
        record_edit(
            &conn,
            &folder,
            pid,
            "cursor",
            &Edit {
                path: page.to_string_lossy().into_owned(),
                before: None,
                change: Change::Replace {
                    old: "<title>codex text</title>".into(),
                    new: "<title>cursor text</title>".into(),
                    all: false,
                },
            },
        )
        .unwrap();
        end_turn(&conn, pid, "cursor").unwrap();

        let c = changes_for_prompt(&conn, id);
        assert_eq!(c.len(), 1, "{c:?}");
        assert_eq!(c[0]["path"], "index.html");
        assert_eq!(c[0]["before"], "<title>codex text</title>\n");
        assert_eq!(c[0]["after"], "<title>cursor text</title>\n");

        let _ = std::fs::remove_dir_all(&dir);
        prompt_git::drop_repo(pid);
    }

    /// Agent Mode: the background scan can move the baseline while the agent
    /// is still writing. The turn's diff still starts at the tree it found.
    #[test]
    fn agent_turn_diff_starts_where_the_turn_did() {
        let (conn, dir) = setup("agent-mid-scan");
        let pid = "p-agent-mid-scan";
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("app.ts"), "v1\n").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(&conn, pid, "build it", "agent", 1, None, Some(&folder)).unwrap();
        let id = conn.last_insert_rowid();
        begin_prompt(&conn, pid, id).unwrap();

        std::fs::write(dir.join("app.ts"), "v2\n").unwrap();
        scan(&conn, &folder).unwrap(); // the 15-second loop, mid-turn
        std::fs::write(dir.join("app.ts"), "v3\n").unwrap();
        // and a file only a shell command wrote, which no tool names
        std::fs::write(dir.join("gen.ts"), "generated\n").unwrap();

        // relative, as Cursor and Codex report it
        let tool_paths = vec!["app.ts".to_string()];
        settle_prompt_with_paths(&conn, pid, id, &tool_paths).unwrap();

        let c = changes_for_prompt(&conn, id);
        assert_eq!(c.len(), 2, "{c:?}");
        assert_eq!(c[0]["path"], "app.ts");
        assert_eq!(c[0]["before"], "v1\n");
        assert_eq!(c[0]["after"], "v3\n");
        assert_eq!(c[1]["path"], "gen.ts");

        let _ = std::fs::remove_dir_all(&dir);
        prompt_git::drop_repo(pid);
    }

    /// Captures deleted while the agent still works: the turn's end must not
    /// write change rows for a prompt that no longer exists.
    #[test]
    fn a_prompt_deleted_mid_turn_leaves_no_rows() {
        let (conn, dir) = setup("agent-deleted");
        let pid = "p-agent-deleted";
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("app.ts"), "v1\n").unwrap();
        scan(&conn, &folder).unwrap();
        // an earlier prompt keeps the folder known, as the project's settings do
        crate::db::insert(&conn, pid, "earlier", "cursor", 0, None, Some(&folder)).unwrap();
        seal_prompt(&conn, conn.last_insert_rowid()).unwrap();
        crate::db::insert(&conn, pid, "build it", "agent", 1, None, Some(&folder)).unwrap();
        let id = conn.last_insert_rowid();
        begin_prompt(&conn, pid, id).unwrap();
        std::fs::write(dir.join("app.ts"), "v2\n").unwrap();
        // a dotfile: snapshots skip it, so only the tool's path records it
        std::fs::write(dir.join(".env"), "KEY=1\n").unwrap();

        crate::db::delete_prompts(&conn, &[id]).unwrap();
        sync_open_prompt(&conn, id).unwrap();
        let paths = ["app.ts".to_string(), ".env".to_string()];
        settle_prompt_with_paths(&conn, pid, id, &paths).unwrap();
        let orphans: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM changes WHERE prompt_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(orphans, 0);

        let _ = std::fs::remove_dir_all(&dir);
        prompt_git::drop_repo(pid);
    }

    /// While a turn runs, its file list comes from the mini-git window, so it
    /// is right whenever the chat asks - not only from the moment it mounted.
    #[test]
    fn open_prompt_syncs_its_changes_on_demand() {
        let (conn, dir) = setup("agent-sync");
        let pid = "p-agent-sync";
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("app.ts"), "v1\n").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(&conn, pid, "build it", "agent", 1, None, Some(&folder)).unwrap();
        let id = conn.last_insert_rowid();
        begin_prompt(&conn, pid, id).unwrap();

        std::fs::write(dir.join("app.ts"), "v2\n").unwrap();
        sync_open_prompt(&conn, id).unwrap();
        let c = changes_for_prompt(&conn, id);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["after"], "v2\n");

        std::fs::write(dir.join("app.ts"), "v3\n").unwrap();
        sync_open_prompt(&conn, id).unwrap();
        let c = changes_for_prompt(&conn, id);
        assert_eq!(c.len(), 1, "one row per file, updated in place");
        assert_eq!(c[0]["before"], "v1\n");
        assert_eq!(c[0]["after"], "v3\n");

        // sealed: later edits are not this turn's
        settle_prompt(&conn, pid, id).unwrap();
        std::fs::write(dir.join("later.ts"), "by hand\n").unwrap();
        sync_open_prompt(&conn, id).unwrap();
        assert_eq!(changes_for_prompt(&conn, id).len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
        prompt_git::drop_repo(pid);
    }

    /// Mini-git rows keep the file's exact text, so Revert finds the file
    /// unchanged and restores it (a trimmed `after` never matched disk).
    #[test]
    fn minigit_rows_keep_exact_text_and_revert() {
        let (conn, dir) = setup("exact-text");
        let pid = "p-exact-text";
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("keep.md"), "  indented\none\n").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(&conn, pid, "edit keep", "cursor", 1, None, Some(&folder)).unwrap();
        let id = conn.last_insert_rowid();
        begin_prompt(&conn, pid, id).unwrap();
        watch_turn(pid, "cursor", id);
        std::fs::write(dir.join("keep.md"), "  indented\ntwo\n").unwrap();
        end_turn(&conn, pid, "cursor").unwrap();

        let c = changes_for_prompt(&conn, id);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["before"], "  indented\none\n");
        assert_eq!(c[0]["after"], "  indented\ntwo\n");
        let r = revert_prompt(&conn, &folder, id).unwrap();
        assert!(r["skipped"].as_array().unwrap().is_empty(), "{r}");
        assert_eq!(
            std::fs::read_to_string(dir.join("keep.md")).unwrap(),
            "  indented\none\n"
        );

        let _ = std::fs::remove_dir_all(&dir);
        prompt_git::drop_repo(pid);
    }

    /// Copilot appends the user text before it edits. Closing that still-open
    /// prompt must keep the files written after the opening snapshot.
    #[test]
    fn vscode_prompt_keeps_edits_written_after_the_user_line() {
        let (conn, dir) = setup("vscode-after");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("keep.md"), "placeholder").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(
            &conn,
            "p-vscode-after",
            "update the text",
            "vscode",
            1,
            None,
            Some(&folder),
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        begin_prompt_late(&conn, "p-vscode-after", id, None).unwrap();
        watch_turn("p-vscode-after", "vscode", id);

        std::fs::write(dir.join("keep.md"), "vscode").unwrap();
        close_open_source(&conn, "p-vscode-after", "vscode").unwrap();

        let c = changes_for_prompt(&conn, id);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["path"], "keep.md");
        assert_eq!(c[0]["before"], "placeholder");
        assert_eq!(c[0]["after"], "vscode");
        assert!(prompt_is_sealed(&conn, id));

        let _ = std::fs::remove_dir_all(&dir);
        prompt_git::drop_repo("p-vscode-after");
    }
}

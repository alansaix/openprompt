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


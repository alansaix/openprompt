//! Rescan: replay a project's transcripts up to where the watcher has already
//! read them, and fill in what live capture missed - prompts it dropped, a
//! turn's file changes, and its token usage.
//!
//! Lines past the watcher's offset are left to the watcher. Running it again
//! adds nothing: prompts dedupe by line, and only a finished turn with no
//! file changes (or no usage) gets any.

use std::collections::HashSet;
use std::io::{BufRead, Read};
use std::path::Path;

use rusqlite::{params, Connection};
use serde_json::{json, Value};

use super::parse::{extract_edits, extract_folder, extract_prompt, source_for, user_turn};
use super::watch;
use crate::paths::log_line;

/// A file a turn wrote is attributed only from snapshots this close to when
/// it was sent (file clocks on FAT and network drives are good to ~2s).
const SENT_SLACK_MS: u64 = 2_000;
/// How much of one turn's lines is kept to look for the files it mentions.
const SAID_CAP: usize = 8 * 1024 * 1024;

#[derive(Default)]
struct Found {
    prompts: usize,
    changes: usize,
    usage: usize,
}

/// One user turn being replayed.
struct Turn {
    prompt: i64,
    sent: u64,
    folder: Option<String>,
    /// Finished and holding no file changes: recover them at its end.
    needs_changes: bool,
    /// Files its edit tools reported, with what they logged.
    named: crate::track::Named,
    /// Its lines: a file changed by a shell command (`sed -i`) is only named there.
    said: String,
}

/// Fill the gaps in `project_id`'s captures. Returns what was added.
pub fn rescan(project_id: &str) -> Result<Value, String> {
    if !watch::engine_on() {
        return Err("IDE capture is off - turn it on in Settings first.".into());
    }
    let store = crate::store::read_store();
    if !crate::store::is_active(&store, project_id) {
        return Err("This project is paused, so nothing is captured for it.".into());
    }
    // Nothing from before the project existed: first launch does not import
    // history either.
    let since = store["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(project_id)))
        .and_then(|p| p["createdAt"].as_u64())
        .unwrap_or(0);
    let conn = crate::db::open()?;
    let offsets = watch::load_offsets();
    let snapshots = crate::prompt_git::snapshots(project_id);
    let mut found = Found::default();
    for root in crate::paths::transcript_roots() {
        if !root.exists() {
            continue;
        }
        for path in watch::walkdir_jsonl(&root) {
            let Some(source) = source_for(&path) else {
                continue;
            };
            if store["settings"]["sources"][source].as_bool() == Some(false) {
                continue;
            }
            // Never read by the watcher: it will read it from the start itself.
            let Some(&upto) = offsets.get(&path) else {
                continue;
            };
            if modified_ms(&path) < since {
                continue;
            }
            let ctx = Ctx {
                conn: &conn,
                store: &store,
                project_id,
                source,
                path: &path,
                since,
                snapshots: &snapshots,
            };
            if let Err(e) = replay(&ctx, upto, &mut found) {
                log_line(&format!("rescan {} err={e}", path.display()));
            }
        }
    }
    if found.prompts + found.changes + found.usage > 0 {
        crate::commands::mark_dirty(project_id);
        crate::usage_sync::changed();
    }
    log_line(&format!(
        "rescan {project_id}: {} prompts, {} file changes, {} usage",
        found.prompts, found.changes, found.usage
    ));
    Ok(json!({ "prompts": found.prompts, "changes": found.changes, "usage": found.usage }))
}

struct Ctx<'a> {
    conn: &'a Connection,
    store: &'a Value,
    project_id: &'a str,
    source: &'static str,
    path: &'a Path,
    since: u64,
    snapshots: &'a [(u64, String)],
}

fn replay(ctx: &Ctx, upto: u64, found: &mut Found) -> Result<(), String> {
    let file = std::fs::File::open(crate::paths::readable(ctx.path)).map_err(|e| e.to_string())?;
    let mut proved: Option<Option<String>> = None;
    let mut turn: Option<Turn> = None;
    let mut tally = super::tokens::Tally::default();
    let mut billed = super::tokens::Billed::new();
    for raw in std::io::BufReader::new(file.take(upto)).split(b'\n') {
        let raw = raw.map_err(|e| e.to_string())?;
        let line = String::from_utf8_lossy(raw.strip_suffix(b"\r").unwrap_or(&raw)).into_owned();
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(text) = extract_prompt(ctx.source, &v) {
            let next = open_turn(ctx, &line, &v, &text, &mut proved, found);
            close(ctx, turn.take(), found);
            let bill = next.as_ref().and_then(|(t, bill)| bill.then_some(t.prompt));
            tally.begin(bill);
            // VS Code's agent host keeps the request's tokens in its own store.
            if let (Some(p), Some(ev)) = (bill, super::copilot::event_id(&v)) {
                if let Some((t, model)) = super::copilot::usage(&ev) {
                    super::tokens::bill(&mut billed, p, t, model);
                }
            }
            turn = next.map(|(t, _)| t);
        } else if user_turn(ctx.source, &v).is_some() {
            // One of OpenPrompt's own asks: what it bills is no prompt's.
            tally.begin(None);
        }
        super::tokens::replay(&mut tally, ctx.source, &v, &mut billed);
        if let Some(t) = turn.as_mut().filter(|t| t.needs_changes) {
            if t.said.len() < SAID_CAP {
                t.said.push_str(&line);
                t.said.push('\n');
            }
            for e in extract_edits(ctx.source, &v) {
                let Some(folder) = watch::edit_folder(ctx.store, t.folder.as_deref(), &e.path)
                else {
                    continue;
                };
                let mine = crate::store::project_for_folder(ctx.store, &folder);
                let Some(rel) = crate::paths::relative_to(&folder, &e.path) else {
                    continue;
                };
                if mine.as_deref() == Some(ctx.project_id) {
                    t.named.entry((folder, rel)).or_default().push(e.change);
                }
            }
        }
    }
    close(ctx, turn.take(), found);
    for (prompt, (tokens, model)) in billed {
        if crate::db::begin_usage(ctx.conn, prompt, &ctx.path.to_string_lossy()).is_ok()
            && crate::db::add_usage(ctx.conn, prompt, &tokens, model.as_deref()).is_ok()
        {
            found.usage += 1;
        }
    }
    Ok(())
}

/// The turn a prompt line starts, and whether its usage is still to fill.
/// `None` when the prompt is another project's, or cannot be placed in time.
fn open_turn(
    ctx: &Ctx,
    line: &str,
    v: &Value,
    text: &str,
    proved: &mut Option<Option<String>>,
    found: &mut Found,
) -> Option<(Turn, bool)> {
    let dedupe = watch::line_dedupe_id(ctx.path, line);
    let sent = line_ms(ctx.source, v);
    let counts = super::tokens::counts(ctx.source);
    if let Some(id) = crate::db::prompt_by_dedupe(ctx.conn, &dedupe) {
        let (project, at, folder, sealed): (String, i64, Option<String>, bool) = ctx
            .conn
            .query_row(
                "SELECT project_id, at, folder, COALESCE(sealed, 0) != 0 FROM prompts WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .ok()?;
        if project != ctx.project_id {
            return None;
        }
        // A turn still open is the watcher's to settle.
        let bill = sealed && counts && usage_total(ctx.conn, id) == 0;
        let turn = Turn {
            prompt: id,
            sent: sent.unwrap_or(at.max(0) as u64),
            folder,
            needs_changes: sealed && change_count(ctx.conn, id) == 0,
            named: Default::default(),
            said: String::new(),
        };
        return Some((turn, bill));
    }
    // Dropped live. Placed at the time it was sent, which only some lines carry.
    let at = sent.filter(|&t| t >= ctx.since)?;
    let folder = folder_for(ctx, v, proved)?;
    if crate::store::project_for_folder(ctx.store, &folder).as_deref() != Some(ctx.project_id) {
        return None;
    }
    let inserted = crate::db::insert(
        ctx.conn,
        ctx.project_id,
        text,
        ctx.source,
        at,
        Some(&dedupe),
        Some(&folder),
    )
    .ok()?;
    if !inserted {
        return None;
    }
    let id = ctx.conn.last_insert_rowid();
    // Finished long ago: live attribution must not reopen it.
    let _ = crate::track::seal_prompt(ctx.conn, id);
    found.prompts += 1;
    let turn = Turn {
        prompt: id,
        sent: at,
        folder: Some(folder),
        needs_changes: true,
        named: Default::default(),
        said: String::new(),
    };
    Some((turn, counts))
}

/// The workspace of a dropped prompt, the way live capture now resolves it:
/// the line's own folder, or - when that only holds watched folders, or there
/// is none - the first watched folder the transcript names.
fn folder_for(ctx: &Ctx, v: &Value, proved: &mut Option<Option<String>>) -> Option<String> {
    let watched = crate::store::all_watched_folders(ctx.store);
    match extract_folder(ctx.source, ctx.path, v) {
        Some(f) if !watch::holds_watched(&watched, &f) => {
            Some(crate::store::watched_spelling(ctx.store, &f))
        }
        _ => proved
            .get_or_insert_with(|| first_mention(ctx.path, &watched))
            .clone(),
    }
}

fn first_mention(path: &Path, watched: &[(String, String)]) -> Option<String> {
    let file = std::fs::File::open(crate::paths::readable(path)).ok()?;
    std::io::BufReader::new(file)
        .split(b'\n')
        .map_while(Result::ok)
        .find_map(|raw| watch::folder_mentioned(&String::from_utf8_lossy(&raw), watched))
        .map(|(f, _)| f)
}

/// Recover a finished turn's file changes from the snapshots around it: the
/// files its tools reported, and those its own lines mention.
fn close(ctx: &Ctx, turn: Option<Turn>, found: &mut Found) {
    let Some(t) = turn.filter(|t| t.needs_changes) else {
        return;
    };
    let end_ms = next_prompt_at(ctx.conn, ctx.project_id, t.prompt, t.sent);
    let Some((base, end)) = window(ctx.snapshots, t.sent, end_ms) else {
        return;
    };
    let key = |f: &str, p: &str| (crate::paths::folder_key(f), p.to_string());
    let named: HashSet<_> = t.named.keys().map(|(f, p)| key(f, p)).collect();
    // JSON writes a Windows `\` as `\\`.
    let said = t.said.replace("\\\\", "/");
    // ponytail: matched by file name, so a same-named file elsewhere in the
    // project that changed in this window is taken too. Paths relative to
    // the shell's cwd make anything stricter miss real edits.
    let mentioned = |rel: &str| said.contains(rel.rsplit('/').next().unwrap_or(rel));
    found.changes += crate::track::recover_changes(
        ctx.conn,
        ctx.project_id,
        t.prompt,
        (base.as_deref(), &end),
        &t.named,
        |f, p| named.contains(&key(f, p)) || mentioned(p),
    );
}

/// The snapshots a turn sent at `sent` sits between: the newest from before it
/// was sent, and the newest before the next prompt (or the latest). When none
/// is that early, the first one after the turn began is the closest to its end.
fn window(
    snapshots: &[(u64, String)],
    sent: u64,
    next: Option<u64>,
) -> Option<(Option<String>, String)> {
    let newest_by = |ms: u64| {
        snapshots
            .iter()
            .rev()
            .find(|(t, _)| *t <= ms)
            .map(|(_, s)| s.clone())
    };
    let base = newest_by(sent.saturating_sub(SENT_SLACK_MS));
    let end = match next {
        Some(ms) => newest_by(ms)
            .filter(|e| Some(e) != base.as_ref())
            .or_else(|| {
                snapshots
                    .iter()
                    .find(|(t, _)| *t > sent)
                    .map(|(_, s)| s.clone())
            }),
        None => snapshots.last().map(|(_, s)| s.clone()),
    }?;
    Some((base, end))
}

fn next_prompt_at(conn: &Connection, project_id: &str, id: i64, sent: u64) -> Option<u64> {
    conn.query_row(
        "SELECT MIN(at) FROM prompts WHERE project_id = ?1 AND id != ?2 AND at > ?3",
        params![project_id, id, sent as i64],
        |r| r.get::<_, Option<i64>>(0),
    )
    .ok()
    .flatten()
    .map(|t| t.max(0) as u64)
}

fn change_count(conn: &Connection, prompt: i64) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM changes WHERE prompt_id = ?1",
        [prompt],
        |r| r.get(0),
    )
    .unwrap_or(1)
}

fn usage_total(conn: &Connection, prompt: i64) -> i64 {
    conn.query_row(
        "SELECT COALESCE(SUM(input + output + cache_read + cache_write), 0)
         FROM prompt_usage WHERE prompt_id = ?1",
        [prompt],
        |r| r.get(0),
    )
    .unwrap_or(1)
}

/// When the user sent the turn on this line, in epoch ms.
fn line_ms(source: &str, v: &Value) -> Option<u64> {
    match source {
        "vscode" => super::vscode::sent_at(v),
        "cursor" => super::cursor::sent_at(v),
        // Claude and Codex stamp every line; Antigravity its steps.
        _ => ["timestamp", "created_at"].iter().find_map(|k| {
            let at = chrono::DateTime::parse_from_rfc3339(v[*k].as_str()?).ok()?;
            u64::try_from(at.timestamp_millis()).ok()
        }),
    }
}

fn modified_ms(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snaps() -> Vec<(u64, String)> {
        vec![
            (100_000, "a".into()),
            (200_000, "b".into()),
            (300_000, "c".into()),
        ]
    }

    /// The window is the tree from before the send to the tree before the next prompt.
    #[test]
    fn window_spans_send_to_next_prompt() {
        assert_eq!(
            window(&snaps(), 150_000, Some(250_000)),
            Some((Some("a".into()), "b".into()))
        );
        // the last turn runs to the newest snapshot
        assert_eq!(
            window(&snaps(), 250_000, None),
            Some((Some("b".into()), "c".into()))
        );
        // a snapshot written within the slack of the send is not "before" it
        assert_eq!(
            window(&snaps(), 201_000, Some(350_000)),
            Some((Some("a".into()), "c".into()))
        );
    }

    /// The project's first turn has nothing before it; its end is the first
    /// snapshot taken after it began (the reported Cursor case).
    #[test]
    fn a_turn_before_any_snapshot_ends_at_the_first_one() {
        assert_eq!(
            window(&snaps(), 50_000, Some(150_000)),
            Some((None, "a".into()))
        );
        assert_eq!(
            window(&snaps(), 50_000, Some(60_000)),
            Some((None, "a".into()))
        );
        assert_eq!(window(&[], 50_000, None), None);
    }

    #[test]
    fn send_times_come_from_each_tools_own_stamp() {
        let claude = json!({ "type": "user", "timestamp": "2026-10-04T06:53:05.045Z" });
        assert_eq!(line_ms("claude", &claude), Some(1_791_096_785_045));
        let agy = json!({ "type": "USER_INPUT", "created_at": "2026-10-02T19:17:01Z" });
        assert_eq!(line_ms("antigravity", &agy), Some(1_790_968_621_000));
        assert_eq!(line_ms("codex", &json!({ "type": "x" })), None);
    }
}

//! Tokens for Cursor (Grok Build) turns. Its transcripts log none, but its
//! usage list - the dashboard's - names every model call with its tokens, its
//! model and the conversation it ran for, which is the id the transcript is
//! named by (`agent-transcripts/<id>/<id>.jsonl`). A call is added to the
//! prompt of that conversation that was running when it was made: the last
//! one sent before it.
//!
//! Read every few minutes, and only while there are recent Cursor prompts, so
//! nothing is asked for on a machine that does not use it. Each call is
//! counted once (`cursor_usage_events`). One whose prompt is not captured yet
//! is tried again on the next read, while it is still in the window.

use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::Connection;
use serde_json::Value;

use crate::paths::log_line;
use crate::usage::Tokens;

/// How far back calls are read, so a prompt captured late still gets its own.
const WINDOW_MS: u64 = 2 * 86_400_000;
/// The first read, once capture has caught up after launch, then one per [`EVERY`].
const FIRST: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_secs(5 * 60);
/// Cursor stamps a prompt to the minute, so a call can read up to this much
/// before the prompt it belongs to.
const EARLY_MS: i64 = 2 * 60_000;

/// Read Cursor's calls now and then, for as long as the app runs.
pub fn spawn() {
    let _ = std::thread::Builder::new()
        .name("cursor-usage".into())
        .spawn(|| {
            std::thread::sleep(FIRST);
            loop {
                sync();
                std::thread::sleep(EVERY);
            }
        });
}

/// One model call from the usage list.
#[derive(Debug, PartialEq)]
struct Call {
    id: String,
    at: i64,
    conversation: String,
    tokens: Tokens,
    model: Option<String>,
}

fn call(ev: &Value) -> Option<Call> {
    let conversation = ev["conversationId"]
        .as_str()
        .map(str::trim)
        .filter(|c| !c.is_empty())?
        .to_string();
    // Epoch ms, sent as a string.
    let at = ev["timestamp"]
        .as_str()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .or_else(|| ev["timestamp"].as_i64())?;
    let usage = &ev["tokenUsage"];
    let n = |k: &str| {
        usage[k]
            .as_u64()
            .or_else(|| usage[k].as_str().and_then(|s| s.parse().ok()))
            .unwrap_or(0)
    };
    let tokens = Tokens {
        input: n("inputTokens"),
        output: n("outputTokens"),
        cache_read: n("cacheReadTokens"),
        cache_write: n("cacheWriteTokens"),
        requests: 1,
    };
    let id = ev["usageEventId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{conversation}@{at}"));
    let model = ev["model"]
        .as_str()
        .map(str::trim)
        .filter(|m| !m.is_empty() && *m != "default")
        .map(str::to_string);
    Some(Call {
        id,
        at,
        conversation,
        tokens,
        model,
    })
}

/// Add the calls of the last [`WINDOW_MS`] that are not counted yet.
pub fn sync() {
    if !super::watch::engine_on() {
        return;
    }
    if crate::store::read_store()["settings"]["sources"]["cursor"].as_bool() == Some(false) {
        return;
    }
    let Ok(conn) = crate::db::open() else {
        return;
    };
    let now = crate::store::now_ms();
    let start = now.saturating_sub(WINDOW_MS);
    // No Cursor prompt to add tokens to: nothing is asked for at all.
    let recent: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM prompts WHERE source = 'cursor' AND at >= ?1",
            [start as i64],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if recent == 0 {
        return;
    }
    let Some(events) = crate::limits::cursor_usage_events(start, now) else {
        return;
    };
    let mut turns: HashMap<String, Vec<(i64, i64)>> = HashMap::new();
    let mut projects = HashSet::new();
    let mut counted = 0;
    for made in events.iter().filter_map(call) {
        if crate::db::cursor_call_counted(&conn, &made.id) {
            continue;
        }
        let sent = turns
            .entry(made.conversation.clone())
            .or_insert_with(|| conversation_turns(&conn, &made.conversation));
        let Some(prompt) = prompt_at(sent, made.at) else {
            continue;
        };
        match crate::db::add_cursor_call(
            &conn,
            &made.id,
            prompt,
            &made.tokens,
            made.model.as_deref(),
        ) {
            Ok(true) => {
                counted += 1;
                if let Ok(project) = conn.query_row(
                    "SELECT project_id FROM prompts WHERE id = ?1",
                    [prompt],
                    |r| r.get::<_, String>(0),
                ) {
                    projects.insert(project);
                }
            }
            Ok(false) => {}
            Err(e) => log_line(&format!("cursor usage write err={e}")),
        }
    }
    for project in &projects {
        crate::commands::mark_dirty(project);
    }
    if counted > 0 {
        log_line(&format!("cursor usage: {counted} calls added"));
    }
}

/// The prompt running at `at`: the last one sent by then. A call stamped just
/// before the first prompt is that prompt's (its time is cut to the minute);
/// one well before it ran for nothing captured.
fn prompt_at(turns: &[(i64, i64)], at: i64) -> Option<i64> {
    turns
        .iter()
        .rev()
        .find(|(sent, _)| *sent <= at)
        .or_else(|| turns.first().filter(|(sent, _)| sent - at <= EARLY_MS))
        .map(|(_, prompt)| *prompt)
}

/// The prompts captured from conversation `id`, as (sent at, prompt), oldest
/// first. Empty when its transcript is not on this machine or none of its
/// prompts was kept.
fn conversation_turns(conn: &Connection, id: &str) -> Vec<(i64, i64)> {
    let Some(path) = transcript(id) else {
        return Vec::new();
    };
    let Ok(file) = std::fs::File::open(crate::paths::readable(&path)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    // Lines read exactly as capture reads them, so each prompt line keys to
    // the row it became.
    for raw in std::io::BufReader::new(file).split(b'\n') {
        let Ok(raw) = raw else { break };
        let line = String::from_utf8_lossy(raw.strip_suffix(b"\r").unwrap_or(&raw)).into_owned();
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if super::watch::user_prompt("cursor", &path, &v).is_none() {
            continue;
        }
        let dedupe = super::watch::line_dedupe_id(&path, &line);
        let Some(prompt) = crate::db::prompt_by_dedupe(conn, &dedupe) else {
            continue;
        };
        if let Ok(at) = conn.query_row("SELECT at FROM prompts WHERE id = ?1", [prompt], |r| {
            r.get::<_, i64>(0)
        }) {
            out.push((at, prompt));
        }
    }
    out.sort_unstable();
    out
}

/// The transcript conversation `id` is logged in: its own, or for a subagent
/// its parent's - the prompt the subagent was started for.
fn transcript(id: &str) -> Option<PathBuf> {
    let name = file_name(id);
    let dirs: Vec<PathBuf> = cursor_roots()
        .into_iter()
        .flat_map(|root| std::fs::read_dir(root).into_iter().flatten().flatten())
        .map(|project| project.path().join("agent-transcripts"))
        .filter(|d| d.is_dir())
        .collect();
    let jsonl = format!("{name}.jsonl");
    for dir in &dirs {
        // Now `<id>/<id>.jsonl`; earlier Cursor wrote `<id>.jsonl`.
        for path in [dir.join(&name).join(&jsonl), dir.join(&jsonl)] {
            if path.is_file() {
                return Some(path);
            }
        }
    }
    for dir in &dirs {
        for parent in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if parent.path().join("subagents").join(&jsonl).is_file() {
                let own = parent.file_name();
                let main = parent
                    .path()
                    .join(format!("{}.jsonl", own.to_string_lossy()));
                return main.is_file().then_some(main);
            }
        }
    }
    None
}

/// `~/.cursor/projects` under every home capture reads, spelled as capture
/// spells it: the dedupe key of a prompt line includes its path.
fn cursor_roots() -> Vec<PathBuf> {
    crate::paths::transcript_roots()
        .into_iter()
        .filter(|r| is_cursor_root(r))
        .collect()
}

fn is_cursor_root(root: &Path) -> bool {
    root.ends_with(Path::new(".cursor").join("projects"))
}

/// A conversation id as Cursor names its transcript: URI-encoded, with `_`
/// for `%`, at most 200 characters. A UUID stays as it is.
fn file_name(id: &str) -> String {
    let mut out = String::new();
    for b in id.bytes() {
        let plain = b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b);
        if plain {
            out.push(b as char);
        } else {
            out.push_str(&format!("_{b:02X}"));
        }
    }
    out.chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_reads_its_tokens_and_conversation() {
        let ev = serde_json::json!({
            "timestamp": "1796560415628",
            "model": "grok-4.7-high-fast",
            "conversationId": "00000000-0000-4000-8000-000000000001",
            "usageEventId": "ev-1",
            "tokenUsage": { "inputTokens": 1200, "outputTokens": 300, "cacheReadTokens": 5000, "totalCents": 0.4 },
        });
        assert_eq!(
            call(&ev),
            Some(Call {
                id: "ev-1".into(),
                at: 1_796_560_415_628,
                conversation: "00000000-0000-4000-8000-000000000001".into(),
                tokens: Tokens {
                    input: 1200,
                    output: 300,
                    cache_read: 5000,
                    cache_write: 0,
                    requests: 1,
                },
                model: Some("grok-4.7-high-fast".into()),
            })
        );
        // No conversation, nothing to add it to.
        assert_eq!(call(&serde_json::json!({ "timestamp": "1" })), None);
    }

    #[test]
    fn a_call_goes_to_the_prompt_running_then() {
        let turns = [(1_000_000, 1), (2_000_000, 2)];
        assert_eq!(prompt_at(&turns, 1_500_000), Some(1));
        assert_eq!(prompt_at(&turns, 2_000_000), Some(2));
        assert_eq!(prompt_at(&turns, 9_000_000), Some(2));
        // Stamped a moment before the first prompt's minute.
        assert_eq!(prompt_at(&turns, 1_000_000 - 30_000), Some(1));
        // Long before anything captured.
        assert_eq!(prompt_at(&turns, 100_000), None);
        assert_eq!(prompt_at(&[], 5), None);
    }

    #[test]
    fn transcript_names_follow_cursor() {
        assert_eq!(
            file_name("00000000-0000-4000-8000-000000000001"),
            "00000000-0000-4000-8000-000000000001"
        );
        assert_eq!(file_name("a/b c"), "a_2Fb_20c");
        assert!(is_cursor_root(Path::new("/Users/x/.cursor/projects")));
        assert!(!is_cursor_root(Path::new("/Users/x/.claude/projects")));
    }
}

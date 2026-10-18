//! VS Code chat on the Copilot agent host (VS Code 1.10x+, Oct 2026): each
//! chat is a Copilot SDK session, `~/.copilot/session-state/<id>/events.jsonl`,
//! not a `workspaceStorage/*/chatSessions` file. Captured as source `vscode`.
//!
//! The same directory holds Copilot CLI sessions and OpenPrompt's own Agent
//! Mode runs; `workspace.yaml` names the client, and only VS Code's is taken.
//!
//! - `user.message` - the typed prompt (`data.content`), stamped when sent
//! - `tool.execution_start` - tool calls; `apply_patch` / `edit` / `create` write files
//! - `hook.start` with `hookType: agentStop` - the request is over
//!
//! Token counts are not in this log. VS Code keeps them per request in
//! `<Code>/agentSessionData/*/session.db` (`turn_usage`), keyed by the
//! `user.message` event id.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::Value;

use super::parse::{Change, Edit};
use crate::usage::Tokens;

pub fn matches(path: &str) -> bool {
    path.contains("/.copilot/session-state/") && path.ends_with("/events.jsonl")
}

/// Sessions VS Code's chat started, by transcript. A session's client never changes.
static FROM_VSCODE: Mutex<Option<HashMap<PathBuf, bool>>> = Mutex::new(None);

/// True when VS Code's chat wrote this session (not the CLI, not OpenPrompt).
pub fn from_vscode(transcript: &Path) -> bool {
    let mut cache = FROM_VSCODE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(&known) = cache.get(transcript) {
        return known;
    }
    // Not written yet: ask again next time.
    let Some(client) = yaml_field(transcript, "client_name") else {
        return false;
    };
    let ours = client == "vscode-agent-host";
    cache.insert(transcript.to_path_buf(), ours);
    ours
}

/// One top-level `key: value` of the session's `workspace.yaml`.
fn yaml_field(transcript: &Path, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(transcript.parent()?.join("workspace.yaml")).ok()?;
    let prefix = format!("{key}:");
    text.lines()
        .find_map(|l| l.strip_prefix(&prefix))
        .map(|v| v.trim().trim_matches('"').to_string())
        .filter(|v| !v.is_empty())
}

/// A Copilot SDK event, as opposed to a `chatSessions` store record.
pub fn is_event(line: &Value) -> bool {
    line["type"].is_string() && line["data"].is_object()
}

pub fn prompt(line: &Value) -> Option<String> {
    if line["type"].as_str() != Some("user.message") {
        return None;
    }
    let t = line["data"]["content"].as_str()?.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// When the prompt on this line was sent, in epoch ms.
pub fn sent_at(line: &Value) -> Option<u64> {
    if line["type"].as_str() != Some("user.message") {
        return None;
    }
    let at = chrono::DateTime::parse_from_rfc3339(line["timestamp"].as_str()?).ok()?;
    u64::try_from(at.timestamp_millis()).ok()
}

/// The session's working directory.
pub fn folder(transcript: &Path) -> Option<String> {
    yaml_field(transcript, "cwd")
}

/// VS Code's agent stopped: the request is answered.
pub fn turn_ended(line: &Value) -> bool {
    line["type"].as_str() == Some("hook.start")
        && line["data"]["hookType"].as_str() == Some("agentStop")
}

/// Files a tool call is about to write.
pub fn edits(line: &Value) -> Vec<Edit> {
    if line["type"].as_str() != Some("tool.execution_start") {
        return vec![];
    }
    let d = &line["data"];
    let args = &d["arguments"];
    let path = args["path"]
        .as_str()
        .or_else(|| args["filePath"].as_str())
        .filter(|p| !p.is_empty())
        .map(str::to_string);
    let text = |keys: &[&str]| keys.iter().find_map(|k| args[*k].as_str());
    let one = |path: String, change: Change| {
        vec![Edit {
            path,
            before: None,
            change,
        }]
    };
    match (d["toolName"].as_str(), path) {
        (Some("apply_patch"), _) => super::cursor::patch_files(args),
        (Some("edit" | "str_replace" | "str_replace_editor"), Some(path)) => {
            match (
                text(&["old_str", "old_string"]),
                text(&["new_str", "new_string"]),
            ) {
                (Some(old), Some(new)) => one(
                    path,
                    Change::Replace {
                        old: old.to_string(),
                        new: new.to_string(),
                        all: false,
                    },
                ),
                _ => one(path, Change::Touch),
            }
        }
        (Some("create" | "write"), Some(path)) => match text(&["file_text", "content"]) {
            Some(body) => one(path, Change::Write(body.to_string())),
            None => one(path, Change::Touch),
        },
        _ => vec![],
    }
}

/// The `user.message` event id that ties a prompt to VS Code's usage row.
pub fn event_id(line: &Value) -> Option<String> {
    (line["type"].as_str() == Some("user.message"))
        .then(|| line["id"].as_str().map(str::to_string))
        .flatten()
}

/// What the request started by `event_id` billed, from VS Code's session store.
pub fn usage(event_id: &str) -> Option<(Tokens, Option<String>)> {
    for db in session_dbs() {
        let Ok(conn) = rusqlite::Connection::open_with_flags(
            &db,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            continue;
        };
        let _ = conn.busy_timeout(std::time::Duration::from_millis(200));
        let found: Option<String> = conn
            .query_row(
                "SELECT u.usage FROM turns t JOIN turn_usage u ON u.turn_id = t.id
                 WHERE t.event_id = ?1",
                [event_id],
                |r| r.get(0),
            )
            .ok();
        if let Some(raw) = found {
            return serde_json::from_str::<Value>(&raw)
                .ok()
                .and_then(|v| tokens(&v));
        }
    }
    None
}

/// A request's own totals (every model call in it), else its last call.
fn tokens(usage: &Value) -> Option<(Tokens, Option<String>)> {
    let n = |v: &Value, k: &str| v[k].as_u64().unwrap_or(0);
    // The log does not count model calls; Copilot bills a request per prompt.
    let mut t = Tokens {
        requests: 1,
        ..Default::default()
    };
    let mut model = usage["model"].as_str().map(str::to_string);
    match usage["_meta"]["turnTokenTotals"].as_array() {
        Some(rows) if !rows.is_empty() => {
            for r in rows {
                let cached = n(r, "cachedTokens");
                t.input += n(r, "inputTokens").saturating_sub(cached);
                t.cache_read += cached;
                t.output += n(r, "outputTokens");
                if let Some(m) = r["model"].as_str() {
                    model = Some(m.to_string());
                }
            }
        }
        _ => {
            let cached = n(usage, "cacheReadTokens");
            t.input = n(usage, "inputTokens").saturating_sub(cached);
            t.cache_read = cached;
            t.output = n(usage, "outputTokens");
        }
    }
    (t.total() > 0).then_some((t, model))
}

fn session_dbs() -> Vec<PathBuf> {
    let mut out = vec![];
    for code in ["Code", "Code - Insiders"] {
        let dir = crate::paths::code_user_dir(code).join("agentSessionData");
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        out.extend(
            rd.flatten()
                .map(|e| e.path().join("session.db"))
                .filter(|p| p.is_file()),
        );
    }
    out
}

/// The prompt each transcript's open request became, with its event id.
static ASKED: Mutex<Option<HashMap<PathBuf, (i64, String)>>> = Mutex::new(None);

/// A request was captured as `prompt`; its usage is billed when it ends.
pub fn asked(transcript: &Path, prompt: i64, event_id: String) {
    let mut m = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    m.get_or_insert_with(HashMap::new)
        .insert(transcript.to_path_buf(), (prompt, event_id));
}

/// The request in `transcript` ended: bill it once VS Code has written its
/// usage row, which can land just after the stop.
pub fn bill_when_done(transcript: &Path) {
    let taken = ASKED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .remove(transcript);
    let Some((prompt, event)) = taken else {
        return;
    };
    std::thread::spawn(move || {
        for _ in 0..15 {
            if let Some((t, model)) = usage(&event) {
                bill_once(prompt, &t, model.as_deref());
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        crate::paths::log_line(&format!("vscode usage not found for prompt {prompt}"));
    });
}

/// Add usage to a prompt that has none yet, so a rescan and the live stop
/// cannot both bill it.
pub fn bill_once(prompt: i64, t: &Tokens, model: Option<&str>) -> bool {
    let Ok(conn) = crate::db::open() else {
        return false;
    };
    let billed: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(input + output + cache_read + cache_write), 0)
             FROM prompt_usage WHERE prompt_id = ?1",
            [prompt],
            |r| r.get(0),
        )
        .unwrap_or(1);
    if billed != 0 || crate::db::add_usage(&conn, prompt, t, model).is_err() {
        return false;
    }
    crate::usage_sync::changed();
    true
}


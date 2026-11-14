//! Copilot SDK sessions: `~/.copilot/session-state/<id>/events.jsonl`.
//!
//! Two programs the user types into write one, in the same format, and
//! `workspace.yaml` names which: VS Code chat on the Copilot agent host
//! (VS Code 1.10x+, in place of a `workspaceStorage/*/chatSessions` file),
//! captured as source `vscode`, and the Copilot CLI, captured as `copilot`.
//! Any other client is a program asking for itself - a git client writing a
//! commit message, OpenPrompt's own runs up to 1.0.7 - and is not captured.
//!
//! - `user.message` - the typed prompt (`data.content`), stamped when sent
//! - `tool.execution_start` - tool calls; `apply_patch` / `edit` / `create` write files
//! - the request is over: VS Code's `hook.start` with `hookType: agentStop`;
//!   the CLI, which runs no hooks, writes `session.usage_checkpoint` when idle
//!
//! VS Code keeps token counts outside this log, per request, in
//! `<Code>/agentSessionData/*/session.db` (`turn_usage`), keyed by the
//! `user.message` event id. The CLI logs them once, for the whole run, when
//! the session closes (`session.shutdown`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::Value;

use super::parse::{Change, Edit};
use crate::usage::Tokens;

pub fn matches(path: &str) -> bool {
    path.contains("/.copilot/session-state/") && path.ends_with("/events.jsonl")
}

/// The capture source of each session seen, by transcript. A session's client
/// never changes.
static SOURCES: Mutex<Option<HashMap<PathBuf, Option<&'static str>>>> = Mutex::new(None);

/// The capture source a session belongs to: `vscode` for VS Code's chat,
/// `copilot` for the Copilot CLI, none for any other client.
pub fn source(transcript: &Path) -> Option<&'static str> {
    let mut cache = SOURCES.lock().unwrap_or_else(|e| e.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(&known) = cache.get(transcript) {
        return known;
    }
    // Not written yet: ask again next time.
    let client = yaml_field(transcript, "client_name")?;
    let source = match client.as_str() {
        "vscode-agent-host" => Some("vscode"),
        "github/cli" => Some("copilot"),
        _ => None,
    };
    cache.insert(transcript.to_path_buf(), source);
    source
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

/// The CLI is idle again: it answered, or the user stopped it.
pub fn cli_turn_ended(line: &Value) -> bool {
    matches!(
        line["type"].as_str(),
        Some("session.usage_checkpoint" | "abort")
    )
}

/// What a CLI line says about tokens: the model a reply ran on, and - only
/// when the session closes - what the whole run spent. `None` for every
/// other line.
pub enum CliUsage {
    Model(String),
    Run(Tokens, Option<String>),
}

pub fn cli_usage(line: &Value) -> Option<CliUsage> {
    let d = &line["data"];
    let name = |v: &Value| v.as_str().filter(|m| !m.is_empty()).map(str::to_string);
    match line["type"].as_str()? {
        "assistant.message" => name(&d["model"]).map(CliUsage::Model),
        "session.shutdown" => {
            let n = |k: &str| d["tokenDetails"][k]["tokenCount"].as_u64().unwrap_or(0);
            // model calls, as Claude's and Codex's are counted
            let calls: u64 = d["modelMetrics"]
                .as_object()
                .into_iter()
                .flat_map(|m| m.values())
                .map(|m| m["requests"]["count"].as_u64().unwrap_or(0))
                .sum();
            let t = Tokens {
                input: n("input"),
                output: n("output"),
                cache_read: n("cache_read"),
                cache_write: n("cache_write"),
                requests: calls.max(1),
            };
            (t.total() > 0).then(|| CliUsage::Run(t, name(&d["currentModel"])))
        }
        _ => None,
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A session folder under the system temp dir, removed on drop.
    struct Session(PathBuf);
    impl Session {
        fn new(name: &str, workspace: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "openprompt-test-copilot-{name}-{}-{}",
                std::process::id(),
                crate::store::now_ms()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            if !workspace.is_empty() {
                std::fs::write(dir.join("workspace.yaml"), workspace).unwrap();
            }
            Session(dir)
        }
        fn transcript(&self) -> PathBuf {
            self.0.join("events.jsonl")
        }
    }
    impl Drop for Session {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Only what the user typed into is captured: VS Code's chat and the CLI.
    /// A program using the SDK for its own asks is neither.
    #[test]
    fn the_client_decides_the_source() {
        let of = |name: &str, client: &str| {
            let s = Session::new(name, &format!("id: x\ncwd: /work/app\n{client}"));
            (source(&s.transcript()), folder(&s.transcript()))
        };
        let work = Some("/work/app".to_string());
        assert_eq!(
            of("vscode", "client_name: vscode-agent-host\n"),
            (Some("vscode"), work.clone())
        );
        assert_eq!(
            of("cli", "client_name: github/cli\n"),
            (Some("copilot"), work.clone())
        );
        assert_eq!(of("sdk", "client_name: sdk\n").0, None);
        assert_eq!(of("own", "client_name: openprompt\n").0, None);
        // no client named yet: unknown for now, and asked again once it is
        let late = Session::new("late", "id: x\ncwd: /work/app\n");
        assert_eq!(source(&late.transcript()), None);
        std::fs::write(
            late.0.join("workspace.yaml"),
            "id: x\ncwd: /work/app\nclient_name: github/cli\n",
        )
        .unwrap();
        assert_eq!(source(&late.transcript()), Some("copilot"));
    }

    /// The CLI's lines, as its 1.0.83 writes them.
    #[test]
    fn a_cli_session_is_read_like_vs_codes() {
        let sent = json!({
            "type": "user.message",
            "id": "e1",
            "timestamp": "2026-09-18T19:21:27.534Z",
            "data": { "content": "  rename the helper  ", "turnId": "0" },
        });
        assert_eq!(prompt(&sent).as_deref(), Some("rename the helper"));
        assert_eq!(sent_at(&sent), Some(1_789_759_287_534));

        let edit = json!({
            "type": "tool.execution_start",
            "data": {
                "toolName": "create",
                "arguments": { "path": "/work/app/a.txt", "file_text": "hi" },
            },
        });
        assert_eq!(edits(&edit).len(), 1);

        let reply =
            json!({ "type": "assistant.message", "data": { "model": "gpt-5", "content": "ok" } });
        assert!(!cli_turn_ended(&reply));
        assert!(matches!(cli_usage(&reply), Some(CliUsage::Model(m)) if m == "gpt-5"));
        assert!(cli_turn_ended(
            &json!({ "type": "session.usage_checkpoint", "data": {} })
        ));
        // VS Code's own end-of-request line is not the CLI's
        assert!(!cli_turn_ended(&json!({
            "type": "hook.start",
            "data": { "hookType": "agentStop" },
        })));

        let closed = json!({
            "type": "session.shutdown",
            "data": {
                "tokenDetails": {
                    "input": { "tokenCount": 21 },
                    "cache_read": { "tokenCount": 135_998 },
                    "cache_write": { "tokenCount": 23_644 },
                    "output": { "tokenCount": 1_476 },
                },
                "modelMetrics": {
                    "gpt-5": { "requests": { "count": 6, "cost": 1 } },
                    "gpt-5-mini": { "requests": { "count": 1, "cost": 0 } },
                },
                "currentModel": "gpt-5",
            },
        });
        let Some(CliUsage::Run(t, model)) = cli_usage(&closed) else {
            panic!("a closed session reports its run");
        };
        assert_eq!(
            (t.input, t.output, t.cache_read, t.cache_write, t.requests),
            (21, 1_476, 135_998, 23_644, 7)
        );
        assert_eq!(model.as_deref(), Some("gpt-5"));
        // a session closed before anything ran bills nothing
        assert!(cli_usage(&json!({ "type": "session.shutdown", "data": {} })).is_none());
    }
}

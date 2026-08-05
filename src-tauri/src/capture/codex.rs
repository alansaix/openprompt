//! Codex transcript format — the CLI, the IDE extension and Codex Desktop all
//! write the same date-partitioned rollout files:
//! `~/.codex/sessions/YYYY/MM/DD/rollout-<ts>-<uuid>.jsonl`.
//!
//! Every line is `{ timestamp, type, payload }`. The first line is a
//! `session_meta` carrying the workspace (`payload.cwd`); user prompts arrive
//! as `event_msg` lines with `payload.type == "user_message"`; applied patches
//! as `event_msg` / `patch_apply_end` with a typed change per file.

use serde_json::Value;

use super::parse::{Change, Edit};

pub fn matches(path: &str) -> bool {
    path.contains("/.codex/sessions/")
        && path
            .rsplit('/')
            .next()
            .is_some_and(|f| f.starts_with("rollout-"))
}

/// Texts Codex injects into the stream as user messages nobody typed:
/// the environment snapshot, AGENTS.md instructions, IDE context.
fn is_injected(t: &str) -> bool {
    let t = t.trim_start();
    ["<environment_context>", "<user_instructions>", "<ide_context>"]
        .iter()
        .any(|tag| t.starts_with(tag))
}

/// The same turn also appears as a `response_item` message with role "user" —
/// only the `event_msg` copy is read, so each prompt is captured once.
pub fn prompt(line: &Value) -> Option<String> {
    if line["type"].as_str() != Some("event_msg") {
        return None;
    }
    let p = &line["payload"];
    if p["type"].as_str() != Some("user_message") {
        return None;
    }
    let t = p["message"].as_str()?;
    (!is_injected(t)).then(|| t.to_string())
}

/// The workspace lives on the rollout's first line (`session_meta.cwd`), not
/// on the prompt lines — read it back from the file. One buffered line per
/// captured prompt, and the watcher memoizes what it proves.
pub fn folder(path: &std::path::Path) -> Option<String> {
    use std::io::BufRead;
    let f = std::fs::File::open(path).ok()?;
    let mut first = String::new();
    std::io::BufReader::new(f).read_line(&mut first).ok()?;
    let v: Value = serde_json::from_str(&first).ok()?;
    if v["type"].as_str() != Some("session_meta") {
        return None;
    }
    v["payload"]["cwd"].as_str().map(str::to_string)
}

/// Codex reports each applied patch as `patch_apply_end` with a typed change
/// per file: `add` carries the new content, `delete` the old, `update` only a
/// unified diff — which may span hunks, so it falls back to Touch and the
/// recorder re-reads the file from disk.
pub fn edits(line: &Value) -> Vec<Edit> {
    if line["type"].as_str() != Some("event_msg") {
        return vec![];
    }
    let p = &line["payload"];
    if p["type"].as_str() != Some("patch_apply_end") || p["success"].as_bool() == Some(false) {
        return vec![];
    }
    p["changes"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(path, ch)| {
            let (before, change) = if let Some(c) = ch["add"]["content"].as_str() {
                (None, Change::Write(c.to_string()))
            } else if ch["delete"].is_object() {
                (ch["delete"]["content"].as_str().map(str::to_string), Change::Delete)
            } else if ch["update"].is_object() {
                (None, Change::Touch)
            } else {
                return None;
            };
            Some(Edit {
                path: path.clone(),
                before,
                change,
            })
        })
        .collect()
}

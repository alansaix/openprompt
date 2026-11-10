//! Dispatch JSONL lines to per-tool parsers; shared types and filters.

use serde_json::Value;

use crate::paths::path_slash;

/// Which IDE source (if any) a transcript path belongs to.
pub fn source_for(path: &std::path::Path) -> Option<&'static str> {
    let s = path_slash(path);
    if !s.ends_with(".jsonl") {
        return None;
    }
    // skip nested agent/tool sub-transcripts - parent chat already has the user turn
    if s.contains("/subagents/") {
        return None;
    }
    // VS Code's agent-host chats; the CLI's and OpenPrompt's own are not captured.
    if super::copilot::matches(&s) {
        return super::copilot::from_vscode(path).then_some("vscode");
    }
    if super::cursor::matches(&s) {
        return Some("cursor");
    }
    if super::claude::matches(&s) {
        return Some("claude");
    }
    if super::antigravity::matches(&s) {
        return Some("antigravity");
    }
    if super::codex::matches(&s) {
        return Some("codex");
    }
    if super::vscode::matches(&s) {
        return Some("vscode");
    }
    None
}

/// One file change. `Replace` is resolved against the baseline in track.rs.
pub enum Change {
    Write(String),
    Replace {
        old: String,
        new: String,
        all: bool,
    },
    Delete,
    /// File changed; re-read from disk. Antigravity diffs are truncated.
    Touch,
}

/// One file operation reported in a transcript line.
pub struct Edit {
    pub path: String,
    pub before: Option<String>,
    pub change: Change,
}

pub(super) fn strip_tag<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let rest = &text[start..];
    let end = rest.find(close)?;
    Some(rest[..end].trim())
}

/// One unified-diff hunk → `Replace`. More than one hunk, or a hunk with only
/// one side, returns `None` so the caller can fall back to a disk re-read.
pub(super) fn change_from_unified_diff(diff: &str) -> Option<Change> {
    let (mut old, mut new) = (Vec::new(), Vec::new());
    let mut hunks = 0;
    for l in diff.lines() {
        if l.starts_with("@@") {
            hunks += 1;
            if hunks > 1 {
                return None;
            }
            continue;
        }
        if hunks == 0 {
            continue;
        }
        match l.chars().next() {
            Some('-') => old.push(&l[1..]),
            Some('+') => new.push(&l[1..]),
            Some(' ') => {
                old.push(&l[1..]);
                new.push(&l[1..]);
            }
            _ => {}
        }
    }
    if old == new || old.is_empty() || new.is_empty() {
        return None;
    }
    Some(Change::Replace {
        old: old.join("\n"),
        new: new.join("\n"),
        all: false,
    })
}

pub(super) fn text_from_content(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| {
                if p["type"].as_str() == Some("text") {
                    p["text"].as_str().map(str::to_string)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Workspace folder a prompt belongs to, when the transcript reveals it.
pub fn extract_folder(source: &str, path: &std::path::Path, line: &Value) -> Option<String> {
    match source {
        "claude" => super::claude::folder(line),
        "cursor" => super::cursor::folder(path),
        "codex" => super::codex::folder(path),
        "vscode" => super::vscode::folder(path),
        "antigravity" => super::antigravity::folder(path),
        _ => None,
    }
}

/// Of a multi-root workspace's roots, the one a prompt belongs to: the first a
/// project watches, else the first.
pub(super) fn watched_root(store: &Value, roots: Vec<String>) -> Option<String> {
    let watched = roots
        .iter()
        .position(|r| crate::store::project_for_folder(store, r).is_some())
        .unwrap_or(0);
    roots.into_iter().nth(watched)
}

fn content_has_tool(content: &Value) -> bool {
    content.as_array().is_some_and(|parts| {
        parts
            .iter()
            .any(|p| matches!(p["type"].as_str(), Some("tool_use") | Some("tool_call")))
    })
}

/// True when this line says the assistant turn is finished (not the next user prompt).
pub fn turn_ended(source: &str, line: &Value) -> bool {
    match source {
        "cursor" => line["type"].as_str() == Some("turn_ended"),
        "codex" => {
            line["type"].as_str() == Some("event_msg")
                && matches!(
                    line["payload"]["type"].as_str(),
                    Some("task_complete") | Some("turn_aborted")
                )
        }
        "claude" => {
            line["type"].as_str() == Some("result")
                || line["stop_reason"].as_str() == Some("end_turn")
                || line["message"]["stop_reason"].as_str() == Some("end_turn")
        }
        "vscode" => super::copilot::turn_ended(line),
        _ => false,
    }
}

/// Assistant text with no tool call — the turn is winding down.
pub fn turn_closing(source: &str, line: &Value) -> bool {
    match source {
        "cursor" => {
            line["role"].as_str() == Some("assistant")
                && !content_has_tool(&line["message"]["content"])
        }
        "claude" => {
            if line["type"].as_str() != Some("assistant") {
                return false;
            }
            // Narration in the middle of a tool loop. Claude sets stop_reason
            // to tool_use on the text line, then the tool call arrives as the
            // next line, often many seconds later. Treating the text as the
            // end sealed the prompt and every file the rest of the turn wrote
            // was dropped.
            let stop = line["message"]["stop_reason"]
                .as_str()
                .or_else(|| line["stop_reason"].as_str());
            if stop == Some("tool_use") {
                return false;
            }
            !content_has_tool(&line["message"]["content"])
        }
        // Codex writes "I'll edit…" before FileChange and shell writes.
        // Treating that text as the end sealed the prompt and dropped the edits.
        // `task_complete` is the end (`turn_ended`).
        "codex" => false,
        _ => false,
    }
}

/// File operations the agent reported in this line.
// ponytail: shell-driven changes and Cursor ApplyPatch leave no usable record.
pub fn extract_edits(source: &str, line: &Value) -> Vec<Edit> {
    match source {
        "claude" => super::claude::edits(line),
        "cursor" => super::cursor::edits(line),
        "antigravity" => super::antigravity::edits(line),
        "codex" => super::codex::edits(line),
        "vscode" => super::vscode::edits(line),
        _ => vec![],
    }
}

/// Text that means "OpenPrompt itself wrote this, not the user".
// ponytail: substring match on the first line of each ask.
fn is_generated(t: &str) -> bool {
    // control markers the CLI writes as user turns when a turn is cut short
    if t.starts_with("[Request interrupted by user") {
        return true;
    }
    t.contains(crate::acp::COMMIT_ASK_HEAD)
        || t.contains(crate::enhance::ENHANCE_ASK_HEAD)
        || t.contains(crate::enhance::ROLE_ASK_HEAD)
        // Agent Mode pipeline asks land in the CLI transcript as user turns.
        || t.contains(crate::agents::PLAN_ASK_HEAD)
        || t.contains(crate::agents::SUBTASK_ASK_MARK)
        || t.contains(crate::agents::COORDINATOR_ASK_HEAD)
        || t.contains(crate::agents::CHAT_ASK_MARK)
        || t.contains(crate::a2a::A2A_ASK_HEAD)
        || t.contains(crate::session::SESSION_BUILD_ASK_HEAD)
        || t.contains(crate::session::SESSION_PLAN_ASK_HEAD)
}

/// The user turn a parsed JSONL object carries, before any filtering - the
/// notch needs to see OpenPrompt's own asks to know whose session it is.
pub fn user_turn(source: &str, line: &Value) -> Option<String> {
    let raw = match source {
        "cursor" => super::cursor::prompt(line)?,
        "claude" => super::claude::prompt(line)?,
        "antigravity" => super::antigravity::prompt(line)?,
        "codex" => super::codex::prompt(line)?,
        "vscode" => super::vscode::prompt(line)?,
        _ => return None,
    };
    let t = raw.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Whether a user turn is one of OpenPrompt's own asks rather than the user's.
pub fn is_openprompt_ask(text: &str) -> bool {
    is_generated(text.trim())
}

/// Pull the user-visible prompt out of a parsed JSONL object.
pub fn extract_prompt(source: &str, line: &Value) -> Option<String> {
    let t = user_turn(source, line)?;
    if t.starts_with('/') || is_generated(&t) {
        None
    } else {
        Some(t)
    }
}


//! Codex rollout transcript format (`~/.codex/sessions/**/rollout-*.jsonl`).

use serde_json::Value;

use super::parse::{Change, Edit};

pub fn matches(path: &str) -> bool {
    path.contains("/.codex/sessions/")
        && path
            .rsplit('/')
            .next()
            .is_some_and(|f| f.starts_with("rollout-"))
}

/// Codex-injected "user" messages (environment, AGENTS.md, IDE context) — not typed.
fn is_injected(t: &str) -> bool {
    let t = t.trim_start();
    [
        "<environment_context>",
        "<user_instructions>",
        "<ide_context>",
    ]
    .iter()
    .any(|tag| t.starts_with(tag))
}

/// User turns from `event_msg`: legacy `user_message`, or Desktop `item_completed`.
pub fn prompt(line: &Value) -> Option<String> {
    if line["type"].as_str() != Some("event_msg") {
        return None;
    }
    let p = &line["payload"];
    let t = match p["type"].as_str() {
        Some("user_message") => p["message"].as_str()?.to_string(),
        Some("item_completed") if p["item"]["type"].as_str() == Some("UserMessage") => {
            super::parse::text_from_content(&p["item"]["content"])
        }
        _ => return None,
    };
    let t = t.trim();
    if t.is_empty() || is_injected(t) {
        None
    } else {
        Some(t.to_string())
    }
}

/// The rollout's first line, `session_meta`.
fn session_meta(path: &std::path::Path) -> Option<Value> {
    use std::io::BufRead;
    let f = std::fs::File::open(path).ok()?;
    let mut first = String::new();
    std::io::BufReader::new(f).read_line(&mut first).ok()?;
    let v: Value = serde_json::from_str(&first).ok()?;
    (v["type"].as_str() == Some("session_meta")).then_some(v)
}

/// The workspace lives on the rollout's first line (`session_meta.cwd`).
pub fn folder(path: &std::path::Path) -> Option<String> {
    session_meta(path)?["payload"]["cwd"]
        .as_str()
        .map(str::to_string)
}

/// A session Codex started for itself, like the `guardian` that reviews an
/// action before it runs. Its "user" turns are Codex's own requests
/// ("The following is the Codex agent history…"), not prompts.
pub fn is_subagent(path: &std::path::Path) -> bool {
    session_meta(path).is_some_and(|v| !v["payload"]["source"]["subagent"].is_null())
}

/// File edits: legacy CLI `patch_apply_end`, or Desktop `item_completed` /
/// `FileChange` (`type` + `unified_diff` / `content` on each path).
pub fn edits(line: &Value) -> Vec<Edit> {
    if line["type"].as_str() != Some("event_msg") {
        return vec![];
    }
    let p = &line["payload"];
    match p["type"].as_str() {
        Some("item_completed") if p["item"]["type"].as_str() == Some("FileChange") => {
            desktop_changes(&p["item"]["changes"])
        }
        Some("patch_apply_end") if p["success"].as_bool() != Some(false) => {
            patch_changes(&p["changes"])
        }
        _ => vec![],
    }
}

fn diff_or_touch(diff: Option<&str>) -> Change {
    diff.and_then(super::parse::change_from_unified_diff)
        .unwrap_or(Change::Touch)
}

/// Desktop: `{ path: { type: "update"|"add"|"delete", unified_diff|content } }`.
fn desktop_changes(changes: &Value) -> Vec<Edit> {
    changes
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(path, ch)| {
            let (before, change) = match ch["type"].as_str() {
                Some("add") => {
                    let c = ch["content"].as_str()?;
                    (None, Change::Write(c.to_string()))
                }
                Some("delete") => (ch["content"].as_str().map(str::to_string), Change::Delete),
                Some("update") => (None, diff_or_touch(ch["unified_diff"].as_str())),
                _ => return None,
            };
            Some(Edit {
                path: path.clone(),
                before,
                change,
            })
        })
        .collect()
}

/// CLI: `{ path: { add: {content}, update: {unified_diff}, delete: {content} } }`.
fn patch_changes(changes: &Value) -> Vec<Edit> {
    changes
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(path, ch)| {
            let (before, change) = if let Some(c) = ch["add"]["content"].as_str() {
                (None, Change::Write(c.to_string()))
            } else if ch["delete"].is_object() {
                (
                    ch["delete"]["content"].as_str().map(str::to_string),
                    Change::Delete,
                )
            } else if ch["update"].is_object() {
                (None, diff_or_touch(ch["update"]["unified_diff"].as_str()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codexs_own_subagent_sessions_are_not_the_users() {
        let dir = std::env::temp_dir().join(format!("op-codex-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (sub, main) = (
            dir.join("rollout-sub.jsonl"),
            dir.join("rollout-main.jsonl"),
        );
        std::fs::write(&sub, "{\"type\":\"session_meta\",\"payload\":{\"cwd\":\"/w\",\"source\":{\"subagent\":{\"other\":\"guardian\"}}}}\n").unwrap();
        std::fs::write(
            &main,
            "{\"type\":\"session_meta\",\"payload\":{\"cwd\":\"/w\",\"source\":\"vscode\"}}\n",
        )
        .unwrap();
        assert!(is_subagent(&sub));
        assert!(!is_subagent(&main));
        assert_eq!(folder(&main).as_deref(), Some("/w"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

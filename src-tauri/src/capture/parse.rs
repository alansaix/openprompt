//! Extract a user prompt from one JSONL line for each IDE format.

use serde_json::Value;

use crate::paths::path_slash;

/// Which IDE source (if any) a transcript path belongs to.
pub fn source_for(path: &std::path::Path) -> Option<&'static str> {
    let s = path_slash(path);
    if !s.ends_with(".jsonl") {
        return None;
    }
    // skip nested agent/tool sub-transcripts — parent chat already has the user turn
    if s.contains("/subagents/") {
        return None;
    }
    if s.contains("/.cursor/projects/") && s.contains("/agent-transcripts/") {
        return Some("cursor");
    }
    if s.contains("/.claude/projects/") {
        return Some("claude");
    }
    if s.contains("/.gemini/antigravity/brain/") && s.ends_with("/logs/transcript.jsonl") {
        return Some("antigravity");
    }
    None
}

fn strip_tag<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let rest = &text[start..];
    let end = rest.find(close)?;
    Some(rest[..end].trim())
}

fn text_from_content(content: &Value) -> String {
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

/// Pull the user-visible prompt out of a parsed JSONL object.
pub fn extract_prompt(source: &str, line: &Value) -> Option<String> {
    let raw = match source {
        "cursor" => {
            if line["role"].as_str() != Some("user") {
                return None;
            }
            let t = text_from_content(&line["message"]["content"]);
            if t.is_empty() {
                return None;
            }
            strip_tag(&t, "<user_query>", "</user_query>")
                .map(str::to_string)
                .unwrap_or(t)
        }
        "claude" => {
            if line["type"].as_str() != Some("user") {
                return None;
            }
            if let Some(kind) = line["origin"]["kind"].as_str() {
                if kind != "human" {
                    return None;
                }
            }
            let t = text_from_content(&line["message"]["content"]);
            if t.is_empty() {
                return None;
            }
            t
        }
        "antigravity" => {
            if line["type"].as_str() != Some("USER_INPUT") {
                return None;
            }
            if line["source"].as_str() != Some("USER_EXPLICIT") {
                return None;
            }
            let t = line["content"].as_str()?;
            strip_tag(t, "<USER_REQUEST>", "</USER_REQUEST>")
                .map(str::to_string)
                .filter(|s| !s.is_empty())?
        }
        _ => return None,
    };
    let t = raw.trim();
    if t.is_empty() || t.starts_with('/') {
        None
    } else {
        Some(t.to_string())
    }
}

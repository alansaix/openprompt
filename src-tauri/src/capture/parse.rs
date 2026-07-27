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

/// Remove Cursor's element-selection context from a user query. The block is
/// "DOM Path:" / "Position:" / "React Component:" lines plus an
/// "HTML Element: <tag …>…</tag>" whose flattened markup can run for lines —
/// the user's typed text starts right after the closing tag. Repeats are
/// handled (one block per selected element); everything else is kept.
fn strip_cursor_element_context(t: &str) -> String {
    let mut kept = String::new();
    let mut rest = t;
    while !rest.is_empty() {
        let (line, tail) = rest.split_once('\n').unwrap_or((rest, ""));
        let trimmed = line.trim_start();
        if trimmed.starts_with("DOM Path:")
            || trimmed.starts_with("Position:")
            || trimmed.starts_with("React Component:")
        {
            rest = tail;
            continue;
        }
        if let Some(after) = trimmed.strip_prefix("HTML Element: <") {
            let tag: String = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            let close = format!("</{tag}>");
            if let Some(pos) = rest.find(&close) {
                rest = &rest[pos + close.len()..];
            } else {
                rest = tail; // malformed element — drop just this line
            }
            continue;
        }
        kept.push_str(line);
        kept.push('\n');
        rest = tail;
    }
    kept.trim().to_string()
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

/// Workspace folder a prompt belongs to, when the transcript reveals it:
/// Claude lines carry `cwd`; Cursor encodes the folder in its per-project
/// transcript directory name. None → capture falls back to the project's
/// manually set path.
pub fn extract_folder(source: &str, path: &std::path::Path, line: &Value) -> Option<String> {
    match source {
        "claude" => line["cwd"].as_str().map(str::to_string),
        "cursor" => {
            // ~/.cursor/projects/<dash-encoded-folder>/agent-transcripts/…
            let s = path_slash(path);
            let enc = s.split("/.cursor/projects/").nth(1)?.split('/').next()?;
            decode_dashed_path(enc)
        }
        _ => None,
    }
}

/// Cursor's project dir name is the workspace path with every separator (and
/// space) turned into '-': "Users-alice-code-my-app". That is
/// ambiguous ('-' may be part of a real name), so decode by walking the real
/// filesystem: try token joins (longest first, '-' and ' ' variants) and keep
/// whatever actually exists as a directory. Non-folder workspaces (temp
/// "workspace.json" multi-root setups) simply fail to resolve → None.
/// Nothing here is machine-specific: decoding only ever *probes the local
/// filesystem* of whatever machine the app runs on, starting from that OS's
/// root — "/" on macOS/Linux, "<drive>:\" on Windows (Cursor puts the drive
/// letter first in the encoded name, e.g. "c-Users-…"). If the encoded name
/// doesn't resolve to a real directory on this machine, we return None and
/// tracking falls back to the project's manually set folder.
fn decode_dashed_path(enc: &str) -> Option<String> {
    if cfg!(windows) {
        let (drive, rest) = enc.split_once('-')?;
        if drive.len() == 1 && drive.chars().all(|c| c.is_ascii_alphabetic()) {
            let root = format!("{}:\\", drive.to_uppercase());
            return decode_dashed_path_from(std::path::Path::new(&root), rest);
        }
        return None;
    }
    decode_dashed_path_from(std::path::Path::new("/"), enc)
}

fn decode_dashed_path_from(root: &std::path::Path, enc: &str) -> Option<String> {
    fn go(base: std::path::PathBuf, toks: &[&str]) -> Option<std::path::PathBuf> {
        if toks.is_empty() {
            return Some(base);
        }
        for k in (1..=toks.len().min(5)).rev() {
            for mask in 0u32..(1 << (k - 1)) {
                let mut name = String::from(toks[0]);
                for (i, t) in toks[1..k].iter().enumerate() {
                    name.push(if mask >> i & 1 == 1 { ' ' } else { '-' });
                    name.push_str(t);
                }
                let p = base.join(&name);
                if p.is_dir() {
                    if let Some(hit) = go(p, &toks[k..]) {
                        return Some(hit);
                    }
                }
            }
        }
        None
    }
    let toks: Vec<&str> = enc.split('-').filter(|t| !t.is_empty()).collect();
    if toks.is_empty() {
        return None;
    }
    go(root.to_path_buf(), &toks).map(|p| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shape taken from a real Cursor "select element" transcript line: the
    /// DOM context lives inside <user_query>, typed text follows the closing
    /// tag of the HTML Element snippet on the same line.
    #[test]
    fn cursor_element_context_stripped() {
        let line: Value = serde_json::from_str(
            r#"{"role":"user","message":{"content":[{"type":"text","text":
            "<user_query>\nDOM Path: main.min-h > div.card p-4\nPosition: top=332px, left=24px\nReact Component: Todo\nHTML Element: <div class=\"card\" data-cursor-element-id=\"cursor-el-64\">Your Tasks All Active</div> make this scrollable and add search\n\nimport x from 'y';\n</user_query>"
            }]}}"#,
        )
        .unwrap();
        assert_eq!(
            extract_prompt("cursor", &line).unwrap(),
            "make this scrollable and add search\n\nimport x from 'y';"
        );
        // plain prompts pass through untouched
        let plain: Value = serde_json::from_str(
            r#"{"role":"user","message":{"content":"<user_query>fix the bug</user_query>"}}"#,
        )
        .unwrap();
        assert_eq!(extract_prompt("cursor", &plain).unwrap(), "fix the bug");
    }

    /// No machine-specific paths: the test builds its own throwaway tree
    /// under the OS temp dir, so it runs the same on any macOS/Windows/Linux
    /// box. The dir names are arbitrary — they only exercise the two tricky
    /// cases (a real '-' and a real ' ' inside a folder name).
    #[test]
    fn decode_cursor_project_dir() {
        let root = std::env::temp_dir().join(format!("decode-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home/dev/My Projects/demo-app")).unwrap();
        std::fs::create_dir_all(root.join("home/dev/demo-app")).unwrap();
        std::fs::create_dir_all(root.join("home/dev/demo/app")).unwrap();
        let dec = |enc: &str| decode_dashed_path_from(&root, enc);
        assert_eq!(
            dec("home-dev-My-Projects-demo-app").unwrap(),
            root.join("home/dev/My Projects/demo-app").to_string_lossy()
        );
        // both "demo-app" and "demo/app" exist → longest single name wins
        assert_eq!(
            dec("home-dev-demo-app").unwrap(),
            root.join("home/dev/demo-app").to_string_lossy()
        );
        assert_eq!(dec("home-dev-nope"), None);
        let _ = std::fs::remove_dir_all(&root);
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
            let t = strip_tag(&t, "<user_query>", "</user_query>")
                .map(str::to_string)
                .unwrap_or(t);
            // "select element" attachments put DOM context inside user_query,
            // before the typed text — drop it so only the prompt is saved
            if t.contains("HTML Element:") || t.contains("DOM Path:") {
                strip_cursor_element_context(&t)
            } else {
                t
            }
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

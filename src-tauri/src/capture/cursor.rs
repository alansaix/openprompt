//! Cursor transcript format — IDE, agent window and CLI all write
//! `~/.cursor/projects/<dash-encoded-folder>/agent-transcripts/**.jsonl`.

use serde_json::Value;

use super::parse::{strip_tag, text_from_content, Change, Edit};

pub fn matches(path: &str) -> bool {
    path.contains("/.cursor/projects/") && path.contains("/agent-transcripts/")
}

pub fn prompt(line: &Value) -> Option<String> {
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
    Some(if t.contains("HTML Element:") || t.contains("DOM Path:") {
        strip_element_context(&t)
    } else {
        t
    })
}

/// Cursor encodes the workspace in its per-project transcript directory name:
/// `~/.cursor/projects/<dash-encoded-folder>/agent-transcripts/…`
pub fn folder(path: &std::path::Path) -> Option<String> {
    let s = crate::paths::path_slash(path);
    let enc = s.split("/.cursor/projects/").nth(1)?.split('/').next()?;
    decode_dashed_path(enc)
}

/// Cursor logs the tool *call*, several per assistant message, and never the
/// file's prior content.
pub fn edits(line: &Value) -> Vec<Edit> {
    if line["role"].as_str() != Some("assistant") {
        return vec![];
    }
    let Some(parts) = line["message"]["content"].as_array() else {
        return vec![];
    };
    parts
        .iter()
        .filter(|p| p["type"].as_str() == Some("tool_use"))
        .filter_map(|p| {
            let inp = &p["input"];
            let path = inp["path"].as_str()?.to_string();
            let change = match p["name"].as_str()? {
                "Write" => Change::Write(inp["contents"].as_str()?.to_string()),
                "StrReplace" => Change::Replace {
                    old: inp["old_string"].as_str()?.to_string(),
                    new: inp["new_string"].as_str()?.to_string(),
                    all: false,
                },
                "Delete" => Change::Delete,
                _ => return None,
            };
            Some(Edit {
                path,
                before: None,
                change,
            })
        })
        .collect()
}

/// Remove Cursor's element-selection context from a user query. The block is
/// "DOM Path:" / "Position:" / "React Component:" lines plus an
/// "HTML Element: <tag …>…</tag>" whose flattened markup can run for lines —
/// the user's typed text starts right after the closing tag. Repeats are
/// handled (one block per selected element); everything else is kept.
fn strip_element_context(t: &str) -> String {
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

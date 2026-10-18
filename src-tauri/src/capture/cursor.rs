//! Cursor transcript format - IDE, agent window and CLI all write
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
    // The text box is the only turn wrapped in user_query. Context dumps and
    // "continue" nudges are user-role lines with no query.
    let t = strip_tag(&t, "<user_query>", "</user_query>")?.trim();
    if t.is_empty() || is_cursor_system(t) {
        return None;
    }
    // "select element" DOM context sits before the typed text — drop it.
    Some(if t.contains("HTML Element:") || t.contains("DOM Path:") {
        strip_element_context(t)
    } else {
        t.to_string()
    })
}

/// When the user sent the turn [`prompt`] returns, in epoch ms, from the
/// `<timestamp>` Cursor writes before the query ("Saturday, Sep 26, 2026,
/// 12:35 PM (UTC+5:30)"). Cursor logs a turn once it is over, so its edits are
/// already on disk; they are the files written after this. It is only to the
/// minute, so this is the start of that minute.
pub fn sent_at(line: &Value) -> Option<u64> {
    if line["role"].as_str() != Some("user") {
        return None;
    }
    let t = text_from_content(&line["message"]["content"]);
    parse_timestamp(strip_tag(&t, "<timestamp>", "</timestamp>")?.trim())
}

fn parse_timestamp(s: &str) -> Option<u64> {
    let (when, zone) = s.rsplit_once(" (UTC")?;
    let zone = zone.strip_suffix(')')?;
    let east = match zone.split_at_checked(1) {
        None | Some(("", _)) => 0,
        Some((sign, hm)) => {
            let (h, m) = hm.split_once(':').unwrap_or((hm, "0"));
            let secs = h.parse::<i32>().ok()? * 3600 + m.parse::<i32>().ok()? * 60;
            match sign {
                "+" => secs,
                "-" => -secs,
                _ => return None,
            }
        }
    };
    // Drop the weekday: "Sep 26, 2026, 12:35 PM".
    let when = when.split_once(", ")?.1;
    let local = chrono::NaiveDateTime::parse_from_str(when, "%b %d, %Y, %I:%M %p").ok()?;
    let at = local
        .and_local_timezone(chrono::FixedOffset::east_opt(east)?)
        .single()?;
    u64::try_from(at.timestamp_millis()).ok()
}

/// Cursor injects these as `<user_query>` after a task or subagent, not from the box.
fn is_cursor_system(t: &str) -> bool {
    t.starts_with("Briefly inform the user about the task result")
        || t.starts_with("Perform any necessary follow-up actions")
}

/// Workspace from the dash-encoded folder in `~/.cursor/projects/<folder>/`.
pub fn folder(path: &std::path::Path) -> Option<String> {
    let s = crate::paths::path_slash(path);
    let enc = s.split("/.cursor/projects/").nth(1)?.split('/').next()?;
    decode_dashed_path(enc)
}

/// Tool calls on assistant messages; Cursor never logs prior file content.
pub fn edits(line: &Value) -> Vec<Edit> {
    if line["role"].as_str() != Some("assistant") {
        return vec![];
    }
    let mut out = Vec::new();
    if let Some(parts) = line["message"]["content"].as_array() {
        for p in parts {
            if p["type"].as_str() == Some("tool_use") {
                out.extend(edits_from_tool(p));
            }
        }
    }
    out
}

fn tool_path(inp: &Value) -> Option<String> {
    ["path", "file_path", "filePath", "target_file"]
        .iter()
        .find_map(|k| inp[k].as_str().map(str::to_string))
        .filter(|s| !s.is_empty())
}

fn text_field<'a>(inp: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| inp[k].as_str())
}

fn edits_from_tool(p: &Value) -> Vec<Edit> {
    let Some(name) = p["name"].as_str() else {
        return vec![];
    };
    let inp = &p["input"];
    match name {
        "Write" | "write" => {
            let Some(path) = tool_path(inp) else {
                return vec![];
            };
            let change = match text_field(inp, &["contents", "content"]) {
                Some(text) => Change::Write(text.to_string()),
                None => Change::Touch,
            };
            vec![one(path, change)]
        }
        "StrReplace" | "Edit" | "search_replace" | "edit_file" => {
            let Some(path) = tool_path(inp) else {
                return vec![];
            };
            match (
                text_field(inp, &["old_string", "old_str"]),
                text_field(inp, &["new_string", "new_str"]),
            ) {
                (Some(old), Some(new)) => vec![one(
                    path,
                    Change::Replace {
                        old: old.to_string(),
                        new: new.to_string(),
                        all: inp["replace_all"].as_bool().unwrap_or(false),
                    },
                )],
                _ => vec![one(path, Change::Touch)],
            }
        }
        "MultiEdit" | "multi_edit" => {
            let Some(path) = tool_path(inp) else {
                return vec![];
            };
            let Some(edits) = inp["edits"].as_array() else {
                return vec![one(path, Change::Touch)];
            };
            let mut out = Vec::new();
            for e in edits {
                match (
                    text_field(e, &["old_string", "old_str"]),
                    text_field(e, &["new_string", "new_str"]),
                ) {
                    (Some(old), Some(new)) => out.push(one(
                        path.clone(),
                        Change::Replace {
                            old: old.to_string(),
                            new: new.to_string(),
                            all: false,
                        },
                    )),
                    _ => {}
                }
            }
            if out.is_empty() {
                out.push(one(path, Change::Touch));
            }
            out
        }
        "Delete" | "delete_file" => tool_path(inp)
            .map(|path| vec![one(path, Change::Delete)])
            .unwrap_or_default(),
        // A patch names every file it touches. The hunk text is not applied;
        // the file is re-read, which is what a Write/StrReplace mix used to
        // miss when the rest of the turn arrived as one ApplyPatch.
        "ApplyPatch" | "apply_patch" => patch_files(inp),
        _ => vec![],
    }
}

fn one(path: String, change: Change) -> Edit {
    Edit {
        path,
        before: None,
        change,
    }
}

pub(super) fn patch_files(inp: &Value) -> Vec<Edit> {
    let text = inp
        .as_str()
        .or_else(|| text_field(inp, &["patch", "input"]))
        .unwrap_or("");
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let (delete, rest) = if let Some(rest) = line.strip_prefix("*** Delete File:") {
            (true, rest)
        } else if let Some(rest) = line.strip_prefix("*** Update File:") {
            (false, rest)
        } else if let Some(rest) = line.strip_prefix("*** Add File:") {
            (false, rest)
        } else {
            continue;
        };
        let path = rest.trim().trim_matches('"').to_string();
        if path.is_empty() {
            continue;
        }
        out.push(one(
            path,
            if delete {
                Change::Delete
            } else {
                Change::Touch
            },
        ));
    }
    if out.is_empty() {
        if let Some(path) = tool_path(inp) {
            out.push(one(path, Change::Touch));
        }
    }
    out
}

/// Remove Cursor's element-selection context from a user query.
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
                rest = tail; // malformed element - drop just this line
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


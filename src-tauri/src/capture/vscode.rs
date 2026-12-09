//! VS Code chat sessions (GitHub Copilot Chat and any other chat participant):
//! `<Code>/User/workspaceStorage/<hash>/chatSessions/<session>.jsonl`.
//!
//! The file is a log of the session store: `kind 0` is the initial snapshot
//! (`v.requests`, usually still empty), `kind 1` a key/value change (title,
//! pending edits) and `kind 2` an append under a key - the user's turns arrive
//! as `{"kind":2,"k":["requests"],"v":[{ "message": {"text": ...}}]}` when the
//! user sends, before Copilot writes files. `result` and `elapsedMs` arrive
//! later. The workspace is not on the line; it is in the
//! sibling `workspace.json` of the storage hash.

use serde_json::Value;

use super::parse::{Change, Edit};

pub fn matches(path: &str) -> bool {
    path.contains("/User/workspaceStorage/") && path.contains("/chatSessions/")
}

/// The user turn this line carries. An appended request is one turn; a
/// snapshot (`kind 0`, written when the store compacts) yields its newest, the
/// older ones having been captured as they were appended.
pub fn prompt(line: &Value) -> Option<String> {
    if super::copilot::is_event(line) {
        return super::copilot::prompt(line);
    }
    prompts(line).pop()
}

/// Every user turn on this line: one per appended request, or the snapshot's.
fn prompts(line: &Value) -> Vec<String> {
    requests(line)
        .iter()
        .filter_map(|r| r["message"]["text"].as_str())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

/// The requests this line carries, whichever record kind it is.
fn requests(line: &Value) -> Vec<Value> {
    match line["kind"].as_u64() {
        Some(0) => line["v"]["requests"]
            .as_array()
            .cloned()
            .unwrap_or_default(),
        Some(2)
            if line["k"]
                .as_array()
                .and_then(|k| k.first())
                .and_then(Value::as_str)
                == Some("requests") =>
        {
            line["v"].as_array().cloned().unwrap_or_default()
        }
        _ => vec![],
    }
}

/// The workspace folder: `workspaceStorage/<hash>/workspace.json` next to the
/// `chatSessions` dir names it as a `file://` URI, or points at a
/// `.code-workspace` file whose first folder is the workspace.
///
/// Untitled multi-root workspaces store each root relative to that file
/// (`../../Desktop/Project/Frontend`). The `..` segments have to be collapsed
/// or the path never matches a watched folder and every prompt is dropped.
pub fn folder(path: &std::path::Path) -> Option<String> {
    if super::copilot::matches(&crate::paths::path_slash(path)) {
        return super::copilot::folder(path);
    }
    let meta = path.parent()?.parent()?.join("workspace.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(meta).ok()?).ok()?;
    if let Some(uri) = v["folder"].as_str() {
        return file_uri_path(uri).map(|p| logical_path(std::path::Path::new(&p)));
    }
    let ws = file_uri_path(v["workspace"].as_str()?)?;
    workspace_root(std::path::Path::new(&ws), &crate::store::read_store())
}

/// The root of a `.code-workspace` (or Cursor's untitled `workspace.json`) a
/// prompt belongs to: the first one a project watches, else the first. Roots
/// are relative to the file or `file://` URIs.
pub(super) fn workspace_root(ws: &std::path::Path, store: &Value) -> Option<String> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(ws).ok()?).ok()?;
    let roots = v["folders"]
        .as_array()?
        .iter()
        .filter_map(|f| {
            let p = f["path"]
                .as_str()
                .map(str::to_string)
                .or_else(|| file_uri_path(f["uri"].as_str()?))?;
            let p = std::path::Path::new(&p);
            let joined = if p.is_absolute() {
                p.to_path_buf()
            } else {
                ws.parent()?.join(p)
            };
            Some(logical_path(&joined))
        })
        .collect();
    super::parse::watched_root(store, roots)
}

/// Collapse `.` and `..` without touching the filesystem.
///
/// `canonicalize` would also resolve symlinks and require the folder to exist,
/// and a symlink spelling would no longer match the path the project was added as.
fn logical_path(path: &std::path::Path) -> String {
    use std::path::Component;
    let mut out = std::path::PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    crate::paths::path_slash(&out)
}

/// `file:///Users/x/My%20App` -> `/Users/x/My App`; Windows `file:///c%3A/...` -> `c:/...`.
pub(super) fn file_uri_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let decoded = percent_decode(rest);
    // Windows URIs carry a leading slash before the drive letter.
    let bytes = decoded.as_bytes();
    if bytes.len() > 2 && bytes[0] == b'/' && bytes[2] == b':' && bytes[1].is_ascii_alphabetic() {
        return Some(decoded[1..].to_string());
    }
    Some(decoded)
}

fn percent_decode(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            // by bytes: `%` before a multi-byte character is not an escape,
            // and slicing the text there would land inside the character
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// When the user sent the turn [`prompt`] returns, in epoch ms: the request's
/// `timestamp`, else its end time less `elapsedMs` for a finished one. Writes
/// on disk from before this are not the agent's.
pub fn sent_at(line: &Value) -> Option<u64> {
    if super::copilot::is_event(line) {
        return super::copilot::sent_at(line);
    }
    let r = requests(line).into_iter().rev().find(|r| {
        r["message"]["text"]
            .as_str()
            .is_some_and(|t| !t.trim().is_empty())
    })?;
    let ms = |v: &Value| v.as_f64().filter(|n| *n > 0.0).map(|n| n as u64);
    ms(&r["timestamp"]).or_else(|| {
        let took = ms(&r["elapsedMs"]).or_else(|| ms(&r["result"]["timings"]["totalElapsed"]))?;
        Some(crate::store::now_ms().saturating_sub(took))
    })
}

/// The appended request already contains the finished reply, so the files
/// are on disk and the prompt can be snapshotted now.
pub fn request_already_done(line: &Value) -> bool {
    requests(line).iter().any(|r| {
        r.get("result").is_some() || r.get("elapsedMs").is_some() || r.get("followups").is_some()
    })
}

/// A later patch that means the reply is finished. Streaming `response` parts
/// arrive while Copilot is still editing, so they must not start the quiet timer.
pub fn reply_landed(line: &Value) -> bool {
    let Some(key) = line["k"]
        .as_array()
        .and_then(|k| k.last())
        .and_then(Value::as_str)
    else {
        return false;
    };
    matches!(key, "result" | "elapsedMs")
}

/// Files the agent edited in this reply: its `textEditGroup` response parts.
/// The session keeps no diff, so each is a `Touch` re-read from disk.
///
/// Not `editedFileEvents`: those are the user's Keep / Undo of the *previous*
/// reply, sent along with the next request, so reading them put one turn's
/// files on the turn after it.
pub fn edits(line: &Value) -> Vec<Edit> {
    if super::copilot::is_event(line) {
        return super::copilot::edits(line);
    }
    response_parts(line)
        .iter()
        .filter(|p| p["kind"].as_str() == Some("textEditGroup"))
        .filter_map(|p| {
            let path = p["uri"]["fsPath"]
                .as_str()
                .or_else(|| p["uri"]["path"].as_str())?
                .to_string();
            Some(Edit {
                path,
                before: None,
                change: Change::Touch,
            })
        })
        .collect()
}

/// Reply parts streamed onto `requests/<n>/response`, or carried by a request
/// appended already answered. A `kind 0` snapshot repeats old replies, so it
/// yields none.
fn response_parts(line: &Value) -> Vec<Value> {
    let k = line["k"].as_array().map(Vec::as_slice).unwrap_or_default();
    if k.len() == 3 && k[0] == "requests" && k[2] == "response" {
        return line["v"].as_array().cloned().unwrap_or_default();
    }
    if line["kind"].as_u64() != Some(2) {
        return vec![];
    }
    requests(line)
        .iter()
        .flat_map(|r| r["response"].as_array().cloned().unwrap_or_default())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_percent_before_other_text_is_not_an_escape() {
        assert_eq!(percent_decode("/My%20Project/a%2Bb"), "/My Project/a+b");
        assert_eq!(percent_decode("caf%C3%A9"), "café");
        // not hex after it, or a character of several bytes: left as written
        assert_eq!(percent_decode("100%zz"), "100%zz");
        assert_eq!(percent_decode("%aé"), "%aé");
        assert_eq!(percent_decode("50%"), "50%");
    }
}

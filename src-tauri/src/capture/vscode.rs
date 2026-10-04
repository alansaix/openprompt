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
    let ws_file: Value = serde_json::from_str(&std::fs::read_to_string(&ws).ok()?).ok()?;
    let first = ws_file["folders"].as_array()?.first()?["path"].as_str()?;
    let p = std::path::Path::new(first);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::path::Path::new(&ws).parent()?.join(p)
    };
    Some(logical_path(&joined))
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
fn file_uri_path(uri: &str) -> Option<String> {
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
            if let Ok(n) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(n);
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
    use serde_json::json;

    #[test]
    fn appended_requests_and_snapshots_both_yield_the_typed_text() {
        let appended = json!({
            "kind": 2, "k": ["requests"],
            "v": [{ "requestId": "r1", "message": { "text": "  make the button toggle  " },
                    "response": [] }]
        });
        assert_eq!(prompts(&appended), vec!["make the button toggle"]);
        let snapshot = json!({ "kind": 0, "v": { "version": 3, "requests": [
            { "message": { "text": "first" } }, { "message": { "text": "second" } } ] } });
        assert_eq!(prompts(&snapshot), vec!["first", "second"]);
        // key/value changes and appends under other keys are not turns
        assert!(prompts(&json!({ "kind": 1, "k": ["customTitle"], "v": "Title" })).is_empty());
        assert!(prompts(
            &json!({ "kind": 2, "k": ["pendingRequests"], "v": [{ "message": { "text": "x" } }] })
        )
        .is_empty());
    }

    /// Real shape (Copilot, Oct 2026): the reply's own edit is a `textEditGroup`
    /// part; the next request carries the user's Keep of it in `editedFileEvents`.
    #[test]
    fn reply_edits_are_this_turns_and_keep_events_are_not() {
        let group = |p: &str| {
            json!({ "kind": "textEditGroup", "uri": { "$mid": 1, "fsPath": p, "scheme": "file" },
                    "edits": [[{ "text": "x" }]] })
        };
        let streamed = json!({ "kind": 2, "k": ["requests", 0, "response"], "v": [
            { "kind": "undoStop" },
            { "kind": "codeblockUri", "uri": { "fsPath": "/w/app/page.tsx" } },
            group("/w/app/page.tsx"),
            group("/w/api/server.js"),
        ] });
        let e = edits(&streamed);
        assert_eq!(
            e.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(),
            vec!["/w/app/page.tsx", "/w/api/server.js"]
        );
        assert!(matches!(e[0].change, Change::Touch));
        // appended already answered: its reply's edits count
        let done = json!({ "kind": 2, "k": ["requests"], "v": [{
            "message": { "text": "fix it" }, "response": [group("/w/app/page.tsx")] }] });
        assert_eq!(edits(&done).len(), 1);
        // the next request's Keep of the previous reply is not an edit of this one
        let next = json!({ "kind": 2, "k": ["requests"], "v": [{
            "message": { "text": "again" }, "response": [],
            "editedFileEvents": [{ "uri": { "fsPath": "/w/app/page.tsx" }, "eventKind": 1 }]
        }] });
        assert!(edits(&next).is_empty());
        // a compaction snapshot repeats old replies
        let snap = json!({ "kind": 0, "v": { "requests": [{
            "message": { "text": "old" }, "response": [group("/w/app/page.tsx")] }] } });
        assert!(edits(&snap).is_empty());
    }

    #[test]
    fn in_progress_request_waits_for_the_reply_patch() {
        let sent = json!({
            "kind": 2, "k": ["requests"],
            "v": [{ "message": { "text": "Update all frontend" }, "response": [] }]
        });
        assert!(!request_already_done(&sent));
        assert!(!reply_landed(&sent));
        let done = json!({
            "kind": 2, "k": ["requests"],
            "v": [{ "message": { "text": "hello" }, "result": { "value": "ok" }, "elapsedMs": 12 }]
        });
        assert!(request_already_done(&done));
        // the reply is patched onto requests[n] after the user line
        assert!(reply_landed(
            &json!({ "kind": 1, "k": ["requests", 1, "elapsedMs"], "v": 1400 })
        ));
        assert!(reply_landed(
            &json!({ "kind": 1, "k": ["requests", 1, "result"], "v": {} })
        ));
        // streamed response parts are mid-turn; the file write often comes later
        assert!(!reply_landed(&json!({
            "kind": 2, "k": ["requests", 1, "response"], "v": [{ "value": "done" }]
        })));
        assert!(!reply_landed(
            &json!({ "kind": 1, "k": ["customTitle"], "v": "Title" })
        ));
        assert!(!reply_landed(
            &json!({ "kind": 1, "k": ["requests", 1, "completionTokens"], "v": 10 })
        ));
    }

    #[test]
    fn sent_time_is_the_requests_own() {
        let sent = json!({ "kind": 2, "k": ["requests"], "v": [
            { "message": { "text": "fix it" }, "timestamp": 1_758_600_000_000u64 } ] });
        assert_eq!(sent_at(&sent), Some(1_758_600_000_000));
        // finished, no timestamp: its end less the time it took
        let done = json!({ "kind": 2, "k": ["requests"], "v": [
            { "message": { "text": "fix it" }, "elapsedMs": 60_000 } ] });
        let at = sent_at(&done).unwrap();
        let now = crate::store::now_ms();
        assert!(at <= now - 60_000 && at > now - 70_000);
        assert_eq!(
            sent_at(&json!({ "kind": 1, "k": ["customTitle"], "v": "x" })),
            None
        );
    }

    #[test]
    fn file_uris_decode_on_every_os() {
        assert_eq!(
            file_uri_path("file:///Users/x/My%20App").as_deref(),
            Some("/Users/x/My App")
        );
        assert_eq!(
            file_uri_path("file:///c%3A/Users/x/app").as_deref(),
            Some("c:/Users/x/app")
        );
        assert_eq!(file_uri_path("vscode-remote://ssh/x"), None);
    }

    #[test]
    fn workspace_json_names_the_folder() {
        let dir = std::env::temp_dir().join(format!("op-vscode-{}", std::process::id()));
        let sessions = dir.join("hash").join("chatSessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(
            dir.join("hash").join("workspace.json"),
            r#"{ "folder": "file:///Users/x/Desktop/react" }"#,
        )
        .unwrap();
        let session = sessions.join("s.jsonl");
        assert_eq!(folder(&session).as_deref(), Some("/Users/x/Desktop/react"));
        // a .code-workspace with relative folders resolves against the file
        let ws = dir.join("proj.code-workspace");
        std::fs::write(&ws, r#"{ "folders": [{ "path": "app" }] }"#).unwrap();
        std::fs::write(
            dir.join("hash").join("workspace.json"),
            format!(
                r#"{{ "workspace": "file://{}" }}"#,
                crate::paths::path_slash(&ws)
            ),
        )
        .unwrap();
        assert_eq!(
            folder(&session).as_deref(),
            Some(crate::paths::path_slash(&dir.join("app")).as_str())
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Untitled multi-root workspaces store each root relative to the
    /// workspace file (`../../Desktop/Project/Frontend`). Joining without
    /// collapsing `..` produced a path no watched folder ever matched, so
    /// every VS Code prompt was dropped.
    #[test]
    fn relative_workspace_roots_collapse_parent_segments() {
        let dir = std::env::temp_dir().join(format!("op-vscode-dotdot-{}", std::process::id()));
        let ws_dir = dir.join("Library/Application Support/Code/Workspaces/1790006339395");
        let sessions = dir.join("hash").join("chatSessions");
        std::fs::create_dir_all(&ws_dir).unwrap();
        std::fs::create_dir_all(&sessions).unwrap();
        let app = dir.join("Desktop/Project/Frontend");
        let ws = ws_dir.join("workspace.json");
        std::fs::write(
            &ws,
            r#"{ "folders": [
                { "path": "../../../../../Desktop/Project/Backend" },
                { "path": "../../../../../Desktop/Project/Frontend" }
            ] }"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("hash").join("workspace.json"),
            format!(
                r#"{{ "workspace": "file://{}" }}"#,
                crate::paths::path_slash(&ws)
            ),
        )
        .unwrap();
        let session = sessions.join("s.jsonl");
        assert_eq!(
            folder(&session).as_deref(),
            Some(crate::paths::path_slash(&dir.join("Desktop/Project/Backend")).as_str())
        );
        // a single-root file whose only folder is Frontend still resolves
        std::fs::write(
            &ws,
            r#"{ "folders": [{ "path": "../../../../../Desktop/Project/Frontend" }] }"#,
        )
        .unwrap();
        assert_eq!(
            folder(&session).as_deref(),
            Some(crate::paths::path_slash(&app).as_str())
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

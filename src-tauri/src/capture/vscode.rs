//! VS Code chat sessions (GitHub Copilot Chat and any other chat participant):
//! `<Code>/User/workspaceStorage/<hash>/chatSessions/<session>.jsonl`.
//!
//! The file is a log of the session store: `kind 0` is the initial snapshot
//! (`v.requests`, usually still empty), `kind 1` a key/value change (title,
//! pending edits) and `kind 2` an append under a key - the user's turns arrive
//! as `{"kind":2,"k":["requests"],"v":[{ "message": {"text": ...}, ... }]}` once
//! the response has finished. The workspace is not on the line; it is in the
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
pub fn folder(path: &std::path::Path) -> Option<String> {
    let meta = path.parent()?.parent()?.join("workspace.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(meta).ok()?).ok()?;
    if let Some(uri) = v["folder"].as_str() {
        return file_uri_path(uri);
    }
    let ws = file_uri_path(v["workspace"].as_str()?)?;
    let ws_file: Value = serde_json::from_str(&std::fs::read_to_string(&ws).ok()?).ok()?;
    let first = ws_file["folders"].as_array()?.first()?["path"].as_str()?;
    let p = std::path::Path::new(first);
    if p.is_absolute() {
        return Some(first.to_string());
    }
    let base = std::path::Path::new(&ws).parent()?;
    Some(crate::paths::path_slash(&base.join(p)))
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

/// Files the agent edited during a request (`editedFileEvents`); the session
/// keeps no diff, so each is a `Touch` re-read from disk.
pub fn edits(line: &Value) -> Vec<Edit> {
    requests(line)
        .iter()
        .flat_map(|r| {
            r["editedFileEvents"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|e| {
            let path = e["uri"]["fsPath"]
                .as_str()
                .or_else(|| e["uri"]["path"].as_str())?
                .to_string();
            Some(Edit {
                path,
                before: None,
                change: Change::Touch,
            })
        })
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

    #[test]
    fn edited_files_become_touches() {
        let line = json!({ "kind": 2, "k": ["requests"], "v": [{
            "message": { "text": "fix it" },
            "editedFileEvents": [{ "uri": { "fsPath": "/w/app/page.tsx", "scheme": "file" }, "eventKind": 3 }]
        }] });
        let e = edits(&line);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].path, "/w/app/page.tsx");
        assert!(matches!(e[0].change, Change::Touch));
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
}

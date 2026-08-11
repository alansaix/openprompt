//! Claude Code transcript format (CLI, Desktop, Cowork).

use serde_json::Value;

use super::parse::{text_from_content, Change, Edit};

pub fn matches(path: &str) -> bool {
    path.contains("/.claude/projects/")
}

/// Openers of a Claude Code slash-command turn - the echo of the command and its printed output, neither of which the user typed.
const HARNESS_TAGS: [&str; 2] = ["<command-name>", "<local-command-stdout>"];

pub fn prompt(line: &Value) -> Option<String> {
    if line["type"].as_str() != Some("user") {
        return None;
    }
    if let Some(kind) = line["origin"]["kind"].as_str() {
        if kind != "human" {
            return None;
        }
    }
    // Claude Code injects its own scaffolding as `user` turns: hook and
    if line["isMeta"].as_bool() == Some(true) {
        return None;
    }
    let t = text_from_content(&line["message"]["content"]);
    if t.is_empty() || HARNESS_TAGS.iter().any(|tag| t.trim_start().starts_with(tag)) {
        return None;
    }
    Some(t)
}

/// Claude lines carry `cwd` - except Cowork's, whose cwd is its own sandbox
pub fn folder(line: &Value) -> Option<String> {
    let cwd = line["cwd"].as_str()?;
    if cwd.replace('\\', "/").contains("/local-agent-mode-sessions/") {
        return cowork_selected_folder(cwd);
    }
    Some(cwd.to_string())
}

/// `<…>/local-agent-mode-sessions/<a>/<b>/local_X/outputs` → read the sibling `<…>/<a>/<b>/local_X.json` and return the first attached folder.
fn cowork_selected_folder(cwd: &str) -> Option<String> {
    let slash = cwd.replace('\\', "/");
    let marker = "/local-agent-mode-sessions/";
    let start = slash.find(marker)? + marker.len();
    let mut meta = String::from(&slash[..start]);
    for comp in slash[start..].split('/') {
        meta.push_str(comp);
        if comp.starts_with("local_") {
            meta.push_str(".json");
            let v: Value = serde_json::from_str(&std::fs::read_to_string(&meta).ok()?).ok()?;
            return v["userSelectedFolders"][0].as_str().map(str::to_string);
        }
        meta.push('/');
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cowork's transcript cwd is its sandbox; the attached folder lives in the
    #[test]
    fn cowork_folder_read_from_session_metadata() {
        let root = std::env::temp_dir().join(format!("cowork-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sess = root.join("local-agent-mode-sessions/a/b");
        std::fs::create_dir_all(sess.join("local_x/outputs")).unwrap();
        let cwd = sess.join("local_x/outputs").to_string_lossy().into_owned();
        let line = |cwd: &str| serde_json::json!({ "type": "user", "cwd": cwd });

        // no metadata file yet → no folder, prompt stays unassigned
        assert_eq!(folder(&line(&cwd)), None);

        std::fs::write(
            sess.join("local_x.json"),
            r#"{ "sessionId": "local_x", "userSelectedFolders": ["/w/real-project"] }"#,
        )
        .unwrap();
        assert_eq!(folder(&line(&cwd)).as_deref(), Some("/w/real-project"));

        // a chat-only session records an empty list - still no folder
        std::fs::write(sess.join("local_x.json"), r#"{ "userSelectedFolders": [] }"#).unwrap();
        assert_eq!(folder(&line(&cwd)), None);

        // a normal Claude Code cwd passes straight through
        assert_eq!(folder(&line("/w/app")).as_deref(), Some("/w/app"));
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// Claude records the outcome in `toolUseResult`: `originalFile` plus either the whole new `content` or the `oldString`/`newString` it replaced.
pub fn edits(line: &Value) -> Vec<Edit> {
    let r = &line["toolUseResult"];
    // Read results nest their path under "file" - only writes have it at the top level
    let Some(path) = r["filePath"].as_str() else {
        return vec![];
    };
    let change = match r["content"].as_str() {
        Some(c) => Change::Write(c.to_string()),
        None => {
            let (Some(old), Some(new)) = (r["oldString"].as_str(), r["newString"].as_str()) else {
                return vec![];
            };
            Change::Replace {
                old: old.to_string(),
                new: new.to_string(),
                all: r["replaceAll"].as_bool() == Some(true),
            }
        }
    };
    vec![Edit {
        path: path.to_string(),
        before: r["originalFile"].as_str().map(str::to_string),
        change,
    }]
}

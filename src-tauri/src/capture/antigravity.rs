//! Antigravity transcript format (`brain/<uuid>/.../transcript.jsonl`).

use std::collections::BTreeMap;
use std::io::BufRead;
use std::path::Path;
use std::sync::Mutex;

use serde_json::Value;

use super::parse::{strip_tag, Change, Edit};

pub fn matches(path: &str) -> bool {
    // "antigravity" without the trailing '/' so -cli and -ide match too
    path.contains("/.gemini/antigravity")
        && path.contains("/brain/")
        && path.ends_with("/logs/transcript.jsonl")
}

/// The step as `transcript_full.jsonl` has it, when this line was cut short.
/// `transcript.jsonl` keeps ~4 KB of a long prompt or diff with
/// `<truncated N bytes>` in the middle, and that half-prompt is what was saved.
pub fn untruncated(path: &Path, line: Value) -> Value {
    if line["truncated_fields"]
        .as_array()
        .is_none_or(|f| f.is_empty())
    {
        return line;
    }
    let (step, kind) = (line["step_index"].clone(), line["type"].clone());
    let full = path.with_file_name("transcript_full.jsonl");
    let Ok(file) = std::fs::File::open(crate::paths::readable(&full)) else {
        return line;
    };
    std::io::BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter_map(|l| serde_json::from_str::<Value>(&l).ok())
        .find(|v| v["step_index"] == step && v["type"] == kind && v["truncated_fields"].is_null())
        .unwrap_or(line)
}

/// Workspaces read per conversation. One with none yet is asked again after a
/// few seconds: its row can land just after its first step.
static ROOTS: Mutex<BTreeMap<String, (u64, Vec<String>)>> = Mutex::new(BTreeMap::new());
const RETRY_MS: u64 = 5_000;

/// The workspace the conversation was opened on. The transcript never names
/// one; Antigravity keeps it in `conversation_summaries.db` beside `brain/`.
/// Without it every prompt waited unassigned for an edit to prove its project,
/// and was purged when none came.
pub fn folder(path: &Path) -> Option<String> {
    let s = crate::paths::path_slash(path);
    let (app, rest) = s.split_once("/brain/")?;
    let id = rest.split('/').next()?;
    let key = format!("{app}/{id}");
    let now = crate::store::now_ms();
    let cached = ROOTS.lock().ok()?.get(&key).cloned();
    let roots = match cached {
        Some((at, roots)) if !roots.is_empty() || now.saturating_sub(at) < RETRY_MS => roots,
        _ => {
            let roots = workspace_roots(Path::new(app), id).unwrap_or_default();
            ROOTS.lock().ok()?.insert(key, (now, roots.clone()));
            roots
        }
    };
    super::parse::watched_root(&crate::store::read_store(), roots)
}

fn workspace_roots(app: &Path, conversation: &str) -> Option<Vec<String>> {
    use rusqlite::{Connection, OpenFlags};
    let conn = Connection::open_with_flags(
        app.join("conversation_summaries.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(200));
    let uris: String = conn
        .query_row(
            "SELECT workspace_uris FROM conversation_summaries WHERE conversation_id = ?1",
            [conversation],
            |r| r.get(0),
        )
        .ok()?;
    let uris: Vec<String> = serde_json::from_str(&uris).ok()?;
    Some(
        uris.iter()
            .filter_map(|u| super::vscode::file_uri_path(u))
            .collect(),
    )
}

pub fn prompt(line: &Value) -> Option<String> {
    if line["type"].as_str() != Some("USER_INPUT") {
        return None;
    }
    if line["source"].as_str() != Some("USER_EXPLICIT") {
        return None;
    }
    let t = line["content"].as_str()?;
    strip_tag(t, "<USER_REQUEST>", "</USER_REQUEST>")
        .map(str::to_string)
        .filter(|s| !s.is_empty())
}

/// Antigravity names the file in a prose step. Older transcripts use
/// `CODE_ACTION`; current ones use `GENERIC` with the same diff block.
pub fn edits(line: &Value) -> Vec<Edit> {
    if !matches!(line["type"].as_str(), Some("CODE_ACTION" | "GENERIC")) {
        return vec![];
    }
    let Some(c) = line["content"].as_str() else {
        return vec![];
    };
    // Diff block appears after the write and is truncated to hunks.
    if !c.contains("[diff_block_start]") {
        return vec![];
    }
    // Prose: "...tool to: <path>. If relevant..."
    let Some(rest) = c.split(" tool to: ").nth(1) else {
        return vec![];
    };
    let path = rest
        .split(". If relevant")
        .next()
        .unwrap_or(rest)
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches('.');
    if path.is_empty() {
        return vec![];
    }
    vec![Edit {
        path: path.to_string(),
        before: None,
        change: hunk_to_change(c).unwrap_or(Change::Touch),
    }]
}

/// Rebuild both sides of Antigravity's `[diff_block_start] … [diff_block_end]`.
// ponytail: one hunk only. Multi-hunk steps fall back to Touch.
fn hunk_to_change(content: &str) -> Option<Change> {
    let block = strip_tag(content, "[diff_block_start]", "[diff_block_end]")?;
    super::parse::change_from_unified_diff(block)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_prompts_and_workspaces_come_from_antigravitys_own_files() {
        let app = std::env::temp_dir().join(format!("op-agy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&app);
        let logs = app.join("brain/c1/.system_generated/logs");
        std::fs::create_dir_all(&logs).unwrap();
        let cut = r#"{"step_index":0,"type":"USER_INPUT","source":"USER_EXPLICIT","content":"<USER_REQUEST>\nfix the\n<truncated 11 bytes>\n</USER_REQUEST>","truncated_fields":["content"]}"#;
        let full = r#"{"step_index":0,"type":"USER_INPUT","source":"USER_EXPLICIT","content":"<USER_REQUEST>\nfix the login page\n</USER_REQUEST>"}"#;
        std::fs::write(logs.join("transcript.jsonl"), format!("{cut}\n")).unwrap();
        std::fs::write(logs.join("transcript_full.jsonl"), format!("{full}\n")).unwrap();
        let line = untruncated(
            &logs.join("transcript.jsonl"),
            serde_json::from_str(cut).unwrap(),
        );
        assert_eq!(prompt(&line).as_deref(), Some("fix the login page"));

        let conn = rusqlite::Connection::open(app.join("conversation_summaries.db")).unwrap();
        conn.execute_batch(
            r#"CREATE TABLE conversation_summaries (conversation_id text, workspace_uris text);
               INSERT INTO conversation_summaries VALUES
                 ('c1', '["file:///Users/x/My%20App","file:///c%3A/w/b"]');"#,
        )
        .unwrap();
        drop(conn);
        assert_eq!(
            workspace_roots(&app, "c1"),
            Some(vec!["/Users/x/My App".to_string(), "c:/w/b".to_string()])
        );
        assert_eq!(workspace_roots(&app, "other"), None);
        let _ = std::fs::remove_dir_all(&app);
    }
}

//! Dispatch JSONL lines to per-tool parsers; shared types and filters.

use serde_json::Value;

use crate::paths::path_slash;

/// Which IDE source (if any) a transcript path belongs to.
pub fn source_for(path: &std::path::Path) -> Option<&'static str> {
    let s = path_slash(path);
    if !s.ends_with(".jsonl") {
        return None;
    }
    // skip nested agent/tool sub-transcripts - parent chat already has the user turn
    if s.contains("/subagents/") {
        return None;
    }
    // VS Code's agent-host chats; the CLI's and OpenPrompt's own are not captured.
    if super::copilot::matches(&s) {
        return super::copilot::from_vscode(path).then_some("vscode");
    }
    if super::cursor::matches(&s) {
        return Some("cursor");
    }
    if super::claude::matches(&s) {
        return Some("claude");
    }
    if super::antigravity::matches(&s) {
        return Some("antigravity");
    }
    if super::codex::matches(&s) {
        return Some("codex");
    }
    if super::vscode::matches(&s) {
        return Some("vscode");
    }
    None
}

/// One file change. `Replace` is resolved against the baseline in track.rs.
pub enum Change {
    Write(String),
    Replace {
        old: String,
        new: String,
        all: bool,
    },
    Delete,
    /// File changed; re-read from disk. Antigravity diffs are truncated.
    Touch,
}

/// One file operation reported in a transcript line.
pub struct Edit {
    pub path: String,
    pub before: Option<String>,
    pub change: Change,
}

pub(super) fn strip_tag<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let rest = &text[start..];
    let end = rest.find(close)?;
    Some(rest[..end].trim())
}

/// One unified-diff hunk → `Replace`. More than one hunk, or a hunk with only
/// one side, returns `None` so the caller can fall back to a disk re-read.
pub(super) fn change_from_unified_diff(diff: &str) -> Option<Change> {
    let (mut old, mut new) = (Vec::new(), Vec::new());
    let mut hunks = 0;
    for l in diff.lines() {
        if l.starts_with("@@") {
            hunks += 1;
            if hunks > 1 {
                return None;
            }
            continue;
        }
        if hunks == 0 {
            continue;
        }
        match l.chars().next() {
            Some('-') => old.push(&l[1..]),
            Some('+') => new.push(&l[1..]),
            Some(' ') => {
                old.push(&l[1..]);
                new.push(&l[1..]);
            }
            _ => {}
        }
    }
    if old == new || old.is_empty() || new.is_empty() {
        return None;
    }
    Some(Change::Replace {
        old: old.join("\n"),
        new: new.join("\n"),
        all: false,
    })
}

pub(super) fn text_from_content(content: &Value) -> String {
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

/// Workspace folder a prompt belongs to, when the transcript reveals it.
pub fn extract_folder(source: &str, path: &std::path::Path, line: &Value) -> Option<String> {
    match source {
        "claude" => super::claude::folder(line),
        "cursor" => super::cursor::folder(path),
        "codex" => super::codex::folder(path),
        "vscode" => super::vscode::folder(path),
        _ => None,
    }
}

fn content_has_tool(content: &Value) -> bool {
    content.as_array().is_some_and(|parts| {
        parts
            .iter()
            .any(|p| matches!(p["type"].as_str(), Some("tool_use") | Some("tool_call")))
    })
}

/// True when this line says the assistant turn is finished (not the next user prompt).
pub fn turn_ended(source: &str, line: &Value) -> bool {
    match source {
        "cursor" => line["type"].as_str() == Some("turn_ended"),
        "codex" => {
            line["type"].as_str() == Some("event_msg")
                && matches!(
                    line["payload"]["type"].as_str(),
                    Some("task_complete") | Some("turn_aborted")
                )
        }
        "claude" => {
            line["type"].as_str() == Some("result")
                || line["stop_reason"].as_str() == Some("end_turn")
                || line["message"]["stop_reason"].as_str() == Some("end_turn")
        }
        "vscode" => super::copilot::turn_ended(line),
        _ => false,
    }
}

/// Assistant text with no tool call — the turn is winding down.
pub fn turn_closing(source: &str, line: &Value) -> bool {
    match source {
        "cursor" => {
            line["role"].as_str() == Some("assistant")
                && !content_has_tool(&line["message"]["content"])
        }
        "claude" => {
            if line["type"].as_str() != Some("assistant") {
                return false;
            }
            // Narration in the middle of a tool loop. Claude sets stop_reason
            // to tool_use on the text line, then the tool call arrives as the
            // next line, often many seconds later. Treating the text as the
            // end sealed the prompt and every file the rest of the turn wrote
            // was dropped.
            let stop = line["message"]["stop_reason"]
                .as_str()
                .or_else(|| line["stop_reason"].as_str());
            if stop == Some("tool_use") {
                return false;
            }
            !content_has_tool(&line["message"]["content"])
        }
        // Codex writes "I'll edit…" before FileChange and shell writes.
        // Treating that text as the end sealed the prompt and dropped the edits.
        // `task_complete` is the end (`turn_ended`).
        "codex" => false,
        _ => false,
    }
}

/// File operations the agent reported in this line.
// ponytail: shell-driven changes and Cursor ApplyPatch leave no usable record.
pub fn extract_edits(source: &str, line: &Value) -> Vec<Edit> {
    match source {
        "claude" => super::claude::edits(line),
        "cursor" => super::cursor::edits(line),
        "antigravity" => super::antigravity::edits(line),
        "codex" => super::codex::edits(line),
        "vscode" => super::vscode::edits(line),
        _ => vec![],
    }
}

/// Text that means "OpenPrompt itself wrote this, not the user".
// ponytail: substring match on the first line of each ask.
fn is_generated(t: &str) -> bool {
    // control markers the CLI writes as user turns when a turn is cut short
    if t.starts_with("[Request interrupted by user") {
        return true;
    }
    t.contains(crate::acp::COMMIT_ASK_HEAD)
        || t.contains(crate::enhance::ENHANCE_ASK_HEAD)
        || t.contains(crate::enhance::ROLE_ASK_HEAD)
        // Agent Mode pipeline asks land in the CLI transcript as user turns.
        || t.contains(crate::agents::PLAN_ASK_HEAD)
        || t.contains(crate::agents::SUBTASK_ASK_MARK)
        || t.contains(crate::agents::COORDINATOR_ASK_HEAD)
        || t.contains(crate::agents::CHAT_ASK_MARK)
        || t.contains(crate::a2a::A2A_ASK_HEAD)
        || t.contains(crate::session::SESSION_BUILD_ASK_HEAD)
        || t.contains(crate::session::SESSION_PLAN_ASK_HEAD)
}

/// The user turn a parsed JSONL object carries, before any filtering - the
/// notch needs to see OpenPrompt's own asks to know whose session it is.
pub fn user_turn(source: &str, line: &Value) -> Option<String> {
    let raw = match source {
        "cursor" => super::cursor::prompt(line)?,
        "claude" => super::claude::prompt(line)?,
        "antigravity" => super::antigravity::prompt(line)?,
        "codex" => super::codex::prompt(line)?,
        "vscode" => super::vscode::prompt(line)?,
        _ => return None,
    };
    let t = raw.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Whether a user turn is one of OpenPrompt's own asks rather than the user's.
pub fn is_openprompt_ask(text: &str) -> bool {
    is_generated(text.trim())
}

/// Pull the user-visible prompt out of a parsed JSONL object.
pub fn extract_prompt(source: &str, line: &Value) -> Option<String> {
    let t = user_turn(source, line)?;
    if t.starts_with('/') || is_generated(&t) {
        None
    } else {
        Some(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Every tool surface is recognized.
    #[test]
    fn source_recognized_for_every_surface() {
        let s = |p: &str| source_for(Path::new(p));
        assert_eq!(
            s("/h/.cursor/projects/Users-x-app/agent-transcripts/t.jsonl"),
            Some("cursor")
        );
        assert_eq!(
            s("/h/.cursor/projects/Users-x-app/agent-transcripts/deadbeef/deadbeef.jsonl"),
            Some("cursor")
        );
        assert_eq!(
            s("/h/.claude/projects/-Users-x-app/abc.jsonl"),
            Some("claude")
        );
        // Cowork: the same format inside the sandbox session dir
        assert_eq!(
            s("/h/Library/Application Support/Claude/local-agent-mode-sessions/a/b/local_c/.claude/projects/-outputs/d.jsonl"),
            Some("claude")
        );
        for dir in ["antigravity", "antigravity-cli", "antigravity-ide"] {
            assert_eq!(
                s(&format!(
                    "/h/.gemini/{dir}/brain/uuid/.system_generated/logs/transcript.jsonl"
                )),
                Some("antigravity"),
                "{dir} transcripts must be captured"
            );
            // the _full variant duplicates the same turns - one copy is enough
            assert_eq!(
                s(&format!(
                    "/h/.gemini/{dir}/brain/uuid/.system_generated/logs/transcript_full.jsonl"
                )),
                None
            );
        }
        // Codex: CLI, IDE extension and Desktop share one rollout store
        assert_eq!(
            s("/h/.codex/sessions/2026/08/05/rollout-2026-08-05T10-00-00-abc.jsonl"),
            Some("codex")
        );
        // other files under sessions (state dbs, exports) are not transcripts
        assert_eq!(s("/h/.codex/sessions/2026/08/05/notes.jsonl"), None);
        // VS Code (Copilot Chat and other participants): one store per workspace hash
        assert_eq!(
            s("/h/Library/Application Support/Code/User/workspaceStorage/ab12/chatSessions/s.jsonl"),
            Some("vscode")
        );
        assert_eq!(
            s("/h/.config/Code - Insiders/User/workspaceStorage/ab12/chatSessions/s.jsonl"),
            Some("vscode")
        );
        // the older whole-file .json sessions are not a log we can tail
        assert_eq!(
            s("/h/Library/Application Support/Code/User/workspaceStorage/ab12/chatSessions/s.json"),
            None
        );
        // sub-transcripts and non-jsonl never match
        assert_eq!(s("/h/.claude/projects/x/subagents/a.jsonl"), None);
        assert_eq!(s("/h/.claude/projects/x/notes.txt"), None);
    }

    /// Codex logs the user turn twice; only the `event_msg` copy is kept.
    #[test]
    fn codex_prompts_extracted_once() {
        let event = |msg: &str| {
            serde_json::json!({
                "timestamp": "2026-08-05T10:00:01.000Z",
                "type": "event_msg",
                "payload": { "type": "user_message", "message": msg }
            })
        };
        assert_eq!(
            extract_prompt("codex", &event("fix the login bug")).unwrap(),
            "fix the login bug"
        );
        assert!(extract_prompt(
            "codex",
            &event("<environment_context>\ncwd: /w</environment_context>")
        )
        .is_none());
        assert!(extract_prompt(
            "codex",
            &event("<user_instructions>be terse</user_instructions>")
        )
        .is_none());
        // the response_item duplicate of the same turn is ignored
        let dup = serde_json::json!({
            "type": "response_item",
            "payload": { "type": "message", "role": "user",
                         "content": [{ "type": "input_text", "text": "fix the login bug" }] }
        });
        assert!(extract_prompt("codex", &dup).is_none());
        // Codex Desktop / IDE: typed text is item_completed UserMessage, not user_message
        let desktop = serde_json::json!({
            "type": "event_msg",
            "payload": {
                "type": "item_completed",
                "item": {
                    "type": "UserMessage",
                    "content": [{ "type": "text", "text": "hello\n" }]
                }
            }
        });
        assert_eq!(extract_prompt("codex", &desktop).as_deref(), Some("hello"));
        assert!(extract_prompt(
            "codex",
            &serde_json::json!({
                "type": "event_msg",
                "payload": {
                    "type": "item_completed",
                    "item": {
                        "type": "UserMessage",
                        "content": [{
                            "type": "text",
                            "text": "<environment_context>\ncwd: /w</environment_context>"
                        }]
                    }
                }
            })
        )
        .is_none());
    }

    /// Codex `patch_apply_end` carries a typed change per file.
    #[test]
    fn codex_patch_edits_extracted() {
        let line = serde_json::json!({
            "type": "event_msg",
            "payload": {
                "type": "patch_apply_end",
                "success": true,
                "changes": {
                    "/w/a.ts": { "add": { "content": "export {}" } },
                    "/w/b.rs": { "update": { "unified_diff": "@@ -1 +1 @@\n-x\n+y", "move_path": null } },
                    "/w/c.md": { "delete": { "content": "old body" } }
                }
            }
        });
        let e = extract_edits("codex", &line);
        assert_eq!(e.len(), 3);
        let by_path = |p: &str| e.iter().find(|x| x.path == p).unwrap();
        assert!(matches!(&by_path("/w/a.ts").change, Change::Write(c) if c == "export {}"));
        let Change::Replace { old, new, .. } = &by_path("/w/b.rs").change else {
            panic!("update hunk should be a Replace");
        };
        assert_eq!(old, "x");
        assert_eq!(new, "y");
        assert!(matches!(by_path("/w/c.md").change, Change::Delete));
        assert_eq!(by_path("/w/c.md").before.as_deref(), Some("old body"));

        // a failed patch changed nothing on disk
        let failed = serde_json::json!({
            "type": "event_msg",
            "payload": { "type": "patch_apply_end", "success": false,
                         "changes": { "/w/a.ts": { "add": { "content": "x" } } } }
        });
        assert!(extract_edits("codex", &failed).is_empty());
    }

    /// Codex Desktop logs the edit as `item_completed` / `FileChange`, not `patch_apply_end`.
    #[test]
    fn codex_desktop_file_change_extracted() {
        let line = serde_json::json!({
            "type": "event_msg",
            "payload": {
                "type": "item_completed",
                "item": {
                    "type": "FileChange",
                    "changes": {
                        "/w/server.js": {
                            "type": "update",
                            "unified_diff": "@@ -1 +1 @@\n-console.log(\"Hello from VS\");\n\\ No newline at end of file\n+console.log(\"Server is ready!\");\n",
                            "move_path": null
                        },
                        "/w/index.html": { "type": "add", "content": "<h1>Hi</h1>\n" },
                        "C:\\w\\gone.js": { "type": "delete", "content": "old" }
                    }
                }
            }
        });
        let e = extract_edits("codex", &line);
        assert_eq!(e.len(), 3);
        let by_path = |p: &str| e.iter().find(|x| x.path == p).unwrap();
        let Change::Replace { old, new, .. } = &by_path("/w/server.js").change else {
            panic!("expected Replace");
        };
        assert_eq!(old, "console.log(\"Hello from VS\");");
        assert_eq!(new, "console.log(\"Server is ready!\");");
        assert!(
            matches!(&by_path("/w/index.html").change, Change::Write(c) if c == "<h1>Hi</h1>\n")
        );
        assert!(matches!(by_path("C:\\w\\gone.js").change, Change::Delete));
        assert_eq!(by_path("C:\\w\\gone.js").before.as_deref(), Some("old"));
        // a user message is not a file change
        let user = serde_json::json!({
            "type": "event_msg",
            "payload": { "type": "item_completed", "item": { "type": "UserMessage", "content": [] } }
        });
        assert!(extract_edits("codex", &user).is_empty());
    }

    /// Codex workspace lives on the rollout's first `session_meta.cwd` line.
    #[test]
    fn codex_folder_read_from_session_meta() {
        let dir = std::env::temp_dir().join(format!("codex-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("rollout-2026-08-05T10-00-00-abc.jsonl");
        std::fs::write(
            &p,
            "{\"timestamp\":\"t\",\"type\":\"session_meta\",\"payload\":{\"id\":\"abc\",\"cwd\":\"/w/real-project\"}}\n\
             {\"timestamp\":\"t\",\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"hi\"}}\n",
        )
        .unwrap();
        let line = serde_json::json!({
            "type": "event_msg", "payload": { "type": "user_message", "message": "hi" }
        });
        assert_eq!(
            extract_folder("codex", &p, &line).as_deref(),
            Some("/w/real-project")
        );
        // a file that doesn't open with session_meta proves nothing
        std::fs::write(&p, "{\"type\":\"event_msg\",\"payload\":{}}\n").unwrap();
        assert_eq!(extract_folder("codex", &p, &line), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cowork `cwd` is a sandbox, not a workspace.
    #[test]
    fn cowork_sandbox_cwd_is_not_a_folder() {
        let line = |cwd: &str| serde_json::json!({ "type": "user", "cwd": cwd });
        let p = Path::new("/h/.claude/projects/x/a.jsonl");
        assert_eq!(
            extract_folder("claude", p, &line("/w/real-project")).as_deref(),
            Some("/w/real-project")
        );
        assert_eq!(
            extract_folder(
                "claude",
                p,
                &line("/h/Library/Application Support/Claude/local-agent-mode-sessions/a/b/local_c/outputs")
            ),
            None
        );
    }

    /// Cursor "select element" attachments are stripped from the prompt.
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

        // Cursor's own follow-up, and a context dump with no text box, are not prompts.
        let follow_up = serde_json::json!({
            "role": "user",
            "message": { "content": [{ "type": "text", "text":
                "<user_query>Briefly inform the user about the task result and perform any follow-up actions (if needed).</user_query>"
            }] }
        });
        assert!(extract_prompt("cursor", &follow_up).is_none());
        let catalog = serde_json::json!({
            "role": "user",
            "message": { "content": [{ "type": "text", "text":
                "<available_subagent_types>\n- explore\n</available_subagent_types>"
            }] }
        });
        assert!(extract_prompt("cursor", &catalog).is_none());
    }

    fn as_write(c: &Change) -> &str {
        match c {
            Change::Write(s) => s,
            _ => panic!("not a Write"),
        }
    }

    /// Claude Edit reports the replacement; Write reports the whole file.
    #[test]
    fn claude_tool_edits_extracted() {
        let edit: Value = serde_json::from_str(
            r#"{"toolUseResult":{"filePath":"/w/a.md","oldString":"name 02",
            "newString":"name 05","originalFile":"name 02 and name 02",
            "structuredPatch":[],"userModified":false,"replaceAll":false}}"#,
        )
        .unwrap();
        let e = extract_edits("claude", &edit);
        assert_eq!(e[0].path, "/w/a.md");
        assert_eq!(e[0].before.as_deref(), Some("name 02 and name 02"));
        assert!(matches!(&e[0].change, Change::Replace { old, new, all }
                if old == "name 02" && new == "name 05" && !all));

        let write: Value = serde_json::from_str(
            r#"{"toolUseResult":{"type":"create","filePath":"/w/b.ts",
            "content":"export {}","structuredPatch":[],"originalFile":null,
            "userModified":false}}"#,
        )
        .unwrap();
        let e = extract_edits("claude", &write);
        assert_eq!(as_write(&e[0].change), "export {}");
        assert_eq!(e[0].before, None); // created

        // a Read result nests filePath under "file" - not a change
        let read: Value = serde_json::from_str(
            r#"{"toolUseResult":{"type":"text","file":{"filePath":"/w/a.md",
            "content":"x","numLines":1}}}"#,
        )
        .unwrap();
        assert!(extract_edits("claude", &read).is_empty());
        assert!(extract_edits("cursor", &edit).is_empty());
    }

    /// Cursor logs the tool call, never the file's prior content.
    #[test]
    fn cursor_tool_edits_extracted() {
        let line: Value = serde_json::from_str(
            r#"{"role":"assistant","message":{"content":[
            {"type":"text","text":"doing it"},
            {"type":"tool_use","name":"Read","input":{"path":"/w/r.ts"}},
            {"type":"tool_use","name":"Write","input":{"path":"/w/a.ts","contents":"x"}},
            {"type":"tool_use","name":"StrReplace","input":{"path":"/w/b.rs",
                "old_string":"foo","new_string":"bar"}},
            {"type":"tool_use","name":"Delete","input":{"path":"/w/c.md"}},
            {"type":"tool_use","name":"ApplyPatch","input":"raw patch text"}]}}"#,
        )
        .unwrap();
        let e = extract_edits("cursor", &line);
        assert_eq!(e.len(), 3); // Read and ApplyPatch carry nothing usable
        assert_eq!(as_write(&e[0].change), "x");
        assert!(e.iter().all(|x| x.before.is_none()));
        assert!(matches!(&e[1].change, Change::Replace { old, .. } if old == "foo"));
        assert!(matches!(e[2].change, Change::Delete));
        assert_eq!(e[2].path, "/w/c.md");
    }

    /// Antigravity CODE_ACTION step names the file in prose.
    #[test]
    fn antigravity_code_action_extracted() {
        let prose = "Created At: 2026-07-27T23:54:26+05:30\nThe following changes were made \
             by the replace_file_content tool to: /w/data/index.ts. If relevant, proactively \
             run terminal commands to execute this code for the USER.\n";
        let diff = "[diff_block_start]\n@@ -32,7 +32,7 @@\n-old line\n+new line\n\
             [diff_block_end]\n";
        let line = serde_json::json!({
            "step_index": 41, "source": "MODEL", "type": "CODE_ACTION", "status": "DONE",
            "content": format!("{prose}{diff}")
        });
        let e = extract_edits("antigravity", &line);
        assert_eq!(e[0].path, "/w/data/index.ts");
        // Treat the hunk as a substitution so pre-edit content can be reversed from disk.
        let Change::Replace { old, new, .. } = &e[0].change else {
            panic!("expected a Replace, got Touch");
        };
        assert_eq!(old, "old line");
        assert_eq!(new, "new line");

        // current transcripts use GENERIC for the same prose and diff block
        let generic = serde_json::json!({
            "type": "GENERIC", "status": "DONE",
            "content": format!("{prose}{diff}")
        });
        let g = extract_edits("antigravity", &generic);
        assert_eq!(g[0].path, "/w/data/index.ts");
        assert!(matches!(&g[0].change, Change::Replace { old, .. } if old == "old line"));

        // still streaming: no diff block yet → the file may not be written
        let pending = serde_json::json!({ "type": "CODE_ACTION", "content": prose });
        assert!(extract_edits("antigravity", &pending).is_empty());
        let generic_read = serde_json::json!({
            "type": "GENERIC", "content": "File Path: `file:///w/a.ts`"
        });
        assert!(extract_edits("antigravity", &generic_read).is_empty());
        // other step types carry no file change
        let other = serde_json::json!({ "type": "VIEW_FILE", "content": "File Path: /w/a.ts" });
        assert!(extract_edits("antigravity", &other).is_empty());
    }

    /// Claude Code scaffolding in the transcript is not a user prompt.
    #[test]
    fn claude_harness_turns_ignored() {
        let user_turn = |body: &str, meta: bool| {
            let mut v = serde_json::json!({
                "type": "user", "userType": "external",
                "message": { "content": body }
            });
            if meta {
                v["isMeta"] = serde_json::json!(true);
            }
            v
        };
        // a slash command: the echoed invocation, then its printed output
        assert!(extract_prompt(
            "claude",
            &user_turn(
                "<command-name>/goal</command-name>\n  <command-args>ship it</command-args>",
                false
            )
        )
        .is_none());
        assert!(extract_prompt(
            "claude",
            &user_turn(
                "<local-command-stdout>Goal set: ship it</local-command-stdout>",
                false
            )
        )
        .is_none());
        // hook / reminder injections carry isMeta
        assert!(extract_prompt(
            "claude",
            &user_turn(
                "A session-scoped Stop hook is now active with condition: \"ship it\"",
                true
            )
        )
        .is_none());
        // …and a real prompt still comes through untouched
        assert_eq!(
            extract_prompt("claude", &user_turn("fix the login bug", false)).unwrap(),
            "fix the login bug"
        );
    }

    /// The same line, as each tool's transcript records a user turn.
    fn user_turn_in(source: &str, body: &str) -> Value {
        match source {
            "claude" => serde_json::json!({
                "type": "user", "message": { "content": body }
            }),
            "codex" => serde_json::json!({
                "type": "event_msg",
                "payload": { "type": "user_message", "message": body }
            }),
            "cursor" => serde_json::json!({
                "role": "user",
                "message": { "content": [
                    { "type": "text", "text": format!("<user_query>\n{body}\n</user_query>") }
                ] }
            }),
            "antigravity" => serde_json::json!({
                "type": "USER_INPUT", "source": "USER_EXPLICIT",
                "content": format!("<USER_REQUEST>\n{body}\n</USER_REQUEST>")
            }),
            // Copilot Chat and other VS Code participants
            "vscode" => serde_json::json!({
                "kind": 2, "k": ["requests"],
                "v": [{ "message": { "text": body } }]
            }),
            other => panic!("no sample for {other}"),
        }
    }

    /// Every ask OpenPrompt sends an agent is dropped, whichever tool logged it,
    /// while the user's own words still come through.
    #[test]
    fn openprompt_asks_ignored_for_every_tool() {
        let asks = [
            format!("{}\n\ndiff --git", crate::acp::COMMIT_ASK_HEAD),
            format!(
                "{} specific.\n\n---\nfix it\n---",
                crate::enhance::ENHANCE_ASK_HEAD
            ),
            format!(
                "{} before it works.\n\n---\nUI\n---",
                crate::enhance::ROLE_ASK_HEAD
            ),
            format!(
                "{} where agents collaborate.\n\nTask: x",
                crate::agents::PLAN_ASK_HEAD
            ),
            format!(
                "You are Codex, {}.\n\n## Overall goal\nx",
                crate::agents::SUBTASK_ASK_MARK
            ),
            format!(
                "{} Each member reported.",
                crate::agents::COORDINATOR_ASK_HEAD
            ),
            format!(
                "You are Claude, {} /r. This message is conversation.\n\n## Message\nhi\n",
                crate::agents::CHAT_ASK_MARK
            ),
            format!(
                "{} \"QA\". Do only the part your role covers.",
                crate::a2a::A2A_ASK_HEAD
            ),
            // Agent Mode session asks (Plan/Build) as session::assemble_prompt builds them
            "You are working in /Users/shan/Documents/GitHub/testrepo. Build mode: you may read, edit, and run commands to complete the request.\n\n## Conversation\n## Message\nhello\n".to_string(),
            "You are working in /tmp/repo. Plan mode: investigate and answer. Do not create, edit, or delete any file. Read-only commands are fine.\n\n## Conversation\n## Message\nhello\n".to_string(),
        ];
        for source in ["claude", "codex", "cursor", "antigravity", "vscode"] {
            for ask in &asks {
                assert!(
                    extract_prompt(source, &user_turn_in(source, ask)).is_none(),
                    "{source} kept: {}",
                    ask.lines().next().unwrap_or("")
                );
            }
            assert_eq!(
                extract_prompt(source, &user_turn_in(source, "hi")).as_deref(),
                Some("hi"),
                "{source} dropped a real prompt"
            );
        }
    }

    /// OpenPrompt's own ACP asks must not be captured as user prompts.
    #[test]
    fn openprompt_generated_turns_ignored() {
        let user_turn = |body: &str| {
            serde_json::json!({
                "type": "user", "userType": "external",
                "message": { "content": body }
            })
        };
        let dropped = |body: &str| extract_prompt("claude", &user_turn(body)).is_none();

        // the commit-message ask, as acp::commit_message assembles it
        assert!(dropped(&format!(
            "{}\n\nRules:\n- First line: imperative summary, under 72 characters.\n\ndiff --git",
            crate::acp::COMMIT_ASK_HEAD
        )));
        // the Enhance ask, both branches of enhance::call_agent
        assert!(dropped(&format!(
            "{} specific, unambiguous.\n\n---\nfix the login bug\n---",
            crate::enhance::ENHANCE_ASK_HEAD
        )));
        assert!(dropped(&format!(
            "{} specific, unambiguous.\n\nProject context:\n---\n# Saved context\n---\n\n\
             Prompt:\n---\nfix the login bug\n---",
            crate::enhance::ENHANCE_ASK_HEAD
        )));
        // Quick Enhance opens with the same head, so it is dropped too
        assert!(dropped(&format!(
            "{} you have no project context, so work from the draft alone.\n\nPrompt:\n---\nhi\n---",
            crate::enhance::ENHANCE_ASK_HEAD
        )));
        // team-agent role enhance - a different head, same "not the user's prompt"
        assert!(dropped(&format!(
            "{} before it works. It describes a standing ROLE.\n\nRole description:\n---\nUI\n---",
            crate::enhance::ROLE_ASK_HEAD
        )));
        // …and still dropped when the CLI prefixes a reminder ahead of our text.
        assert!(dropped(&format!(
            "<system-reminder>be careful</system-reminder>\n{}",
            crate::acp::COMMIT_ASK_HEAD
        )));
        // the Agent Mode pipeline asks, as agents::plan / subtask_prompt build them
        assert!(dropped(&format!(
            "{} where Claude, Codex, Cursor and Antigravity collaborate.\n\nTask: ship it",
            crate::agents::PLAN_ASK_HEAD
        )));
        assert!(dropped(&format!(
            "You are Cursor, {} (Claude, Codex, Cursor, Antigravity).\n\n## Overall goal\nship it",
            crate::agents::SUBTASK_ASK_MARK
        )));
        // the team coordinator's round review, as agents::coordinate builds it
        assert!(dropped(&format!(
            "{} Each member just reported on its round; the reports and the requests they \
             addressed to each other are below.\n\n## Reports",
            crate::agents::COORDINATOR_ASK_HEAD
        )));
        // the Agent Mode chat ask, as agents::chat_prompt builds it
        assert!(dropped(&format!(
            "You are Cursor, {} /tmp/repo. This message is conversation, not a task.\n\n\
             ## Message\nhi\n",
            crate::agents::CHAT_ASK_MARK
        )));
        // Agent Mode session ask that the connected CLI logs as a user turn
        assert!(dropped(
            "You are working in /tmp/repo. Build mode: you may read, edit, and run \
             commands to complete the request.\n\n## Conversation\n## Message\nhello\n"
        ));
        assert!(dropped(
            "You are working in /tmp/repo. Plan mode: investigate and answer. \
             Do not create, edit, or delete any file. Read-only commands are fine.\n\n\
             ## Conversation\n## Message\nhello\n"
        ));
        // transcript control markers, both spellings
        assert!(dropped("[Request interrupted by user]"));
        assert!(dropped("[Request interrupted by user for tool use]"));

        // a real prompt that merely talks *about* committing still comes through
        assert_eq!(
            extract_prompt("claude", &user_turn("write a commit for this and push")).unwrap(),
            "write a commit for this and push"
        );
        // …and a real IDE prompt that mentions the working folder is not our ask
        assert_eq!(
            extract_prompt("claude", &user_turn("You are working in this repo. hello")).unwrap(),
            "You are working in this repo. hello"
        );
    }

    #[test]
    fn turn_end_and_closing_per_source() {
        assert!(turn_ended(
            "cursor",
            &serde_json::json!({ "type": "turn_ended" })
        ));
        assert!(!turn_ended(
            "cursor",
            &serde_json::json!({ "role": "assistant", "message": { "content": [] } })
        ));
        assert!(turn_ended(
            "codex",
            &serde_json::json!({
                "type": "event_msg",
                "payload": { "type": "task_complete" }
            })
        ));
        // The early "I'll edit the files" message is not the end of the turn.
        assert!(!turn_closing(
            "codex",
            &serde_json::json!({
                "type": "event_msg",
                "payload": { "type": "agent_message", "message": "I'll update the files." }
            })
        ));
        assert!(turn_ended(
            "claude",
            &serde_json::json!({ "type": "result" })
        ));
        assert!(turn_closing(
            "cursor",
            &serde_json::json!({
                "role": "assistant",
                "message": { "content": [{ "type": "text", "text": "hi" }] }
            })
        ));
        assert!(!turn_closing(
            "cursor",
            &serde_json::json!({
                "role": "assistant",
                "message": { "content": [{ "type": "tool_use", "name": "Write" }] }
            })
        ));
        assert!(turn_closing(
            "claude",
            &serde_json::json!({
                "type": "assistant",
                "message": { "content": [{ "type": "text", "text": "done" }] }
            })
        ));
        // Text while the model is still calling tools is not the end. The
        // tool call is the next line, and it can be seconds away.
        assert!(!turn_closing(
            "claude",
            &serde_json::json!({
                "type": "assistant",
                "message": {
                    "stop_reason": "tool_use",
                    "content": [{ "type": "text", "text": "This touches all four repos." }]
                }
            })
        ));
    }
}

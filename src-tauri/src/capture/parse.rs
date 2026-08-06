//! Dispatch one JSONL line to the right tool module, plus the shared types
//! and filters every tool goes through. Format knowledge lives per tool in
//! [`super::claude`], [`super::cursor`], [`super::antigravity`],
//! [`super::codex`] — adding a tool means adding a module and one arm to each
//! dispatcher here.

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
    None
}

/// What an agent did to one file. `Replace` is resolved against the tracked
/// baseline in track.rs — Cursor reports only the substitution, not the file.
pub enum Change {
    Write(String),
    Replace {
        old: String,
        new: String,
        all: bool,
    },
    Delete,
    /// "this file just changed" — content is re-read from disk. Antigravity
    /// logs only a truncated diff, which names the file but can't rebuild it.
    Touch,
}

/// One file operation reported in a transcript line. `path` is absolute (as
/// the IDE wrote it); `before` is the pre-edit content when the IDE recorded
/// it (Claude does, Cursor doesn't).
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
/// None → capture falls back to the workspace an earlier edit proved, then to
/// the project's manually set path.
pub fn extract_folder(source: &str, path: &std::path::Path, line: &Value) -> Option<String> {
    match source {
        "claude" => super::claude::folder(line),
        "cursor" => super::cursor::folder(path),
        "codex" => super::codex::folder(path),
        _ => None,
    }
}

/// File operations the agent itself reported in this line — authoritative,
/// unlike the disk diff in track.rs, which only sees the net result later and
/// has to guess which prompt caused it. Sources without such a record return
/// nothing and fall back to the scan.
// ponytail: shell-driven changes (`rm`, `sed`, a build step) and Cursor's
// ApplyPatch leave no usable record — the disk scan still catches those.
pub fn extract_edits(source: &str, line: &Value) -> Vec<Edit> {
    match source {
        "claude" => super::claude::edits(line),
        "cursor" => super::cursor::edits(line),
        "antigravity" => super::antigravity::edits(line),
        "codex" => super::codex::edits(line),
        _ => vec![],
    }
}

/// Text that means "OpenPrompt itself wrote this, not the user".
///
/// Commit-message and Enhance asks go to the Claude CLI over ACP (see acp.rs),
/// the CLI logs them into ~/.claude/projects, and the watcher reads that back —
/// so our own instructions land in the work log and in the generated context
/// file, exactly where the user's real prompts should be.
///
/// Filtering here rather than muting the watcher while a call is in flight: the
/// CLI writes the transcript in its own process on its own schedule, so there
/// is no window to mute that is both wide enough to catch the write and narrow
/// enough not to swallow a prompt the user typed meanwhile.
// ponytail: substring match on the first line of each ask. It costs one scan
// per captured turn and can't drift, because the asks are built from these same
// consts. If a user ever types one of these sentences verbatim we drop it —
// that prompt is indistinguishable from ours, so dropping is the right call.
fn is_generated(t: &str) -> bool {
    // control markers the CLI writes as user turns when a turn is cut short
    if t.starts_with("[Request interrupted by user") {
        return true;
    }
    t.contains(crate::acp::COMMIT_ASK_HEAD)
        || t.contains(crate::enhance::ENHANCE_ASK_HEAD)
        // Agent Mode pipeline asks: the plan ask and every sub-task ask land
        // in the executing CLI's transcript as user turns. The user's actual
        // goal is stored directly (source "agent") when the pipeline starts.
        || t.contains(crate::agents::PLAN_ASK_HEAD)
        || t.contains(crate::agents::SUBTASK_ASK_MARK)
}

/// Pull the user-visible prompt out of a parsed JSONL object.
pub fn extract_prompt(source: &str, line: &Value) -> Option<String> {
    let raw = match source {
        "cursor" => super::cursor::prompt(line)?,
        "claude" => super::claude::prompt(line)?,
        "antigravity" => super::antigravity::prompt(line)?,
        "codex" => super::codex::prompt(line)?,
        _ => return None,
    };
    let t = raw.trim();
    if t.is_empty() || t.starts_with('/') || is_generated(t) {
        None
    } else {
        Some(t.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Every surface of every tool must be recognized: Antigravity keeps a
    /// separate data dir per surface (manager / CLI / IDE), and Claude Cowork
    /// writes a sandboxed ~/.claude/projects inside its own session dir —
    /// exactly the paths that used to fall through and capture nothing.
    #[test]
    fn source_recognized_for_every_surface() {
        let s = |p: &str| source_for(Path::new(p));
        assert_eq!(
            s("/h/.cursor/projects/Users-x-app/agent-transcripts/t.jsonl"),
            Some("cursor")
        );
        assert_eq!(s("/h/.claude/projects/-Users-x-app/abc.jsonl"), Some("claude"));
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
            // the _full variant duplicates the same turns — one copy is enough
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
        // sub-transcripts and non-jsonl never match
        assert_eq!(s("/h/.claude/projects/x/subagents/a.jsonl"), None);
        assert_eq!(s("/h/.claude/projects/x/notes.txt"), None);
    }

    /// Codex logs the user turn twice — as an `event_msg` and again as a
    /// `response_item` — so only the event copy may be captured, and the
    /// texts Codex injects itself (environment, AGENTS.md) must not be.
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
        assert!(extract_prompt("codex", &event("<environment_context>\ncwd: /w</environment_context>")).is_none());
        assert!(extract_prompt("codex", &event("<user_instructions>be terse</user_instructions>")).is_none());
        // the response_item duplicate of the same turn is ignored
        let dup = serde_json::json!({
            "type": "response_item",
            "payload": { "type": "message", "role": "user",
                         "content": [{ "type": "input_text", "text": "fix the login bug" }] }
        });
        assert!(extract_prompt("codex", &dup).is_none());
    }

    /// Codex's `patch_apply_end` carries a typed change per file: `add` has
    /// the new content, `delete` the old, `update` only a unified diff (which
    /// may span hunks) — so update falls back to Touch. Shapes follow
    /// codex-rs's FileChange serialization.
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
        assert!(matches!(by_path("/w/b.rs").change, Change::Touch));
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

    /// The workspace lives on the rollout's first line — `session_meta.cwd` —
    /// and prompt lines carry nothing, so folder() reads it back from disk.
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

    /// Cowork's `cwd` is its own sandbox, not a workspace: it must not become
    /// the prompt's folder, so the edit-proves-the-workspace path applies.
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

    fn as_write(c: &Change) -> &str {
        match c {
            Change::Write(s) => s,
            _ => panic!("not a Write"),
        }
    }

    /// Both shapes are copied from real ~/.claude/projects transcript lines:
    /// Edit reports the replacement, Write reports the whole file.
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

        // a Read result nests filePath under "file" — not a change
        let read: Value = serde_json::from_str(
            r#"{"toolUseResult":{"type":"text","file":{"filePath":"/w/a.md",
            "content":"x","numLines":1}}}"#,
        )
        .unwrap();
        assert!(extract_edits("claude", &read).is_empty());
        assert!(extract_edits("cursor", &edit).is_empty());
    }

    /// Cursor logs the tool *call*, several per assistant message, and never
    /// the file's prior content — shape taken from a real transcript.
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

    /// Antigravity logs a prose CODE_ACTION step; the path sits between
    /// " tool to: " and the sentence that follows. Shape copied from a real
    /// ~/.gemini/antigravity/brain/*/logs/transcript.jsonl line.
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
        // the hunk becomes a substitution, so the pre-edit content can be
        // recovered by reversing it on the file as it is now
        let Change::Replace { old, new, .. } = &e[0].change else {
            panic!("expected a Replace, got Touch");
        };
        assert_eq!(old, "old line");
        assert_eq!(new, "new line");

        // still streaming: no diff block yet → the file may not be written
        let pending = serde_json::json!({ "type": "CODE_ACTION", "content": prose });
        assert!(extract_edits("antigravity", &pending).is_empty());
        // other step types carry no file change
        let other = serde_json::json!({ "type": "VIEW_FILE", "content": "File Path: /w/a.ts" });
        assert!(extract_edits("antigravity", &other).is_empty());
    }

    /// Claude Code writes its own scaffolding into the transcript as `user`
    /// turns. Shapes copied from a real ~/.claude/projects transcript — all
    /// three of these were being stored as if the user had typed them.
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
            &user_turn("<command-name>/goal</command-name>\n  <command-args>ship it</command-args>", false)
        )
        .is_none());
        assert!(extract_prompt(
            "claude",
            &user_turn("<local-command-stdout>Goal set: ship it</local-command-stdout>", false)
        )
        .is_none());
        // hook / reminder injections carry isMeta
        assert!(extract_prompt(
            "claude",
            &user_turn("A session-scoped Stop hook is now active with condition: \"ship it\"", true)
        )
        .is_none());
        // …and a real prompt still comes through untouched
        assert_eq!(
            extract_prompt("claude", &user_turn("fix the login bug", false)).unwrap(),
            "fix the login bug"
        );
    }

    /// OpenPrompt's own asks go to the Claude CLI over ACP, which logs them as
    /// `user` turns we then read back — so the work log and the generated
    /// context file filled up with our instructions instead of the user's
    /// prompts. The heads are the real consts the asks are built from, so this
    /// keeps failing if someone reworks a prompt and forgets the filter.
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
        // the wording-only ask opens with the same head, so it is dropped too
        assert!(dropped(&format!(
            "{} fix ONLY grammar, spelling and awkward phrasing.\n\nPrompt:\n---\nhi\n---",
            crate::enhance::ENHANCE_ASK_HEAD
        )));
        // …and still dropped when the CLI prefixes a reminder part, which
        // text_from_content joins ahead of our text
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
        // transcript control markers, both spellings
        assert!(dropped("[Request interrupted by user]"));
        assert!(dropped("[Request interrupted by user for tool use]"));

        // a real prompt that merely talks *about* committing still comes through
        assert_eq!(
            extract_prompt("claude", &user_turn("write a commit for this and push")).unwrap(),
            "write a commit for this and push"
        );
    }
}

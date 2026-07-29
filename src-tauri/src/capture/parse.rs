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

/// Rebuild both sides of Antigravity's `[diff_block_start] … [diff_block_end]`
/// hunk — ' ' context, '-' removed, '+' added, '\' no-newline marker — so the
/// truncated diff becomes a plain substitution, which the recorder can reverse
/// off the file on disk to recover its pre-edit content.
// ponytail: one hunk only. Reversing several independently would rebuild a
// state the file never had, and a wrong `before` is a wrong revert — so a
// multi-hunk step falls back to Touch (no diff on that one step, exact after).
fn hunk_to_change(content: &str) -> Option<Change> {
    let block = strip_tag(content, "[diff_block_start]", "[diff_block_end]")?;
    let (mut old, mut new) = (Vec::new(), Vec::new());
    let mut hunks = 0;
    for l in block.lines() {
        // the header is "@@ -a,b +c,d @@", so only a line start delimits hunks
        if l.starts_with("@@") {
            hunks += 1;
            if hunks > 1 {
                return None;
            }
            continue;
        }
        if hunks == 0 {
            continue; // preamble before the first hunk
        }
        match l.chars().next() {
            Some('-') => old.push(&l[1..]),
            Some('+') => new.push(&l[1..]),
            Some(' ') => {
                old.push(&l[1..]);
                new.push(&l[1..]);
            }
            _ => {} // "\ No newline at end of file", blank separators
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

/// File operations the agent itself reported in this line — authoritative,
/// unlike the disk diff in track.rs, which only sees the net result later and
/// has to guess which prompt caused it.
///
/// Claude records the outcome in `toolUseResult` (`originalFile` plus either
/// the whole new `content` or the `oldString`/`newString` it replaced);
/// Cursor records the call itself as a `tool_use` part; Antigravity writes a
/// prose CODE_ACTION step naming the file. Sources without such a record
/// return nothing and fall back to the scan.
// ponytail: shell-driven changes (`rm`, `sed`, a build step) and Cursor's
// ApplyPatch leave no usable record — the disk scan still catches those.
pub fn extract_edits(source: &str, line: &Value) -> Vec<Edit> {
    match source {
        "claude" => {
            let r = &line["toolUseResult"];
            // Read results nest their path under "file" — only writes have it
            // at the top level
            let Some(path) = r["filePath"].as_str() else {
                return vec![];
            };
            let change = match r["content"].as_str() {
                Some(c) => Change::Write(c.to_string()),
                None => {
                    let (Some(old), Some(new)) = (r["oldString"].as_str(), r["newString"].as_str())
                    else {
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
        "cursor" => {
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
        "antigravity" => {
            if line["type"].as_str() != Some("CODE_ACTION") {
                return vec![];
            }
            let Some(c) = line["content"].as_str() else {
                return vec![];
            };
            // the diff block is only there once the write completed, and it is
            // truncated to the changed hunks — enough to know *which* file
            // changed, not enough to rebuild it
            if !c.contains("[diff_block_start]") {
                return vec![];
            }
            // "The following changes were made by the <tool> tool to: <path>.
            //  If relevant, proactively run…"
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
        _ => vec![],
    }
}

/// Openers of a Claude Code slash-command turn — the echo of the command and
/// its printed output, neither of which the user typed.
const HARNESS_TAGS: [&str; 2] = ["<command-name>", "<local-command-stdout>"];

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
            // Claude Code injects its own scaffolding as `user` turns: hook and
            // reminder text is flagged `isMeta`, while a slash command lands as
            // an untagged turn wrapped in <command-name>/<local-command-stdout>.
            // None of it is something the user typed, and all of it drowns out
            // the real prompts in search and in the project context.
            if line["isMeta"].as_bool() == Some(true) {
                return None;
            }
            let t = text_from_content(&line["message"]["content"]);
            if t.is_empty() || HARNESS_TAGS.iter().any(|tag| t.trim_start().starts_with(tag)) {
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

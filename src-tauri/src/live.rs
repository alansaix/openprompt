//! Live view of one agent step while it runs: the text as it streams, the
//! tools the agent is using (which files it reads and edits, what it runs),
//! and its to-do list when it keeps one. Published on `agent-stream` so the
//! chat shows the work happening instead of a placeholder until the step ends.
//!
//! The sink is thread-local: every transport call blocks on the thread that
//! runs the step (the pipeline thread, or one member thread of a team), and the
//! ACP / print-mode parsers run there too. `begin` on that thread, then every
//! `text` / `tool` call lands on the right step without threading a handle
//! through the transport.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::store::now_ms;

/// Event the UI listens on; the payload is the whole live snapshot of one step.
pub const EVENT: &str = "agent-stream";

/// Text deltas arrive many times a second; coalesce them to a steady cadence.
const MIN_GAP: Duration = Duration::from_millis(80);

/// A CLI that narrates a long build can produce more text than a chat should
/// hold in flight; keep the tail, the final report replaces it anyway.
const MAX_TEXT: usize = 60_000;
const MAX_TOOLS: usize = 200;

struct Live {
    head: Value,
    text: String,
    tools: Vec<Value>,
    files: Vec<String>,
    todos: Vec<Value>,
    last_emit: Instant,
    dirty: bool,
}

thread_local! {
    static SINK: RefCell<Option<Live>> = const { RefCell::new(None) };
}

/// Start streaming a step. `step` is the sub-task id the UI keys on.
pub fn begin(project_id: &str, task_id: &Value, step: u64, agent: &str) {
    begin_with(json!({
        "projectId": project_id,
        "taskId": task_id,
        "step": step,
        "agent": agent,
    }));
}

/// Same sink, keyed by an Agent Mode session so the chat can overlay live parts.
pub fn begin_session(project_id: &str, session_id: &str, agent: &str) {
    begin_with(json!({
        "projectId": project_id,
        "taskId": 0,
        "sessionId": session_id,
        "step": 1,
        "agent": agent,
    }));
}

/// Point the live view at another CLI without wiping the text already streamed.
pub fn set_agent(agent: &str) {
    with(|l| {
        if l.head["agent"] != agent {
            l.head["agent"] = json!(agent);
            l.dirty = true;
            l.emit(true, false);
        }
    });
}

fn begin_with(head: Value) {
    SINK.with(|s| {
        *s.borrow_mut() = Some(Live {
            head,
            text: String::new(),
            tools: Vec::new(),
            files: Vec::new(),
            todos: Vec::new(),
            last_emit: Instant::now() - MIN_GAP,
            dirty: false,
        });
    });
}

/// The in-flight snapshot, if this thread has a live step. Does not emit.
pub fn snapshot() -> Option<Value> {
    SINK.with(|s| {
        s.borrow().as_ref().map(|l| {
            json!({
                "text": l.text,
                "tools": l.tools,
                "files": l.files,
                "todos": l.todos,
                "agent": l.head["agent"],
                "sessionId": l.head["sessionId"],
            })
        })
    })
}

/// The step is over: one last snapshot flagged `done`, then nothing more.
pub fn end() {
    SINK.with(|s| {
        if let Some(mut live) = s.borrow_mut().take() {
            live.emit(true, true);
        }
    });
}

/// True while a step is streaming on this thread.
#[cfg(test)]
fn active() -> bool {
    SINK.with(|s| s.borrow().is_some())
}

fn with(f: impl FnOnce(&mut Live)) {
    SINK.with(|s| {
        if let Some(live) = s.borrow_mut().as_mut() {
            f(live);
        }
    });
}

/// Append a text delta from the agent.
pub fn text(delta: &str) {
    if delta.is_empty() {
        return;
    }
    with(|l| {
        l.text.push_str(delta);
        if l.text.len() > MAX_TEXT {
            let cut = l.text.len() - MAX_TEXT;
            // keep a char boundary
            let mut at = cut;
            while !l.text.is_char_boundary(at) {
                at += 1;
            }
            l.text = format!("…\n{}", &l.text[at..]);
        }
        l.dirty = true;
        l.emit(false, false);
    });
}

/// Replace the text so far (protocols that upsert the whole message).
pub fn set_text(full: &str) {
    with(|l| {
        if l.text == full {
            return;
        }
        // A shorter upsert is a rewind of deltas we already showed; keep them.
        if !l.text.is_empty() && l.text.starts_with(full) {
            return;
        }
        l.text = full.to_string();
        l.dirty = true;
        l.emit(false, false);
    });
}

/// Record or update one tool use. `kind` is the ACP vocabulary: `read`,
/// `edit`, `delete`, `move`, `search`, `execute`, `think`, `fetch`, `other`.
/// `status`: `running`, `done`, `error`. An edit-like tool with a path adds
/// the file to the step's touched-files list.
pub fn tool(id: &str, kind: &str, title: &str, path: Option<&str>, status: &str) {
    let title = short_title(title);
    let title = title.as_str();
    with(|l| {
        let path = path.map(str::trim).filter(|p| !p.is_empty());
        if matches!(kind, "edit" | "delete" | "move") {
            if let Some(p) = path {
                if !l.files.iter().any(|f| f == p) {
                    l.files.push(p.to_string());
                }
            }
        }
        if let Some(existing) = l.tools.iter_mut().find(|t| t["id"] == id) {
            existing["status"] = json!(status);
            if !title.is_empty() {
                existing["title"] = json!(title);
            }
            if let Some(p) = path {
                existing["path"] = json!(p);
            }
            if kind != "other" {
                existing["kind"] = json!(kind);
            }
        } else {
            if l.tools.len() >= MAX_TOOLS {
                l.tools.remove(0);
            }
            l.tools.push(json!({
                "id": id,
                "kind": kind,
                "title": title,
                "path": path,
                "status": status,
                "at": now_ms(),
            }));
        }
        l.dirty = true;
        // a tool starting or finishing is worth showing now, not on the next tick
        l.emit(true, false);
    });
}

/// Longest tool title kept, in chars.
const MAX_TITLE: usize = 160;

/// A tool title as one short line. Agents title a shell call with the whole
/// command, so a heredoc that writes a file arrived as that file's contents -
/// shown in the chat, and resent with every tool on every emit.
fn short_title(title: &str) -> String {
    let mut lines = title.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next().unwrap_or("");
    let more = lines.next().is_some();
    let mut out: String = first.chars().take(MAX_TITLE).collect();
    if more || first.chars().count() > MAX_TITLE {
        out.push_str(" …");
    }
    out
}

/// The agent's own plan / to-do list, replaced whole each time it changes.
/// Entries: `{ "text": …, "status": "pending" | "running" | "done" }`.
pub fn todos(entries: Vec<Value>) {
    with(|l| {
        l.todos = entries;
        l.dirty = true;
        l.emit(true, false);
    });
}

impl Live {
    fn emit(&mut self, force: bool, done: bool) {
        if !self.dirty && !done {
            return;
        }
        if !force && self.last_emit.elapsed() < MIN_GAP {
            return;
        }
        let mut payload = self.head.clone();
        payload["text"] = json!(self.text);
        payload["tools"] = json!(self.tools);
        payload["files"] = json!(self.files);
        payload["todos"] = json!(self.todos);
        payload["done"] = json!(done);
        payload["at"] = json!(now_ms());
        crate::account::emit(EVENT, payload);
        self.last_emit = Instant::now();
        self.dirty = false;
    }
}

/// Map a tool name the way CLIs spell them to the ACP kind vocabulary.
pub fn kind_of_tool(name: &str) -> &'static str {
    let n = name.to_ascii_lowercase();
    if n.contains("write") || n.contains("edit") || n.contains("apply") || n.contains("patch") {
        "edit"
    } else if n.contains("delete") || n.contains("remove") {
        "delete"
    } else if n.contains("move") || n.contains("rename") {
        "move"
    } else if n.contains("read") || n.contains("cat") || n.contains("open") {
        "read"
    } else if n.contains("grep")
        || n.contains("search")
        || n.contains("glob")
        || n.contains("find")
        || n.contains("ls")
        || n.contains("list")
    {
        "search"
    } else if n.contains("shell")
        || n.contains("bash")
        || n.contains("command")
        || n.contains("exec")
        || n.contains("run")
        || n.contains("terminal")
    {
        "execute"
    } else if n.contains("todo") || n.contains("plan") || n.contains("think") {
        "think"
    } else if n.contains("fetch") || n.contains("web") || n.contains("http") {
        "fetch"
    } else {
        "other"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_titles_are_one_short_line() {
        let heredoc = "cat > src/app.ts <<'EOF'\nexport const a = 1;\nexport const b = 2;\nEOF";
        assert_eq!(short_title(heredoc), "cat > src/app.ts <<'EOF' …");
        assert_eq!(short_title("  Read src/app.ts  "), "Read src/app.ts");
        let long = "x".repeat(400);
        let t = short_title(&long);
        assert_eq!(t.chars().count(), MAX_TITLE + 2);
        assert!(t.ends_with(" …"));
        assert_eq!(short_title(""), "");
        assert_eq!(
            short_title("é".repeat(200).as_str()).chars().count(),
            MAX_TITLE + 2
        );
    }

    #[test]
    fn tool_kinds_from_cli_names() {
        assert_eq!(kind_of_tool("writeToolCall"), "edit");
        assert_eq!(kind_of_tool("editToolCall"), "edit");
        assert_eq!(kind_of_tool("readToolCall"), "read");
        assert_eq!(kind_of_tool("shellToolCall"), "execute");
        assert_eq!(kind_of_tool("run_command"), "execute");
        assert_eq!(kind_of_tool("grepToolCall"), "search");
        assert_eq!(kind_of_tool("lsToolCall"), "search");
        assert_eq!(kind_of_tool("deleteToolCall"), "delete");
        assert_eq!(kind_of_tool("todoToolCall"), "think");
        assert_eq!(kind_of_tool("mystery"), "other");
    }

    #[test]
    fn sink_is_per_thread_and_tracks_files() {
        assert!(!active());
        begin("p", &json!(1), 1, "cursor");
        assert!(active());
        text("hello ");
        text("world");
        tool("t1", "read", "Read src/a.rs", Some("src/a.rs"), "running");
        tool("t1", "other", "", None, "done");
        tool("t2", "edit", "Edit src/b.rs", Some("src/b.rs"), "done");
        SINK.with(|s| {
            let l = s.borrow();
            let l = l.as_ref().unwrap();
            assert_eq!(l.text, "hello world");
            assert_eq!(l.files, vec!["src/b.rs".to_string()]);
            assert_eq!(l.tools.len(), 2);
            assert_eq!(l.tools[0]["status"], "done");
            assert_eq!(l.tools[0]["kind"], "read");
        });
        // another thread sees no sink
        std::thread::spawn(|| assert!(!active())).join().unwrap();
        end();
        assert!(!active());
    }

    #[test]
    fn set_agent_keeps_streamed_text() {
        begin_session("p", "s1", "claude");
        text("hello");
        set_agent("cursor");
        SINK.with(|s| {
            let l = s.borrow();
            let l = l.as_ref().unwrap();
            assert_eq!(l.text, "hello");
            assert_eq!(l.head["agent"], "cursor");
        });
        end();
    }

    #[test]
    fn set_text_does_not_rewind_a_longer_stream() {
        begin_session("p", "s1", "claude");
        text("hello world");
        set_text("hello");
        SINK.with(|s| {
            assert_eq!(s.borrow().as_ref().unwrap().text, "hello world");
        });
        set_text("hello world!");
        SINK.with(|s| {
            assert_eq!(s.borrow().as_ref().unwrap().text, "hello world!");
        });
        end();
    }
}

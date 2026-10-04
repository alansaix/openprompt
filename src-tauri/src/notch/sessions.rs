//! "Is it working?" for the notch: one session per transcript, in four states
//! ordered by what they cost you - attention > running > done > idle.
//!
//! Every tool is read from the transcript lines the capture engine already
//! tails, so this works the same on macOS, Windows and Linux with nothing to
//! install. The state is inferred from the last meaningful line and how long
//! the file has been quiet since:
//!
//! - Claude, Cursor: a user turn or tool call means running; plain assistant
//!   text followed by 2.5 s of quiet means done; a Claude tool call left
//!   unanswered for 20 s is most likely a permission prompt, so it asks for
//!   attention. An interrupted turn is done almost at once.
//! - Codex: its rollout says which step it is on - a tool may run for ten
//!   minutes, thinking for two, and a reply is final after four seconds.
//! - Antigravity, Copilot (VS Code chat): every write means running and 45 s of
//!   quiet means done; Copilot appends its request only once the reply is
//!   complete, so that line is done straight away.
//!
//! Agent Mode runs are reported by the pipeline itself ([`pipeline`]), with
//! the agents each run is using, so a Claude step lights Claude's ring too.
//! Sessions OpenPrompt started through a CLI are recognised by their first
//! ask and left to that run rather than listed twice.
//!
//! With Claude Code hooks installed ([`super::hooks`]), a Claude session
//! follows its hook events instead: a permission prompt or "waiting for your
//! input" notification is `attention`, Stop is `done`. From the first hook
//! event on, the transcript no longer moves that session's state. Cursor runs
//! the hooks in `~/.claude/settings.json` as well, naming its own transcript,
//! so a hook event belongs to whichever tool wrote the transcript it names.
//!
//! `done` stays until a new turn starts, the card showing it has been looked
//! at, the row is dismissed, or a day passes.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use serde_json::Value;

use crate::store::now_ms;

pub const RUNNING: &str = "running";
pub const ATTENTION: &str = "attention";
pub const DONE: &str = "done";
pub const IDLE: &str = "idle";

const QUIET_DONE_MS: u64 = 2_500;
const QUIET_ATTENTION_MS: u64 = 20_000;
/// A user turn with nothing after it for this long is a stopped turn - long
/// enough that thinking hard does not read as finished.
const QUIET_USER_DONE_MS: u64 = 75_000;
const QUIET_INTERRUPTED_MS: u64 = 1_500;
const QUIET_WRITE_DONE_MS: u64 = 45_000;
const CODEX_TOOL_MS: u64 = 10 * 60_000;
const CODEX_THINKING_MS: u64 = 120_000;
const CODEX_REPLY_MS: u64 = 4_000;
/// Running - or waiting on an approval nobody gives - with no line for this
/// long is a crashed or abandoned session.
const RUNNING_STALE_MS: u64 = 30 * 60_000;
/// Hooks freeze transcript guessing only while they are still arriving. A
/// Claude session that got `running` and never `Stop` would otherwise light
/// the Claude ring forever while you work in Cursor.
const HOOK_HOLD_MS: u64 = 90_000;
const IDLE_DROP_MS: u64 = 10 * 60_000;
const DONE_DROP_MS: u64 = 24 * 3_600_000;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    /// Agent id the session belongs to: claude, codex, cursor, antigravity,
    /// copilot or openprompt.
    pub provider: String,
    pub title: String,
    pub state: String,
    /// Start of the current activity, epoch ms.
    pub started: u64,
    /// What it is doing, or what it needs from you.
    pub detail: String,
    /// The user's latest message, shortened.
    pub prompt: String,
    /// The OpenPrompt project the session works in, when its folder is watched.
    pub project_id: Option<String>,
    /// Agent Mode runs: the agents the run is using right now.
    pub agents: Vec<String>,
    #[serde(skip)]
    last_event: u64,
}

/// The last meaningful line of a transcript.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    User,
    Tool,
    Text,
    /// Codex: reasoning, tool output, a new turn - the model is deciding.
    Thinking,
    /// The tool said the turn ended.
    End,
    /// A write that says only "something is happening".
    Write,
}

struct Track {
    session: Session,
    step: Step,
    last_append: u64,
    interrupted: bool,
    /// Started by OpenPrompt itself: its Agent Mode row already covers it.
    ours: bool,
    /// Whether the first user turn has been seen, which decides `ours`.
    judged: bool,
    /// Claude Code hooks report this session; the transcript only adds detail.
    hooked: bool,
}

fn new_track(provider: &str, path: &Path, folder: Option<String>, now: u64, step: Step) -> Track {
    let id = short_id(path);
    let (title, project_id) = title_for(provider, folder.as_deref(), &id);
    Track {
        session: Session {
            id,
            provider: provider.into(),
            title,
            state: IDLE.into(),
            started: now,
            detail: String::new(),
            prompt: String::new(),
            project_id,
            agents: vec![],
            last_event: now,
        },
        step,
        last_append: now,
        interrupted: false,
        ours: false,
        judged: false,
        hooked: false,
    }
}

impl Track {
    /// Note a user turn: whose session this is, and what was asked.
    fn user_turn(&mut self, text: &str) {
        let generated = crate::capture::parse::is_openprompt_ask(text);
        if !self.judged {
            self.judged = true;
            self.ours = generated;
        }
        self.interrupted = text.starts_with("[Request interrupted");
        if !self.interrupted && !generated {
            self.session.prompt = truncate(text, 120);
        }
    }
}

#[derive(Default)]
struct Engine {
    tracks: HashMap<PathBuf, Track>,
    runs: HashMap<String, Session>,
}

static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Engine) -> R) -> R {
    let mut guard = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(Engine::default))
}

/// The agent id a capture source belongs to.
fn provider_of(source: &str) -> &str {
    match source {
        "vscode" => "copilot",
        other => other,
    }
}

fn truncate(s: &str, n: usize) -> String {
    let one_line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= n {
        return one_line;
    }
    let mut out: String = one_line.chars().take(n).collect();
    out.push('…');
    out
}

fn short_id(path: &Path) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    format!("{:08x}", h.finish() as u32)
}

/// "OpenPrompt · 3fa2" for a watched folder, "my-app · 3fa2" for another one.
fn title_for(provider: &str, folder: Option<&str>, id: &str) -> (String, Option<String>) {
    let short: String = id.chars().take(4).collect();
    let Some(folder) = folder.filter(|f| !f.is_empty()) else {
        return (
            format!("{} · {short}", crate::notch::agent_label(provider)),
            None,
        );
    };
    let store = crate::store::read_store();
    if let Some(pid) = crate::store::project_for_folder(&store, folder) {
        let name = store["projects"]
            .as_array()
            .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(pid.as_str())))
            .and_then(|p| p["name"].as_str())
            .unwrap_or("Project")
            .to_string();
        return (format!("{name} · {short}"), Some(pid));
    }
    let base = folder
        .replace('\\', "/")
        .rsplit('/')
        .find(|p| !p.is_empty())
        .unwrap_or("session")
        .to_string();
    (format!("{base} · {short}"), None)
}

/// What one line says about the session, per tool.
fn step_of(source: &str, line: &Value, user: bool) -> Option<Step> {
    match source {
        "claude" => {
            if user {
                return Some(Step::User);
            }
            match line["type"].as_str() {
                Some("assistant") => Some(if has_tool_use(&line["message"]["content"]) {
                    Step::Tool
                } else {
                    Step::Text
                }),
                // tool results come back as user lines - the model is working on them
                Some("user") => Some(Step::Thinking),
                _ => None,
            }
        }
        "cursor" => {
            if line["type"].as_str() == Some("turn_ended") {
                return Some(Step::End);
            }
            if user {
                return Some(Step::User);
            }
            match line["role"].as_str() {
                Some("assistant") => Some(if has_tool_use(&line["message"]["content"]) {
                    Step::Tool
                } else {
                    Step::Text
                }),
                Some("user") | Some("tool") => Some(Step::Thinking),
                _ => None,
            }
        }
        "codex" => codex_step(line),
        // VS Code on the Copilot agent host: an event log written as it works
        "vscode" if line["data"].is_object() => match line["type"].as_str() {
            Some("user.message") => Some(Step::User),
            Some("tool.execution_start") => Some(Step::Tool),
            Some("assistant.message") => Some(Step::Text),
            Some("hook.start") if line["data"]["hookType"] == "agentStop" => Some(Step::End),
            _ => None,
        },
        "vscode" => match line["kind"].as_u64() {
            // a request is appended once its reply has finished
            Some(2) if user => Some(Step::End),
            _ => Some(Step::Write),
        },
        // Antigravity writes each step only when it completes
        "antigravity" => Some(if user { Step::User } else { Step::Write }),
        _ => None,
    }
}

fn has_tool_use(content: &Value) -> bool {
    content.as_array().is_some_and(|parts| {
        parts
            .iter()
            .any(|p| p["type"] == "tool_use" || p["type"] == "tool_call")
    })
}

/// Codex rollout lines: the entry type decides the step; bookkeeping says nothing.
fn codex_step(line: &Value) -> Option<Step> {
    let p = &line["payload"];
    let pt = p["type"].as_str().unwrap_or("");
    match line["type"].as_str().unwrap_or("") {
        "turn_context" => Some(Step::Thinking),
        "response_item" => match pt {
            "function_call" | "local_shell_call" | "custom_tool_call" | "web_search_call" => {
                Some(Step::Tool)
            }
            "function_call_output" | "custom_tool_call_output" | "reasoning" => {
                Some(Step::Thinking)
            }
            "message" => match p["role"].as_str() {
                Some("assistant") => Some(Step::Text),
                Some("user") => Some(Step::Thinking),
                _ => None,
            },
            _ => None,
        },
        "event_msg" => match pt {
            "turn_aborted" | "task_complete" => Some(Step::End),
            "user_message" => Some(Step::User),
            "agent_message" => Some(Step::Text),
            "task_started"
            | "item_started"
            | "exec_command_begin"
            | "agent_reasoning"
            | "agent_reasoning_raw_content" => Some(Step::Thinking),
            _ => None,
        },
        _ => None,
    }
}

/// Read one transcript line. `folder` is only asked for when a session is new.
pub fn observe(source: &str, path: &Path, line: &Value, folder: impl FnOnce() -> Option<String>) {
    if !crate::notch::enabled() {
        return;
    }
    let turn = crate::capture::parse::user_turn(source, line);
    let Some(step) = step_of(source, line, turn.is_some()) else {
        return;
    };
    let now = now_ms();
    let provider = provider_of(source).to_string();
    let changed = with(|e| {
        let track = e
            .tracks
            .entry(path.to_path_buf())
            .or_insert_with(|| new_track(&provider, path, folder(), now, step));
        let before = track.session.clone();
        track.last_append = now;
        track.step = step;
        track.session.last_event = now;
        if let Some(text) = &turn {
            track.user_turn(text);
        }
        if track.hooked {
            return !track.ours && track.session != before;
        }
        let s = &mut track.session;
        match step {
            Step::End => {
                s.state = DONE.into();
                s.detail.clear();
            }
            _ if track.interrupted => {}
            _ => {
                if s.state != RUNNING {
                    s.started = now;
                }
                s.state = RUNNING.into();
                s.detail = match step {
                    Step::Tool => tool_detail(source, line),
                    _ => "Working".into(),
                };
            }
        }
        !track.ours && track.session != before
    });
    if changed {
        crate::notch::broadcast();
    }
}

/// "Running Bash" from the tool call on the line, when it names one.
fn tool_detail(source: &str, line: &Value) -> String {
    let name = match source {
        "codex" => line["payload"]["name"].as_str().map(str::to_string),
        _ => line["message"]["content"].as_array().and_then(|parts| {
            parts
                .iter()
                .find(|p| p["type"] == "tool_use" || p["type"] == "tool_call")
                .and_then(|p| p["name"].as_str())
                .map(str::to_string)
        }),
    };
    name.map(|n| format!("Running {}", truncate(&n, 32)))
        .unwrap_or_else(|| "Working".into())
}

/// The tool a hook event came from: the one whose transcript it names.
///
/// Cursor honours Claude Code's hook settings and runs ours for its own agent,
/// with `transcript_path` under `~/.cursor`. Taken for Claude, every Cursor
/// tool call lit the Claude ring - "Claude working" while you code in Cursor -
/// and, keyed on the same path as the Cursor transcript, hijacked that session
/// too. Cursor rows are then handled like any other Cursor session: replaced
/// by the editor's own composer state when that can be read.
fn hook_provider(transcript_path: &Path) -> String {
    crate::capture::parse::source_for(transcript_path)
        .map(provider_of)
        .unwrap_or("claude")
        .to_string()
}

/// A Claude Code hook event. True when a visible session changed.
pub fn hook(ev: &super::hooks::HookEvent) -> bool {
    let path = if !ev.transcript_path.is_empty() {
        PathBuf::from(&ev.transcript_path)
    } else if !ev.session_id.is_empty() {
        PathBuf::from(format!("claude-session:{}", ev.session_id))
    } else {
        return false;
    };
    let now = now_ms();
    with(|e| {
        if ev.state == "session_end" {
            return e.tracks.remove(&path).is_some_and(|t| !t.ours);
        }
        let folder = (!ev.cwd.is_empty()).then(|| ev.cwd.clone());
        let track = e
            .tracks
            .entry(path.clone())
            .or_insert_with(|| new_track(&hook_provider(&path), &path, folder, now, Step::User));
        // Only Claude Code's own hooks tell the whole story. Cursor runs a
        // subset of them, so its transcript (and composer state) keep deciding
        // when a turn is over; the hook only adds that it is busy right now.
        // An attention event alone is not the whole story either: Windows
        // wires only `Notification`, and the transcript still says when work
        // resumes and ends.
        track.hooked |= track.session.provider == "claude" && ev.state != "attention";
        track.last_append = now;
        let before = track.session.clone();
        track.session.last_event = now;
        if !ev.prompt.is_empty() {
            track.user_turn(&ev.prompt);
        }
        let s = &mut track.session;
        match ev.state.as_str() {
            "session_start" => {
                if s.state != RUNNING {
                    s.state = IDLE.into();
                }
            }
            "running" => {
                if s.state != RUNNING {
                    s.started = now;
                }
                s.state = RUNNING.into();
                // Cursor spells the same event `preToolUse`.
                s.detail =
                    if ev.event.eq_ignore_ascii_case("PreToolUse") && !ev.tool_name.is_empty() {
                        format!("Running {}", truncate(&ev.tool_name, 32))
                    } else {
                        "Working".into()
                    };
            }
            "attention" => {
                s.state = ATTENTION.into();
                s.detail = if ev.message.is_empty() {
                    "Needs your input".into()
                } else {
                    truncate(&ev.message, 120)
                };
            }
            "done" => {
                s.state = DONE.into();
                s.detail.clear();
            }
            _ => {}
        }
        !track.ours && track.session != before
    })
}

/// An Agent Mode run changed phase - the payload the pipeline publishes.
pub fn pipeline(task: &Value) {
    let Some(key) = run_key(task) else {
        return;
    };
    let now = now_ms();
    let phase = task["phase"].as_str().unwrap_or("");
    let project_id = task["projectId"].as_str().map(str::to_string);
    let agents: Vec<String> = task["subtasks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|st| st["status"] == "running")
        .filter_map(|st| st["agent"].as_str())
        .map(|a| a.split(':').next().unwrap_or(a).to_string())
        .collect();
    let step = task["subtasks"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|st| st["status"] == "running")
        .map(|st| {
            let who = st["agent"]
                .as_str()
                .map(|a| crate::notch::agent_label(a.split(':').next().unwrap_or(a)))
                .unwrap_or("Agent");
            format!(
                "{who} · {}",
                truncate(st["title"].as_str().unwrap_or("step"), 40)
            )
        });
    let (state, detail) = match phase {
        "planning" => (RUNNING, "Planning".to_string()),
        "running" => (RUNNING, step.unwrap_or_else(|| "Working".into())),
        "done" => (DONE, String::new()),
        "error" => (
            ATTENTION,
            truncate(task["error"].as_str().unwrap_or("The run failed"), 120),
        ),
        _ => (IDLE, String::new()),
    };
    let changed = with(|e| {
        let project_name = project_id.as_deref().and_then(|pid| {
            crate::store::read_store()["projects"]
                .as_array()?
                .iter()
                .find(|p| p["id"].as_str() == Some(pid))?["name"]
                .as_str()
                .map(str::to_string)
        });
        let title = project_name.unwrap_or_else(|| "Agent Mode".into());
        let started = task["startedAt"].as_u64().unwrap_or(now);
        let next = Session {
            id: key.clone(),
            provider: "openprompt".into(),
            title,
            state: state.into(),
            started,
            detail,
            prompt: truncate(task["goal"].as_str().unwrap_or(""), 120),
            project_id,
            agents,
            last_event: now,
        };
        let changed = e.runs.get(&key).map(|s| (&s.state, &s.detail, &s.agents))
            != Some((&next.state, &next.detail, &next.agents));
        e.runs.insert(key, next);
        changed
    });
    if changed {
        crate::notch::broadcast();
    }
}

fn run_key(task: &Value) -> Option<String> {
    match &task["id"] {
        Value::Number(n) => n.as_i64().map(|id| format!("openprompt-{id}")),
        Value::String(id) if !id.is_empty() => Some(format!("openprompt-{id}")),
        _ => None,
    }
}

/// The state a quiet transcript has settled into, or None to leave it.
fn settle(
    source: &str,
    step: Step,
    interrupted: bool,
    quiet: u64,
) -> Option<(&'static str, &'static str)> {
    if interrupted {
        return (quiet > QUIET_INTERRUPTED_MS).then_some((DONE, ""));
    }
    let done = Some((DONE, ""));
    match source {
        "codex" => match step {
            Step::Tool => (quiet > CODEX_TOOL_MS).then_some((DONE, "")),
            Step::Thinking | Step::User => (quiet > CODEX_THINKING_MS).then_some((DONE, "")),
            Step::Text => (quiet > CODEX_REPLY_MS).then_some((DONE, "")),
            Step::End => done,
            Step::Write => (quiet > QUIET_WRITE_DONE_MS).then_some((DONE, "")),
        },
        "claude" | "cursor" => match step {
            Step::Text => (quiet > QUIET_DONE_MS).then_some((DONE, "")),
            // A Claude tool call with no result is usually a permission prompt.
            Step::Tool if source == "claude" => {
                (quiet > QUIET_ATTENTION_MS).then_some((ATTENTION, "May need your approval"))
            }
            Step::Tool => (quiet > CODEX_TOOL_MS).then_some((DONE, "")),
            Step::User | Step::Thinking => (quiet > QUIET_USER_DONE_MS).then_some((DONE, "")),
            Step::End => done,
            Step::Write => (quiet > QUIET_WRITE_DONE_MS).then_some((DONE, "")),
        },
        _ => match step {
            Step::End => done,
            _ => (quiet > QUIET_WRITE_DONE_MS).then_some((DONE, "")),
        },
    }
}

/// Move quiet sessions along and drop old ones. True when anything changed.
pub fn tick() -> bool {
    let now = now_ms();
    with(|e| {
        let mut changed = false;
        for (path, t) in e.tracks.iter_mut() {
            let s = &mut t.session;
            let quiet = now.saturating_sub(t.last_append);
            if t.hooked {
                // A missed Stop would otherwise leave Claude spinning while you
                // work in another editor. Live hooks keep last_append fresh.
                if (s.state == RUNNING || s.state == ATTENTION) && quiet >= HOOK_HOLD_MS {
                    s.state = DONE.into();
                    s.detail.clear();
                    s.last_event = now;
                    changed |= !t.ours;
                }
            } else if s.state == RUNNING || s.state == ATTENTION {
                let source = crate::capture::parse::source_for(path).unwrap_or("");
                if let Some((state, detail)) = settle(source, t.step, t.interrupted, quiet) {
                    if s.state != state {
                        s.state = state.into();
                        s.detail = detail.into();
                        s.last_event = now;
                        changed |= !t.ours;
                    }
                }
            }
            // A tool call left unanswered read as `attention` for good: a
            // Claude turn killed mid-tool has no later line to settle it.
            if (s.state == RUNNING || s.state == ATTENTION)
                && now.saturating_sub(s.last_event) > RUNNING_STALE_MS
            {
                s.state = IDLE.into();
                s.detail.clear();
                changed |= !t.ours;
            }
        }
        let keep = |s: &Session| {
            !(s.state == IDLE && now.saturating_sub(s.last_event) > IDLE_DROP_MS
                || s.state == DONE && now.saturating_sub(s.last_event) > DONE_DROP_MS)
        };
        let before = e.tracks.len() + e.runs.len();
        e.tracks.retain(|_, t| keep(&t.session));
        e.runs.retain(|_, s| keep(s));
        changed || before != e.tracks.len() + e.runs.len()
    })
}

/// Every visible session, most urgent first, newest first within a state.
pub fn snapshot() -> Vec<Session> {
    let composers = super::cursor_activity::poll();
    let mut out: Vec<Session> = with(|e| {
        e.tracks
            .values()
            .filter(|t| !t.ours)
            .map(|t| t.session.clone())
            .chain(e.runs.values().cloned())
            .filter(|s| s.state != IDLE)
            .collect()
    });
    out = merge_cursor(out, composers);
    out.sort_by(|a, b| {
        rank(&a.state)
            .cmp(&rank(&b.state))
            .then(b.started.cmp(&a.started))
    });
    out
}

/// The editor's composerHeaders row is the live Cursor signal. Jsonl
/// running/attention for Cursor is a guess and lights the wrong ring.
fn merge_cursor(
    mut out: Vec<Session>,
    composers: Option<Vec<super::cursor_activity::CursorRun>>,
) -> Vec<Session> {
    if composers.is_some() {
        out.retain(|s| !(s.provider == "cursor" && (s.state == RUNNING || s.state == ATTENTION)));
    }
    if let Some(runs) = composers {
        out.extend(runs.into_iter().map(|r| Session {
            id: r.id,
            provider: "cursor".into(),
            title: r.name,
            state: r.state.into(),
            started: r.started,
            detail: r.detail,
            prompt: String::new(),
            project_id: None,
            agents: vec![],
            last_event: r.started,
        }));
    }
    out
}

fn rank(state: &str) -> u8 {
    match state {
        ATTENTION => 0,
        RUNNING => 1,
        DONE => 2,
        _ => 3,
    }
}

/// The most urgent state among a provider's sessions, including Agent Mode
/// runs that are using that provider right now.
pub fn state_of(provider: &str, sessions: &[Session]) -> &'static str {
    let mine = sessions.iter().filter(|s| {
        s.provider == provider || (s.state == RUNNING && s.agents.iter().any(|a| a == provider))
    });
    match mine.map(|s| rank(&s.state)).min() {
        Some(0) => ATTENTION,
        Some(1) => RUNNING,
        Some(2) => DONE,
        _ => IDLE,
    }
}

/// Seen-clears-it: the card for this provider was looked at, so its finished
/// sessions are acknowledged. True when anything changed.
pub fn acknowledge(provider: &str) -> bool {
    let now = now_ms();
    with(|e| {
        let mut changed = false;
        let sessions = e
            .tracks
            .values_mut()
            .map(|t| &mut t.session)
            .chain(e.runs.values_mut());
        for s in sessions {
            if s.provider == provider && s.state == DONE {
                s.state = IDLE.into();
                s.last_event = now;
                changed = true;
            }
        }
        changed
    })
}

/// The ✕ on a row.
pub fn dismiss(id: &str) -> bool {
    with(|e| {
        let before = e.tracks.len() + e.runs.len();
        e.tracks.retain(|_, t| t.session.id != id);
        e.runs.remove(id);
        before != e.tracks.len() + e.runs.len()
    })
}

/// Forget everything - the notch was switched off, or monitoring revoked.
pub fn clear() {
    with(|e| {
        e.tracks.clear();
        e.runs.clear();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn claude_lines_map_to_steps() {
        let tool = json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "Bash"}]}});
        let text = json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "done"}]}});
        let result = json!({"type": "user", "message": {"content": [{"type": "tool_result"}]}});
        assert_eq!(step_of("claude", &tool, false), Some(Step::Tool));
        assert_eq!(step_of("claude", &text, false), Some(Step::Text));
        assert_eq!(step_of("claude", &result, false), Some(Step::Thinking));
        assert_eq!(step_of("claude", &text, true), Some(Step::User));
        assert_eq!(step_of("claude", &json!({"type": "summary"}), false), None);
        assert_eq!(tool_detail("claude", &tool), "Running Bash");
        assert_eq!(
            step_of("cursor", &json!({"type": "turn_ended"}), false),
            Some(Step::End)
        );
        assert_eq!(
            step_of(
                "cursor",
                &json!({"role": "assistant", "message": {"content": [{"type": "tool_use", "name": "Read"}]}}),
                false
            ),
            Some(Step::Tool)
        );
    }

    #[test]
    fn codex_rollout_lines_map_to_steps() {
        let line = |kind: &str, pt: &str| json!({"type": kind, "payload": {"type": pt}});
        assert_eq!(
            codex_step(&line("response_item", "function_call")),
            Some(Step::Tool)
        );
        assert_eq!(
            codex_step(&line("response_item", "reasoning")),
            Some(Step::Thinking)
        );
        assert_eq!(
            codex_step(&line("event_msg", "agent_message")),
            Some(Step::Text)
        );
        assert_eq!(
            codex_step(&line("event_msg", "task_complete")),
            Some(Step::End)
        );
        assert_eq!(codex_step(&line("event_msg", "token_count")), None);
        let reply =
            json!({"type": "response_item", "payload": {"type": "message", "role": "assistant"}});
        assert_eq!(codex_step(&reply), Some(Step::Text));
    }

    #[test]
    fn quiet_transcripts_settle_by_what_they_last_said() {
        assert_eq!(settle("claude", Step::Text, false, 1_000), None);
        assert_eq!(settle("claude", Step::Text, false, 3_000), Some((DONE, "")));
        assert_eq!(settle("claude", Step::Tool, false, 10_000), None);
        assert_eq!(
            settle("claude", Step::Tool, false, 25_000).map(|s| s.0),
            Some(ATTENTION)
        );
        // Cursor has no approval prompt to wait on; a long tool is just running.
        assert_eq!(settle("cursor", Step::Tool, false, 25_000), None);
        assert_eq!(settle("claude", Step::User, false, 60_000), None);
        assert_eq!(settle("claude", Step::User, true, 2_000), Some((DONE, "")));
        assert_eq!(settle("codex", Step::Tool, false, 5 * 60_000), None);
        assert_eq!(settle("codex", Step::Text, false, 5_000), Some((DONE, "")));
        assert_eq!(settle("antigravity", Step::Write, false, 30_000), None);
        assert_eq!(
            settle("antigravity", Step::Write, false, 50_000),
            Some((DONE, ""))
        );
        assert_eq!(settle("vscode", Step::End, false, 0), Some((DONE, "")));
    }

    fn session(provider: &str, state: &str, agents: &[&str]) -> Session {
        Session {
            id: format!("{provider}-{state}"),
            provider: provider.into(),
            title: String::new(),
            state: state.into(),
            started: 0,
            detail: String::new(),
            prompt: String::new(),
            project_id: None,
            agents: agents.iter().map(|a| a.to_string()).collect(),
            last_event: 0,
        }
    }

    #[test]
    fn the_most_urgent_session_decides_a_ring() {
        let list = [
            session("claude", DONE, &[]),
            session("claude", ATTENTION, &[]),
        ];
        assert_eq!(state_of("claude", &list), ATTENTION);
        assert_eq!(state_of("codex", &list), IDLE);
        assert_eq!(state_of("claude", &[session("claude", DONE, &[])]), DONE);
    }

    #[test]
    fn an_agent_mode_step_lights_the_agent_it_runs_on() {
        let run = [session("openprompt", RUNNING, &["claude"])];
        assert_eq!(state_of("claude", &run), RUNNING);
        assert_eq!(state_of("openprompt", &run), RUNNING);
        assert_eq!(state_of("codex", &run), IDLE);
    }

    fn hook_event(path: &str, state: &str, event: &str) -> super::super::hooks::HookEvent {
        super::super::hooks::HookEvent {
            state: state.into(),
            event: event.into(),
            session_id: "s".into(),
            transcript_path: path.into(),
            cwd: String::new(),
            prompt: String::new(),
            message: if state == "attention" {
                "Claude needs your permission to use Bash".into()
            } else {
                String::new()
            },
            tool_name: "Bash".into(),
        }
    }

    fn state_at(path: &str) -> (String, String) {
        with(|e| {
            let s = &e.tracks[&PathBuf::from(path)].session;
            (s.state.clone(), s.detail.clone())
        })
    }

    #[test]
    fn hooks_follow_a_permission_prompt_exactly() {
        let path = "/tmp/hooks-test/permission.jsonl";
        assert!(hook(&hook_event(path, "running", "UserPromptSubmit")));
        assert!(hook(&hook_event(path, "running", "PreToolUse")));
        assert_eq!(state_at(path), (RUNNING.into(), "Running Bash".into()));
        assert!(hook(&hook_event(path, "attention", "Notification")));
        assert_eq!(
            state_at(path),
            (
                ATTENTION.into(),
                "Claude needs your permission to use Bash".into()
            )
        );
        // Approved: the tool ran and reported back.
        assert!(hook(&hook_event(path, "running", "PostToolUse")));
        assert_eq!(state_at(path).0, RUNNING);
        assert!(hook(&hook_event(path, "done", "Stop")));
        assert_eq!(state_at(path).0, DONE);
        assert!(hook(&hook_event(path, "session_end", "SessionEnd")));
        assert!(with(|e| !e.tracks.contains_key(&PathBuf::from(path))));
    }

    #[test]
    fn a_hooked_session_is_not_second_guessed_by_its_transcript() {
        let path = "/tmp/hooks-test/long-tool.jsonl";
        hook(&hook_event(path, "running", "PreToolUse"));
        // A tool quiet for a minute would read as a permission prompt without hooks.
        with(|e| {
            let t = e.tracks.get_mut(&PathBuf::from(path)).unwrap();
            t.step = Step::Tool;
            t.last_append = now_ms() - 60_000;
        });
        tick();
        assert_eq!(state_at(path).0, RUNNING);
        dismiss(&state_at_id(path));
    }

    /// Windows wires only `Notification`: the ring turns to waiting on it, and
    /// the transcript still moves the session on afterwards.
    #[test]
    fn an_attention_hook_alone_leaves_the_transcript_in_charge() {
        let path = "/tmp/hooks-test/attention-only.jsonl";
        let mut ev = hook_event(path, "attention", "Notification");
        ev.message = "Claude needs your permission to use Bash".into();
        assert!(hook(&ev));
        assert_eq!(state_at(path).0, ATTENTION);
        let hooked = with(|e| e.tracks[&PathBuf::from(path)].hooked);
        assert!(!hooked, "one Notification must not silence the transcript");
        dismiss(&state_at_id(path));
    }

    /// The reported bug: coding in Cursor lit the Claude ring. Cursor runs the
    /// hooks from `~/.claude/settings.json` for its own agent, so the event
    /// names a Cursor transcript - and that is whose session it is.
    #[test]
    fn a_hook_from_cursor_is_a_cursor_session_not_a_claude_one() {
        let cursor = "/h/.cursor/projects/Users-me-app/agent-transcripts/abc/abc.jsonl";
        let mut ev = hook_event(cursor, "running", "preToolUse");
        ev.tool_name = "Read".into();
        assert!(hook(&ev));
        let (provider, detail, hooked) = with(|e| {
            let t = &e.tracks[&PathBuf::from(cursor)];
            (
                t.session.provider.clone(),
                t.session.detail.clone(),
                t.hooked,
            )
        });
        assert_eq!(provider, "cursor");
        assert_eq!(
            detail, "Running Read",
            "Cursor's camelCase event still names the tool"
        );
        assert!(
            !hooked,
            "Cursor's partial hooks must not freeze its transcript's turn_ended"
        );
        // This test's track only: the engine is shared with the tests running
        // alongside, and their Claude sessions are not this hook's doing.
        let visible = with(|e| {
            e.tracks
                .iter()
                .filter(|(p, t)| !t.ours && p.as_path() == Path::new(cursor))
                .map(|(_, t)| t.session.clone())
                .collect::<Vec<_>>()
        });
        assert_eq!(
            state_of("claude", &visible),
            IDLE,
            "Claude's ring stays dark"
        );
        dismiss(&state_at_id(cursor));

        // A real Claude Code transcript, and a bare session id, are Claude.
        assert_eq!(
            hook_provider(Path::new("/h/.claude/projects/-Users-me-app/s.jsonl")),
            "claude"
        );
        assert_eq!(hook_provider(Path::new("claude-session:abc")), "claude");
    }

    /// A tool call nobody answers must not ask for attention forever.
    #[test]
    fn an_approval_nobody_gives_is_released_after_half_an_hour() {
        // A Claude path: the settle rules go by the transcript's source.
        let path = "/tmp/hooks-test/.claude/projects/-x/abandoned-tool.jsonl";
        // What `observe` leaves behind for a Claude tool call: running, quiet
        // for longer than the approval threshold.
        with(|e| {
            let mut t = new_track("claude", Path::new(path), None, now_ms(), Step::Tool);
            t.session.state = RUNNING.into();
            t.last_append = now_ms() - 25_000;
            e.tracks.insert(PathBuf::from(path), t);
        });
        tick();
        assert_eq!(state_at(path).0, ATTENTION);
        with(|e| {
            let t = e.tracks.get_mut(&PathBuf::from(path)).unwrap();
            t.session.last_event = now_ms() - RUNNING_STALE_MS - 1;
        });
        tick();
        assert!(
            with(|e| e
                .tracks
                .get(&PathBuf::from(path))
                .is_none_or(|t| t.session.state == IDLE)),
            "released, not waiting for good"
        );
        dismiss_path(path);
    }

    fn dismiss_path(path: &str) {
        with(|e| e.tracks.remove(&PathBuf::from(path)));
    }

    #[test]
    fn a_stale_hook_without_stop_is_released() {
        let path = "/tmp/hooks-test/abandoned.jsonl";
        hook(&hook_event(path, "running", "PreToolUse"));
        with(|e| {
            let t = e.tracks.get_mut(&PathBuf::from(path)).unwrap();
            t.last_append = now_ms() - 120_000;
        });
        tick();
        assert_eq!(state_at(path).0, DONE);
        dismiss(&state_at_id(path));
    }

    fn sess(provider: &str, state: &str, id: &str) -> Session {
        Session {
            id: id.into(),
            provider: provider.into(),
            title: id.into(),
            state: state.into(),
            started: 1,
            detail: String::new(),
            prompt: String::new(),
            project_id: None,
            agents: vec![],
            last_event: 1,
        }
    }

    #[test]
    fn composer_headers_replace_guessed_cursor_runs() {
        let jsonl = vec![
            sess("cursor", RUNNING, "jsonl-cursor"),
            sess("claude", RUNNING, "jsonl-claude"),
            sess("cursor", DONE, "jsonl-done"),
        ];
        let composers = Some(vec![super::super::cursor_activity::CursorRun {
            id: "cursor-composer-abc".into(),
            name: "Fix the notch".into(),
            detail: "Working".into(),
            state: RUNNING,
            started: 9,
        }]);
        let out = merge_cursor(jsonl, composers);
        assert!(out
            .iter()
            .any(|s| s.id == "cursor-composer-abc" && s.state == RUNNING));
        assert!(out.iter().any(|s| s.id == "jsonl-claude"));
        assert!(out.iter().any(|s| s.id == "jsonl-done"));
        assert!(out.iter().all(|s| s.id != "jsonl-cursor"));
    }

    #[test]
    fn missing_composer_store_keeps_jsonl_cursor() {
        let out = merge_cursor(vec![sess("cursor", RUNNING, "jsonl-cursor")], None);
        assert!(out.iter().any(|s| s.id == "jsonl-cursor"));
    }

    fn state_at_id(path: &str) -> String {
        with(|e| e.tracks[&PathBuf::from(path)].session.id.clone())
    }

    #[test]
    fn titles_fall_back_to_the_folder_and_then_the_agent() {
        let (t, pid) = title_for("claude", Some("/Users/me/code/my-app"), "3fa2beef");
        assert_eq!((t.as_str(), pid), ("my-app · 3fa2", None));
        assert_eq!(title_for("codex", None, "3fa2beef").0, "Codex · 3fa2");
    }

    /// Agent Mode sessions identify themselves with a string id, not the old
    /// pipeline's integer. That run still has to light the CLI it is using.
    #[test]
    fn a_session_shaped_run_lights_the_cli_on_the_notch() {
        let id = format!("sess-notch-{}", std::process::id());
        let key = format!("openprompt-{id}");
        pipeline(&serde_json::json!({
            "id": id,
            "phase": "running",
            "goal": "add a button",
            "startedAt": 1,
            "subtasks": [{"status": "running", "agent": "claude", "title": "Build"}]
        }));
        let run = with(|e| e.runs.get(&key).cloned());
        let run = run.expect("string-id Agent Mode run should appear on the notch");
        assert_eq!(run.state, RUNNING);
        assert_eq!(run.agents, vec!["claude".to_string()]);
        assert_eq!(state_of("claude", std::slice::from_ref(&run)), RUNNING);
        assert_eq!(state_of("openprompt", std::slice::from_ref(&run)), RUNNING);
        with(|e| {
            e.runs.remove(&key);
        });
    }
}

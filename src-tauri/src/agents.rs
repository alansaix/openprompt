//! Agent Mode pipeline: plan → route → execute → failover → viking context.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde_json::{json, Value};
use tauri::Emitter;

use crate::store::now_ms;

/// Event the UI listens on; every state transition emits the whole task.
const EVENT: &str = "agent-pipeline";

/// Opening words of the planning ask.
pub const PLAN_ASK_HEAD: &str = "You are the planning agent in a multi-agent pipeline";

/// Marker inside every sub-task ask (capture matches this phrase).
pub const SUBTASK_ASK_MARK: &str = "one agent in a collaborative multi-agent pipeline";

/// Sub-task kind → agents in preference order. Hosted `openprompt` is last (failover).
const ROUTES: &[(&str, &[&str])] = &[
    (
        "plan",
        &["claude", "antigravity", "codex", "cursor", "openprompt"],
    ),
    (
        "reasoning",
        &["claude", "antigravity", "codex", "cursor", "openprompt"],
    ),
    (
        "review",
        &["claude", "antigravity", "codex", "cursor", "openprompt"],
    ),
    (
        "code",
        &["cursor", "antigravity", "codex", "claude", "openprompt"],
    ),
    (
        "test",
        &["antigravity", "cursor", "codex", "claude", "openprompt"],
    ),
    (
        "docs",
        &["antigravity", "claude", "codex", "cursor", "openprompt"],
    ),
    (
        "research",
        &["antigravity", "codex", "claude", "cursor", "openprompt"],
    ),
];

fn route(kind: &str) -> &'static [&'static str] {
    ROUTES
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, r)| *r)
        .unwrap_or(&["claude", "codex", "cursor", "antigravity", "openprompt"])
}

    /// Pick Build/Test from the ask. An explicit pick still wins via [`preferred_from`].
fn kind_of(text: &str) -> &'static str {
    let t = text.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if has(&[
        "unit test",
        "write tests",
        "e2e",
        "test coverage",
        "qa ",
        "you test",
        "verify the",
    ]) {
        "test"
    } else if has(&["readme", "documentation", "changelog", "you write docs"]) {
        "docs"
    } else if has(&["code review", "review the", "you review", "audit"]) {
        "review"
    } else if has(&["research", "investigate", "compare options"]) {
        "research"
    } else if has(&["architect", "design the system", "plan how"]) {
        "reasoning"
    } else {
        "code"
    }
}

/// Kind for one named team member: the role name first, then the brief + goal.
fn member_kind(name: &str, role: &str, goal: &str) -> &'static str {
    let n = name.to_ascii_lowercase();
    if n.contains("qa") || n.contains("test") {
        return "test";
    }
    if n.contains("review") {
        return "review";
    }
    if n.contains("doc") {
        return "docs";
    }
    if n.contains("research") {
        return "research";
    }
    kind_of(&format!("{role}\n{goal}"))
}

/// Pipeline settings for the run in flight. They are read per sub-task, so
/// without this a model picked on the Agent page mid-run moved the sub-tasks
/// still to come onto it - metered ones included. A change now steers the next
/// run instead.
// ponytail: the hosted agent's own per-stage model lives on the account, not
// here, so switching that mid-run still lands on this one. Snapshot it too if
// that bites.
static MODE: Mutex<Option<Value>> = Mutex::new(None);

/// Freeze (`Some`) or release (`None`) the settings a run routes by.
fn hold_mode(mode: Option<Value>) {
    *MODE.lock().unwrap_or_else(|e| e.into_inner()) = mode;
}

fn agent_mode() -> Value {
    if let Some(held) = MODE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return held;
    }
    crate::store::read_store()["settings"]["agentMode"].clone()
}

/// Quota failover along the route. Missing key = on, matching today's pipeline.
fn failover_on() -> bool {
    agent_mode()["failover"].as_bool().unwrap_or(true)
}

/// Test sub-tasks. Missing key = on.
fn test_on() -> bool {
    agent_mode()["test"].as_bool().unwrap_or(true)
}

/// The model half of an `agent:model` pick, when it names one.
fn stored_model(raw: &str) -> Option<&str> {
    raw.split_once(':')
        .map(|(_, m)| m.trim())
        .filter(|m| !m.is_empty())
}

/// Agent id stored on the Agent page, which may be `openprompt:claude-sonnet-4-6`.
fn stored_agent_id(raw: &str) -> Option<&str> {
    let id = raw.split_once(':').map(|(a, _)| a).unwrap_or(raw).trim();
    if id.is_empty() {
        None
    } else {
        Some(id)
    }
}

/// Preferred agent for this kind; an explicit Plan/Build/Test pick wins over hosted.
///
/// Planning has its own choice because it is a different job: it reads the repo
/// and decides what the work *is*, where a model good at reasoning may not be
/// the one you want writing the code. Unset means Automatic - the same
/// hosted-first rule Build and Test follow - not "whatever Build is set to".
fn preferred_from(mode: &Value, kind: &str, hosted: bool) -> Option<&'static str> {
    let key = role_key(kind);
    if let Some(raw) = mode[key].as_str().and_then(stored_agent_id) {
        return crate::acp::agent(raw).map(|a| a.id);
    }
    if hosted && mode["preferOpenPrompt"].as_bool().unwrap_or(true) {
        return Some(crate::openprompt_agent::AGENT_ID);
    }
    None
}

fn preferred_agent(kind: &str) -> Option<&'static str> {
    preferred_from(&agent_mode(), kind, crate::openprompt_agent::available())
}

/// Which Agent-page row answers for this sub-task kind.
fn role_key(kind: &str) -> &'static str {
    match kind {
        "test" => "testAgent",
        "plan" => "planAgent",
        _ => "build",
    }
}

/// Whether the user named this stage's agent outright, rather than leaving it to
/// Automatic or to "Prioritize OpenPrompt".
fn pinned_from(mode: &Value, kind: &str) -> bool {
    mode[role_key(kind)]
        .as_str()
        .and_then(stored_agent_id)
        .is_some()
}

/// Cap on one agent's output in the next agent's prompt.
const HANDOFF_CHARS: usize = 4000;

static RUNNING: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);
/// Current (or last finished) task, as the JSON the UI renders.
static TASK: Mutex<Option<Value>> = Mutex::new(None);

// ---- OpenViking store ----

fn viking_session_dir(project_id: &str) -> PathBuf {
    crate::paths::app_data_dir()
        .join("viking")
        .join("user")
        .join("default")
        .join("sessions")
        .join(project_id)
}

pub fn viking_uri(project_id: &str) -> String {
    format!("viking://user/default/sessions/{project_id}/")
}

/// L0 + L1 of the project's session directory - what a prompt can afford.
fn viking_load(project_id: &str) -> String {
    let dir = viking_session_dir(project_id);
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    let abstract_ = read(".abstract.md");
    let overview = read(".overview.md");
    if abstract_.trim().is_empty() && overview.trim().is_empty() {
        return String::new();
    }
    format!("### Abstract (L0)\n{abstract_}\n\n### Overview (L1)\n{overview}")
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("").trim()
}

fn truncate_chars(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let cut: String = s.chars().take(n).collect();
    format!("{cut}\n… (truncated)")
}

/// Persist a finished task: full transcript at L2, then rebuild the L0
/// and L1 summary levels. One file per chat thread, rewritten as turns land.
fn viking_commit(task: &Value) -> Result<String, String> {
    let project_id = task["projectId"].as_str().unwrap_or("unknown");
    let dir = viking_session_dir(project_id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    // L2: everything, one file per thread - the id is stable across follow-ups.
    let ts = task["id"].as_i64().unwrap_or_else(|| now_ms() as i64);
    let mut l2 = format!("# Task {ts}\n");
    for (i, turn) in turns(task).iter().enumerate() {
        l2.push_str(&turn_markdown(turn, i));
    }
    std::fs::write(dir.join(format!("task-{ts}.md")), &l2).map_err(|e| e.to_string())?;
    // What the chat view reads back. The markdown above is what agents read, and
    // parsing it back cannot carry turns, tokens and phases losslessly.
    std::fs::write(dir.join(format!("task-{ts}.json")), task.to_string())
        .map_err(|e| e.to_string())?;
    viking_rebuild_levels(project_id)?;
    Ok(viking_uri(project_id))
}

/// Every turn of a thread, oldest first, each shaped like a standalone task.
fn turns(task: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = task["history"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut current = task.clone();
    if let Some(o) = current.as_object_mut() {
        o.remove("history");
    }
    out.push(current);
    out
}

/// One turn as L2 markdown. Turn 0 keeps the bare `Goal:` line, because
/// [`task_goal`] titles the whole thread from the first one it finds.
fn turn_markdown(task: &Value, i: usize) -> String {
    let goal = task["goal"].as_str().unwrap_or("");
    let mut l2 = if i == 0 {
        format!("\nGoal: {goal}\n")
    } else {
        format!("\n## Turn {}\n\nGoal: {goal}\n", i + 1)
    };
    let pin = task["plannerInputTokens"].as_u64().unwrap_or(0);
    let pout = task["plannerOutputTokens"].as_u64().unwrap_or(0);
    if pin + pout > 0 {
        l2.push_str(&format!("\nPlanner tokens: {pin} in / {pout} out\n"));
    }
    l2.push_str("\n## Sub-tasks\n");
    for st in task["subtasks"].as_array().into_iter().flatten() {
        l2.push_str(&format!(
            "\n### {} - {} ({})\nAgent: {}\n",
            st["id"],
            st["title"].as_str().unwrap_or(""),
            st["status"].as_str().unwrap_or(""),
            st["agent"].as_str().unwrap_or("-"),
        ));
        let tin = st["inputTokens"].as_u64().unwrap_or(0);
        let tout = st["outputTokens"].as_u64().unwrap_or(0);
        if tin + tout > 0 {
            l2.push_str(&format!("Tokens: {tin} in / {tout} out\n"));
        }
        l2.push_str(&format!("\n{}\n", st["output"].as_str().unwrap_or("")));
    }
    l2.push_str("\n## Agent-to-agent messages\n");
    for m in task["messages"].as_array().into_iter().flatten() {
        l2.push_str(&format!(
            "\n[{} → {}] {}\n",
            m["from"].as_str().unwrap_or("-"),
            m["to"].as_str().unwrap_or("-"),
            m["text"].as_str().unwrap_or("")
        ));
    }
    l2
}

/// Every stored task transcript on disk, newest first.
fn viking_task_entries(dir: &PathBuf) -> Result<Vec<(i64, String)>, String> {
    let mut tasks: Vec<(i64, String)> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ts: i64 = name
                .strip_prefix("task-")?
                .strip_suffix(".md")?
                .parse()
                .ok()?;
            Some((ts, std::fs::read_to_string(e.path()).ok()?))
        })
        .collect();
    tasks.sort_by_key(|(ts, _)| -*ts);
    Ok(tasks)
}

fn task_goal(body: &str) -> String {
    body.lines()
        .find_map(|l| l.strip_prefix("Goal: "))
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .unwrap_or("Untitled task")
        .to_string()
}

/// Rebuild L0/L1 from whatever task-*.md files remain.
fn viking_rebuild_levels(project_id: &str) -> Result<(), String> {
    let dir = viking_session_dir(project_id);
    if !dir.exists() {
        return Ok(());
    }
    let tasks = viking_task_entries(&dir)?;
    let l0: String = tasks
        .iter()
        .take(8)
        .map(|(ts, body)| format!("- {ts}: {}\n", truncate_chars(&task_goal(body), 90)))
        .collect();
    std::fs::write(dir.join(".abstract.md"), &l0).map_err(|e| e.to_string())?;
    let l1: String = tasks
        .iter()
        .take(4)
        .map(|(_, body)| truncate_chars(body, 2000) + "\n\n---\n\n")
        .collect();
    std::fs::write(dir.join(".overview.md"), &l1).map_err(|e| e.to_string())?;
    Ok(())
}

/// Saved agent tasks for one project - what the Agent Mode context manager lists.
pub fn list_context_tasks(project_id: &str) -> Vec<Value> {
    let dir = viking_session_dir(project_id);
    if !dir.exists() {
        return vec![];
    }
    viking_task_entries(&dir)
        .unwrap_or_default()
        .into_iter()
        .map(|(ts, body)| {
            json!({
                "id": ts.to_string(),
                "at": ts,
                "goal": task_goal(&body),
            })
        })
        .collect()
}

/// Drop one saved task and rebuild the summary levels from what remains.
pub fn delete_context_task(project_id: &str, task_id: i64) -> Result<(), String> {
    let dir = viking_session_dir(project_id);
    let path = dir.join(format!("task-{task_id}.md"));
    if !path.exists() {
        return Err("That saved task wasn't found.".into());
    }
    std::fs::remove_file(&path).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(dir.join(format!("task-{task_id}.json")));
    viking_rebuild_levels(project_id)?;
    crate::commands::scan::mark_dirty(project_id);
    Ok(())
}

/// Load one saved task transcript for the Agent Mode chat view.
pub fn get_context_task(project_id: &str, task_id: i64) -> Result<Value, String> {
    let dir = viking_session_dir(project_id);
    // Chats saved since threads landed round-trip exactly; older ones are parsed.
    if let Ok(raw) = std::fs::read_to_string(dir.join(format!("task-{task_id}.json"))) {
        if let Ok(task) = serde_json::from_str::<Value>(&raw) {
            return Ok(task);
        }
    }
    let body = std::fs::read_to_string(dir.join(format!("task-{task_id}.md")))
        .map_err(|_| "That saved task wasn't found.".to_string())?;
    Ok(parse_task_transcript(project_id, task_id, &body))
}

/// Reopen a saved chat as the live one, so the next message continues its thread
/// instead of starting a new one.
pub fn resume_chat(project_id: &str, folder: &str, task_id: i64) -> Result<Value, String> {
    if RUNNING.load(Ordering::SeqCst) {
        return Err("A task is running - stop it before opening another chat.".into());
    }
    let mut task = get_context_task(project_id, task_id)?;
    // A chat parsed from old markdown has no folder; a follow-up needs one.
    task["projectId"] = json!(project_id);
    task["folder"] = json!(folder);
    *TASK.lock().unwrap_or_else(|e| e.into_inner()) = Some(task.clone());
    Ok(task)
}

/// `"800 in / 400 out"` from a saved transcript line.
fn parse_in_out(s: &str) -> Option<(u64, u64)> {
    let (ins, outs) = s.split_once(" in / ")?;
    let out = outs.strip_suffix(" out")?;
    Some((ins.trim().parse().ok()?, out.trim().parse().ok()?))
}

/// Parse the L2 markdown written by [`viking_commit`] into a chat-shaped payload.
fn parse_task_transcript(project_id: &str, task_id: i64, body: &str) -> Value {
    let goal = task_goal(body);
    let mut subtasks: Vec<Value> = Vec::new();
    let mut messages: Vec<Value> = Vec::new();
    let mut section = "";
    let mut cur_id: Option<i64> = None;
    let mut cur_title = String::new();
    let mut cur_status = String::new();
    let mut cur_agent = String::new();
    let mut cur_output = String::new();
    let mut cur_in: u64 = 0;
    let mut cur_out: u64 = 0;
    let mut planner_in: u64 = 0;
    let mut planner_out: u64 = 0;

    let flush_subtask = |subs: &mut Vec<Value>,
                         id: &mut Option<i64>,
                         title: &mut String,
                         status: &mut String,
                         agent: &mut String,
                         output: &mut String,
                         input_tokens: &mut u64,
                         output_tokens: &mut u64| {
        let Some(sid) = *id else {
            return;
        };
        subs.push(json!({
            "id": sid,
            "title": title.clone(),
            "instruction": "",
            "status": if status.is_empty() { "done" } else { status.as_str() },
            "agent": if agent.is_empty() { Value::Null } else { json!(agent) },
            "kind": "code",
            "output": output.trim().to_string(),
            "attempts": [],
            "inputTokens": *input_tokens,
            "outputTokens": *output_tokens,
        }));
        *id = None;
        title.clear();
        status.clear();
        agent.clear();
        output.clear();
        *input_tokens = 0;
        *output_tokens = 0;
    };

    for line in body.lines() {
        if let Some(rest) = line.strip_prefix("Planner tokens: ") {
            if let Some((i, o)) = parse_in_out(rest) {
                planner_in = i;
                planner_out = o;
            }
            continue;
        }
        if line == "## Sub-tasks" {
            flush_subtask(
                &mut subtasks,
                &mut cur_id,
                &mut cur_title,
                &mut cur_status,
                &mut cur_agent,
                &mut cur_output,
                &mut cur_in,
                &mut cur_out,
            );
            section = "subtasks";
            continue;
        }
        if line == "## Agent-to-agent messages" {
            flush_subtask(
                &mut subtasks,
                &mut cur_id,
                &mut cur_title,
                &mut cur_status,
                &mut cur_agent,
                &mut cur_output,
                &mut cur_in,
                &mut cur_out,
            );
            section = "messages";
            continue;
        }
        if section == "subtasks" {
            if let Some(rest) = line.strip_prefix("### ") {
                flush_subtask(
                    &mut subtasks,
                    &mut cur_id,
                    &mut cur_title,
                    &mut cur_status,
                    &mut cur_agent,
                    &mut cur_output,
                    &mut cur_in,
                    &mut cur_out,
                );
                // "1 - Title (done)" or "1 - Title (failed)"
                let (head, status) = match rest.rsplit_once(" (") {
                    Some((h, s)) => (h, s.trim_end_matches(')')),
                    None => (rest, "done"),
                };
                let (id_raw, title) = match head.split_once(" - ") {
                    Some((i, t)) => (i.trim(), t.trim()),
                    None => (head.trim(), head.trim()),
                };
                cur_id = id_raw.parse().ok().or(Some(subtasks.len() as i64 + 1));
                cur_title = title.to_string();
                cur_status = status.to_string();
                continue;
            }
            if let Some(agent) = line.strip_prefix("Agent: ") {
                cur_agent = agent.trim().to_string();
                continue;
            }
            if let Some(rest) = line.strip_prefix("Tokens: ") {
                if let Some((i, o)) = parse_in_out(rest) {
                    cur_in = i;
                    cur_out = o;
                }
                continue;
            }
            if cur_id.is_some() {
                if !cur_output.is_empty() {
                    cur_output.push('\n');
                }
                cur_output.push_str(line);
            }
            continue;
        }
        if section == "messages" {
            // "[from → to] text"
            if let Some(rest) = line.strip_prefix('[') {
                if let Some((route, text)) = rest.split_once("] ") {
                    let (from, to) = match route.split_once(" → ") {
                        Some((f, t)) => (f.trim(), t.trim()),
                        None => ("-", "-"),
                    };
                    messages.push(json!({
                        "from": from,
                        "to": to,
                        "kind": "handoff",
                        "text": text,
                        "at": task_id,
                    }));
                }
            }
        }
    }
    flush_subtask(
        &mut subtasks,
        &mut cur_id,
        &mut cur_title,
        &mut cur_status,
        &mut cur_agent,
        &mut cur_output,
        &mut cur_in,
        &mut cur_out,
    );

    let planner = subtasks
        .first()
        .and_then(|s| s["agent"].as_str())
        .map(|s| s.to_string());

    json!({
        "id": task_id,
        "projectId": project_id,
        "goal": goal,
        "phase": "done",
        "startedAt": task_id,
        "finishedAt": task_id,
        "planner": planner,
        "plannerInputTokens": planner_in,
        "plannerOutputTokens": planner_out,
        "folder": "",
        "contextUri": viking_uri(project_id),
        "subtasks": subtasks,
        "messages": messages,
        "error": null,
    })
}

/// The stored task transcripts (L2), newest first, as (viking URI, content)
pub fn viking_task_files(project_id: &str) -> Vec<(String, String)> {
    let dir = viking_session_dir(project_id);
    let mut tasks: Vec<(i64, String, String)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ts: i64 = name
                .strip_prefix("task-")?
                .strip_suffix(".md")?
                .parse()
                .ok()?;
            Some((ts, name, std::fs::read_to_string(e.path()).ok()?))
        })
        .collect();
    tasks.sort_by_key(|(ts, _, _)| -*ts);
    tasks
        .into_iter()
        .take(20)
        .map(|(_, name, body)| (format!("{}{name}", viking_uri(project_id)), body))
        .collect()
}

/// The finished chat a follow-up continues: the live slot, when it still holds
/// this project's folder and nothing is running in it.
// ponytail: in-memory, so quitting the app ends the thread. The transcript is
// still on disk - reopen it and `resume_chat` picks the thread back up.
fn continuing(project_id: &str, folder: &str) -> Option<Value> {
    let task = TASK.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    let live = matches!(task["phase"].as_str(), Some("planning") | Some("running"));
    (!live
        && task["projectId"].as_str() == Some(project_id)
        && task["folder"].as_str() == Some(folder))
    .then_some(task)
}

/// Drop the in-memory conversation; persisted OpenViking context stays.
pub fn new_chat() -> Result<(), String> {
    if RUNNING.load(Ordering::SeqCst) {
        return Err("A task is running - stop it before starting a new chat.".into());
    }
    *TASK.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(())
}

/// Wipe a project's persisted agent context. Returns how many files went.
pub fn clear_context(project_id: &str) -> Result<usize, String> {
    let dir = viking_session_dir(project_id);
    if !dir.exists() {
        return Ok(0);
    }
    let n = std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0);
    std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    crate::commands::scan::mark_dirty(project_id);
    Ok(n)
}

// ---- pipeline state ----

fn publish(app: &tauri::AppHandle, task: &Value) {
    *TASK.lock().unwrap_or_else(|e| e.into_inner()) = Some(task.clone());
    let _ = app.emit(EVENT, task.clone());
}

    /// Agents this machine may start. Disk-only CLIs without a `cli:` grant fail.
fn runnable_agents() -> Vec<&'static str> {
    crate::acp::available_agent_ids()
        .into_iter()
        .filter(|id| crate::acp::is_hosted(id) || crate::permissions::granted(&format!("cli:{id}")))
        .collect()
}

/// Agent Mode view payload: running/last task, roster, and gateway state.
pub fn status(project_id: &str) -> Value {
    let available = runnable_agents();
    let routes: Vec<Value> = ROUTES
        .iter()
        .map(|(k, r)| json!({ "kind": k, "agents": r.to_vec() }))
        .collect();
    let dir = viking_session_dir(project_id);
    let tasks_stored = std::fs::read_dir(&dir)
        .map(|d| {
            d.flatten()
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    n.starts_with("task-") && n.ends_with(".md")
                })
                .count()
        })
        .unwrap_or(0);
    json!({
        "running": RUNNING.load(Ordering::SeqCst),
        "task": TASK.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        "available": available,
        "routes": routes,
            // per-agent plan, windows, activity, cooldown (see crate::gateway)
        "usage": crate::gateway::usage(),
        "contextUri": viking_uri(project_id),
        "contextTasks": tasks_stored,
        "contextItems": list_context_tasks(project_id),
        "contextAbstract": std::fs::read_to_string(dir.join(".abstract.md")).unwrap_or_default(),
    })
}

pub fn cancel() {
    CANCEL.store(true, Ordering::SeqCst);
    // Kill what is in flight; without this Stop only lands at the next sub-task
    // boundary, which can be a 15-minute wait.
    crate::acp::abort_now();
}

/// Start a pipeline for `goal` in `folder`. One at a time; a second task is refused.
pub fn start(
    app: tauri::AppHandle,
    project_id: String,
    folder: String,
    goal: String,
) -> Result<(), String> {
    // Agent Mode needs an authorised named project, not "whatever folder is open".
    if project_id.trim().is_empty() || folder.trim().is_empty() {
        return Err(
            "Choose a project first - Agent Mode works inside one project's folders.".into(),
        );
    }
    crate::permissions::require(
        &crate::permissions::project_key(project_id.trim()),
        "read and change files in this project, and let an agent work on it",
    )?;
    let goal = goal.trim().to_string();
    if goal.is_empty() {
        return Err("Describe the task first.".into());
    }
    if runnable_agents().is_empty() {
        return Err("No agent is connected - connect one in Settings first.".into());
    }
    // Locked projects cannot spend Bedrock allowance.
    if crate::store::is_locked(&crate::store::read_store(), &project_id) {
        return Err(
            "This project is locked - it's over your plan's project limit. Delete a project \
             you're finished with, or upgrade to Pro."
                .into(),
        );
    }
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("An agent task is already running - cancel it first.".into());
    }
    CANCEL.store(false, Ordering::SeqCst);
    crate::acp::clear_abort();
    hold_mode(Some(
        crate::store::read_store()["settings"]["agentMode"].clone(),
    ));
    std::thread::spawn(move || {
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run(&app, &project_id, &folder, &goal);
        }));
        hold_mode(None);
        RUNNING.store(false, Ordering::SeqCst);
        if out.is_err() {
            // The view would otherwise sit on "running" with no way back.
            let mut task = TASK.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(t) = task.as_mut() {
                finish(
                    &app,
                    t.clone(),
                    "error",
                    Some("The run stopped unexpectedly.".into()),
                );
            }
        }
    });
    Ok(())
}

/// Run the pipeline on its own thread; every transition is published.
fn run(app: &tauri::AppHandle, project_id: &str, folder: &str, goal: &str) {
    // Store the goal like any IDE prompt. The row id rides on the task so the
    // chat can show the run's file changes, the way the workspace shows a
    // captured prompt's.
    let mut prompt_id = Value::Null;
    if let Ok(conn) = crate::db::open() {
        // edits already on disk belong to the previous prompt of this folder
        let _ = crate::track::scan(&conn, folder);
        if crate::db::insert(
            &conn,
            project_id,
            goal,
            "agent",
            now_ms(),
            None,
            Some(folder),
        )
        .unwrap_or(false)
        {
            prompt_id = json!(conn.last_insert_rowid().to_string());
            crate::commands::mark_dirty(project_id);
        }
    }
    let available = runnable_agents();
    // Viking L0/L1 plus the project index digest.
    let mut context = viking_load(project_id);
    if let Ok(digest) = crate::context::ide_digest(project_id) {
        if !digest.trim().is_empty() {
            context.push_str("\n\n### Project index digest\n");
            context.push_str(&truncate_chars(&digest, 4000));
        }
    }
    // A follow-up joins the chat already on screen; New chat (or another
    // project) drops it and this becomes turn one of a fresh thread.
    let prior = continuing(project_id, folder);
    let thread_id = prior
        .as_ref()
        .map_or_else(|| json!(now_ms()), |p| p["id"].clone());
    let history = prior.map_or_else(|| json!([]), |p| Value::Array(turns(&p)));
    let mut task = json!({
        "id": thread_id,
        "history": history,
        "projectId": project_id,
        "folder": folder,
        "goal": goal,
        "promptId": prompt_id,
        "phase": "planning",
        "planner": Value::Null,
        "plannerInputTokens": 0,
        "plannerOutputTokens": 0,
        "startedAt": now_ms(),
        "finishedAt": Value::Null,
        "subtasks": [],
        "messages": [],
        "contextUri": viking_uri(project_id),
        "error": Value::Null,
    });
    publish(app, &task);

    // -- @mentions win over planning: the named agents *are* the plan, in parallel --
    let team = mentioned(goal, &team_roster(project_id));
    if !team.is_empty() {
        return run_team(app, task, &team, folder, goal, &context, &available);
    }

    // -- plan --
    let (planner, subtasks, plan_in, plan_out) = match plan(folder, goal, &context, &available) {
        Ok(v) => v,
        Err(e) => return finish(app, task, "error", Some(e)),
    };
    task["planner"] = json!(planner);
    task["plannerInputTokens"] = json!(plan_in);
    task["plannerOutputTokens"] = json!(plan_out);
    // Spread assignments across the healthy roster.
    let cool = crate::gateway::cooling();
    let dead = crate::gateway::exhausted();
    let mut used: Vec<String> = Vec::new();
    let assigned: Vec<Value> = subtasks
        .iter()
        .filter(|st| test_on() || st["kind"].as_str() != Some("test"))
        .enumerate()
        .map(|(i, st)| {
            let kind = st["kind"].as_str().unwrap_or("code");
            let agent = pick_agent(kind, &available, &[], &cool, &dead, &used);
            if let Some(id) = agent {
                used.push(id.to_string());
            }
            json!({
                "id": i + 1,
                "title": st["title"].as_str().unwrap_or("Sub-task"),
                "kind": kind,
                "instruction": st["instruction"].as_str().unwrap_or(goal),
                "agent": agent,
                "status": "pending",
                "output": "",
                "attempts": [],
                "inputTokens": 0,
                "outputTokens": 0,
            })
        })
        .collect();
    task["subtasks"] = Value::Array(assigned);
    push_message(
        &mut task,
        planner,
        "pipeline",
        "plan",
        &format!("Planned {} sub-task(s) for: {goal}", subtasks.len()),
    );
    task["phase"] = json!("running");
    publish(app, &task);

    // -- execute, relaying each result to the next agent --
    let total = task["subtasks"].as_array().map(Vec::len).unwrap_or(0);
    for i in 0..total {
        if CANCEL.load(Ordering::SeqCst) {
            return finish(app, task, "cancelled", None);
        }
        task["subtasks"][i]["status"] = json!("running");
        publish(app, &task);

        match execute(app, &mut task, i, folder, goal, &context, &available) {
            Ok((agent_id, output, input_tokens, output_tokens)) => {
                task["subtasks"][i]["agent"] = json!(agent_id);
                task["subtasks"][i]["status"] = json!("done");
                task["subtasks"][i]["output"] = json!(output);
                task["subtasks"][i]["inputTokens"] = json!(input_tokens);
                task["subtasks"][i]["outputTokens"] = json!(output_tokens);
                let to = next_agent_of(&task, i).unwrap_or("pipeline").to_string();
                let title = task["subtasks"][i]["title"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                push_message(
                    &mut task,
                    agent_id,
                    &to,
                    "handoff",
                    &format!("[{title}] {}", truncate_chars(&output, HANDOFF_CHARS)),
                );
            }
            Err(e) => {
                task["subtasks"][i]["status"] = json!("failed");
                let title = task["subtasks"][i]["title"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                push_message(
                    &mut task,
                    "pipeline",
                    "pipeline",
                    "error",
                    &format!("[{title}] every routed agent failed - {e}"),
                );
            }
        }
        publish(app, &task);
    }

    commit_and_finish(app, task, folder, project_id);
}

/// Shared tail of every run: attribute the edits, persist to viking, finish.
fn commit_and_finish(app: &tauri::AppHandle, mut task: Value, folder: &str, project_id: &str) {
    // Attribute sub-task edits now so the diff is on screen when the run ends.
    if let Ok(conn) = crate::db::open() {
        if crate::track::scan(&conn, folder).unwrap_or(0) > 0 {
            crate::commands::scan::mark_dirty(project_id);
        }
    }

    // Settle the outcome before writing: the saved JSON is read back as a chat,
    // so a transcript that still says "running" would reopen as one.
    let failed = task["subtasks"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|st| st["status"] == "failed");
    task["phase"] = json!(if failed { "error" } else { "done" });
    task["finishedAt"] = json!(now_ms());
    if failed {
        task["error"] = json!("Some sub-tasks failed - see the pipeline log.");
    }

    // -- persist to OpenViking so the next session picks this up --
    match viking_commit(&task) {
        Ok(uri) => {
                // Index the new transcript on the scan loop's next tick.
            crate::commands::scan::mark_dirty(project_id);
            push_message(
                &mut task,
                "pipeline",
                "openviking",
                "context",
                &format!("Context committed to {uri}"),
            )
        }
        Err(e) => push_message(
            &mut task,
            "pipeline",
            "openviking",
            "error",
            &format!("Couldn't persist context: {e}"),
        ),
    }
    publish(app, &task);
}

// ---- @mentions: named team agents running in parallel ----

/// Lock the shared task. A panicking member thread must not wedge the whole run,
/// so a poisoned lock is taken anyway - the JSON is still structurally sound.
fn lock(m: &Mutex<Value>) -> std::sync::MutexGuard<'_, Value> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Team agents defined for this project, newest schema first (see db::team_agents).
fn team_roster(project_id: &str) -> Vec<Value> {
    crate::db::open()
        .map(|c| crate::db::list_team_agents(&c, project_id))
        .unwrap_or_default()
}

/// True when `name` occurs as `@name` in `goal` on token boundaries (case-insensitive).
fn mentions(goal: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let hay = goal.to_lowercase();
    let needle = format!("@{}", name.to_lowercase());
    let bytes = hay.as_bytes();
    let mut from = 0;
    while let Some(rel) = hay[from..].find(&needle) {
        let at = from + rel;
        // `a@Bob` is an address, not a mention; `@Bobby` is not `@Bob`.
        let before_ok = at == 0 || !bytes[at - 1].is_ascii_alphanumeric();
        let end = at + needle.len();
        let after_ok = end >= bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        from = at + 1;
    }
    false
}

/// Team agents `goal` calls out, longest name first so "@Frontend Developer"
/// wins over a separately defined "@Frontend".
fn mentioned(goal: &str, roster: &[Value]) -> Vec<Value> {
    let mut hit: Vec<Value> = roster
        .iter()
        .filter(|a| mentions(goal, a["name"].as_str().unwrap_or("")))
        .cloned()
        .collect();
    hit.sort_by_key(|a| std::cmp::Reverse(a["name"].as_str().unwrap_or("").len()));
    let mut seen: Vec<String> = Vec::new();
    hit.retain(|a| {
        let n = a["name"].as_str().unwrap_or("").to_lowercase();
        // A shorter name fully inside a longer one was the same `@` token.
        let dup = seen.iter().any(|s| s.contains(&n));
        seen.push(n);
        !dup
    });
    hit
}

/// Run every mentioned team agent on `goal` at once. Mentions *are* the plan.
fn run_team(
    app: &tauri::AppHandle,
    mut task: Value,
    team: &[Value],
    folder: &str,
    goal: &str,
    context: &str,
    available: &[&'static str],
) {
    let cool = crate::gateway::cooling();
    let dead = crate::gateway::exhausted();
    let mut used: Vec<String> = Vec::new();
    let subtasks: Vec<Value> = team
        .iter()
        .enumerate()
        .map(|(i, member)| {
            let name = member["name"].as_str().unwrap_or("Agent");
            let role = member["description"].as_str().unwrap_or("");
            let remote = member["url"].as_str().unwrap_or("");
            let kind = member_kind(name, role, goal);
            // The member's own agent, the way an agent definition names its
            // model in front matter. Empty falls back to the pipeline's pick,
            // which is what every member did before they could carry one.
            let own = member["model"].as_str().unwrap_or("").trim();
            let own_agent = stored_agent_id(own).and_then(|raw| crate::acp::agent(raw).map(|a| a.id));
            // A remote A2A agent brings its own machine; only local ones need a CLI.
            let agent = if !remote.is_empty() {
                None
            } else if let Some(id) = own_agent {
                // Named explicitly, so it is not "already used" by another member:
                // that rule spreads automatic picks, it does not override a choice.
                Some(id)
            } else {
                let a = pick_agent(kind, available, &[], &cool, &dead, &used);
                if let Some(id) = a {
                    used.push(id.to_string());
                }
                a
            };
            json!({
                "id": i + 1,
                "title": name,
                "role": role,
                "kind": kind,
                "instruction": goal,
                "agent": agent,
                // Carried onto the sub-task so the run uses this member's model
                // even when failover moves it to a different agent's turn.
                "model": (!own.is_empty()).then(|| own.to_string()),
                "remote": (!remote.is_empty()).then(|| remote.to_string()),
                "status": "pending",
                "output": "",
                "attempts": [],
                "inputTokens": 0,
                "outputTokens": 0,
            })
        })
        .collect();
    let names: Vec<&str> = team.iter().filter_map(|m| m["name"].as_str()).collect();
    // Who each member starts on, so a thread does not re-pick the same first
    // choice every other thread just took.
    let assigned: Vec<Option<String>> = subtasks
        .iter()
        .map(|st| st["agent"].as_str().map(str::to_string))
        .collect();
    let kinds: Vec<String> = subtasks
        .iter()
        .map(|st| st["kind"].as_str().unwrap_or("code").to_string())
        .collect();
    // The model half of each member's own `agent:model`, empty when it named
    // only an agent or nothing at all.
    let member_models: Vec<Option<String>> = subtasks
        .iter()
        .map(|st| {
            st["model"]
                .as_str()
                .and_then(stored_model)
                .map(str::to_string)
        })
        .collect();

    // -- stand the team up as A2A agents ------------------------------------
    let members: Vec<crate::a2a::Member> = team
        .iter()
        .map(|m| crate::a2a::Member {
            name: m["name"].as_str().unwrap_or("Agent").to_string(),
            persona: m["description"].as_str().unwrap_or("").to_string(),
            remote_url: m["url"]
                .as_str()
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .map(str::to_string),
        })
        .collect();
    let base = match crate::a2a::serve(&members) {
        Ok(b) => b,
        Err(e) => return finish(app, task, "error", Some(e)),
    };
    for (i, m) in members.iter().enumerate() {
        if let Some(id) = assigned[i].as_deref() {
            crate::a2a::assign(&m.name, id, folder, member_models[i].as_deref());
        }
    }
    // One A2A contextId for the whole run: every agent's task is filed under it,
    // which is what lets a member read its peers' work back out.
    let context_id = format!("openprompt-task-{}", task["id"].as_i64().unwrap_or(0));

    task["subtasks"] = Value::Array(subtasks);
    task["planner"] = json!("pipeline");
    task["team"] = json!(names);
    task["a2aContextId"] = json!(context_id);
    task["a2aBase"] = json!(base);
    let mut note = format!(
        "{} agent(s) called by name run in parallel over A2A: {}",
        names.len(),
        names.join(", ")
    );
    // Sharing one backend is legal but worth saying - the runs interleave in the
    // same folder and one agent's quota now covers everybody.
    let distinct: std::collections::BTreeSet<&String> = assigned.iter().flatten().collect();
    if distinct.len() < members.iter().filter(|m| m.remote_url.is_none()).count() {
        note.push_str(&format!(
            ". Only {} agent(s) are connected, so some of them share one - connect more in \
             Settings for real fan-out.",
            distinct.len()
        ));
    }
    push_message(&mut task, "pipeline", "pipeline", "plan", &note);
    task["phase"] = json!("running");

    // The board every member reads before it starts: goal, shared project
    // context, and who else is on this task doing what.
    let mut board = String::new();
    for m in team {
        board.push_str(&format!(
            "- {} - {}\n",
            m["name"].as_str().unwrap_or("Agent"),
            m["description"].as_str().unwrap_or("no description"),
        ));
    }

    let total = team.len();
    let shared = std::sync::Arc::new(Mutex::new(task));
    {
        let t = lock(&shared);
        publish(app, &t);
    }
    let handles: Vec<_> = (0..total)
        .map(|i| {
            let app = app.clone();
            let shared = shared.clone();
            let folder = folder.to_string();
            let ask = team_prompt(&team[i], &board, goal, context, total);
            let available: Vec<&'static str> = available.to_vec();
            let cool = cool.clone();
            let dead = dead.clone();
            let mine = assigned[i].clone();
            let my_model = member_models[i].clone();
            let kind = kinds[i].clone();
            let name = members[i].name.clone();
            let url = crate::a2a::card_url(&members[i], &base);
            let remote = members[i].remote_url.is_some();
            let context_id = context_id.clone();
            // The other members' agents: failover steps around them first.
            let theirs: Vec<String> = assigned
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .filter_map(|(_, a)| a.clone())
                .collect();
            std::thread::spawn(move || {
                {
                    let mut t = lock(&shared);
                    t["subtasks"][i]["status"] = json!("running");
                    publish(&app, &t);
                }
                // A remote agent runs on its own machine: one call, no failover.
                if remote {
                    let r = crate::a2a::send(&url, &context_id, &ask);
                    let mut t = lock(&shared);
                    match r {
                        Ok(text) => finish_member(&app, &mut t, i, "remote", &ask, text),
                        Err(e) => fail_member(&app, &mut t, i, &e),
                    }
                    return;
                }
                let mut tried: Vec<String> = Vec::new();
                let mut last_err = String::new();
                    // Assigned agent first, then fail over by kind. A2A identity stays.
                let next = |tried: &[String]| {
                    if tried.is_empty() {
                        if let Some(id) = mine.as_deref().and_then(crate::acp::agent) {
                            return Some(id.id);
                        }
                    }
                    pick_agent(&kind, &available, tried, &cool, &dead, &theirs)
                        .or_else(|| pick_agent(&kind, &available, tried, &cool, &dead, &[]))
                };
                while let Some(id) = next(&tried) {
                    if CANCEL.load(Ordering::SeqCst) {
                        last_err = crate::acp::CANCELLED.into();
                        break;
                    }
                    crate::a2a::assign(&name, id, &folder, my_model.as_deref());
                    {
                        let mut t = lock(&shared);
                        t["subtasks"][i]["agent"] = json!(id);
                        publish(&app, &t);
                    }
                    match crate::a2a::send(&url, &context_id, &ask) {
                        Ok(text) => {
                            crate::gateway::record(id, "ok");
                            let mut t = lock(&shared);
                            finish_member(&app, &mut t, i, id, &ask, text);
                            return;
                        }
                        Err(e) if crate::acp::is_cancel(&e) => {
                            last_err = e;
                            break;
                        }
                        Err(e) => {
                            let limit = crate::acp::is_limit_error(&e);
                            crate::gateway::record(id, if limit { "limit" } else { "error" });
                            tried.push(id.to_string());
                            let mut t = lock(&shared);
                            log_attempt(
                                id,
                                t["subtasks"][i]["title"].as_str().unwrap_or(""),
                                &e,
                            );
                            if let Some(att) = t["subtasks"][i]["attempts"].as_array_mut() {
                                att.push(
                                    json!({ "agent": id, "error": e, "limit": limit, "at": now_ms() }),
                                );
                            }
                            publish(&app, &t);
                            last_err = e;
                        }
                    }
                }
                let mut t = lock(&shared);
                fail_member(&app, &mut t, i, &last_err);
            })
        })
        .collect();
    for h in handles {
        let _ = h.join();
    }
    let task = lock(&shared).clone();

    if CANCEL.load(Ordering::SeqCst) {
        return finish(app, task, "cancelled", None);
    }
    let project_id = task["projectId"].as_str().unwrap_or("").to_string();
    commit_and_finish(app, task, folder, &project_id);
}

/// Write one failed attempt down verbatim. The badge truncates and the task is
/// gone on the next run, so the log is the only place the full text survives.
fn log_attempt(agent: &str, title: &str, err: &str) {
    use std::io::Write;
    let p = crate::paths::app_data_dir().join("openprompt.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
    {
        let _ = writeln!(f, "{} attempt failed [{title}] on {agent}: {err}", now_ms());
    }
}

/// ~4 characters per token, matching the estimate acp falls back to.
fn est_tokens(s: &str) -> u64 {
    s.chars().count().div_ceil(4) as u64
}

/// Record one member's answer and put it on the shared board.
fn finish_member(
    app: &tauri::AppHandle,
    t: &mut Value,
    i: usize,
    agent: &str,
    ask: &str,
    text: String,
) {
    let title = t["subtasks"][i]["title"].as_str().unwrap_or("").to_string();
    t["subtasks"][i]["agent"] = json!(agent);
    t["subtasks"][i]["status"] = json!("done");
    t["subtasks"][i]["output"] = json!(text);
    // A2A returns the reply, not CLI meters — estimate both sides from the text.
    t["subtasks"][i]["inputTokens"] = json!(est_tokens(ask));
    t["subtasks"][i]["outputTokens"] = json!(est_tokens(&text));
    push_message(
        t,
        agent,
        "pipeline",
        "handoff",
        &format!("[{title}] {}", truncate_chars(&text, HANDOFF_CHARS)),
    );
    publish(app, t);
}

fn fail_member(app: &tauri::AppHandle, t: &mut Value, i: usize, err: &str) {
    let title = t["subtasks"][i]["title"].as_str().unwrap_or("").to_string();
    t["subtasks"][i]["status"] = json!("failed");
    if !crate::acp::is_cancel(err) {
        push_message(
            t,
            "pipeline",
            "pipeline",
            "error",
            &format!("[{title}] every routed agent failed - {err}"),
        );
    }
    publish(app, t);
}

/// One member's ask: role, the shared board, project context, then the goal.
fn team_prompt(member: &Value, board: &str, goal: &str, context: &str, total: usize) -> String {
    let name = member["name"].as_str().unwrap_or("Agent");
    let role = member["description"].as_str().unwrap_or("");
    // Brief is already second person — don't wrap it in "Your role:".
    format!(
        "You are {name}, {SUBTASK_ASK_MARK}.\n\n{role}\n\n\
         {total} agent(s) are working on this same goal AT THE SAME TIME as you. Do only the \
         part your role covers, and stay out of the others' files and areas so your work does \
         not collide with theirs. If the goal needs nothing from your role, say so in one line \
         instead of inventing work. Reply with a concrete, self-contained account of what you \
         changed - the other agents read it verbatim afterwards.\n\n\
         ## The team on this task\n{board}\n\
         {}## Goal\n{goal}\n",
        if context.is_empty() {
            String::new()
        } else {
            format!("## Persistent project context (OpenViking)\n{context}\n\n")
        },
    )
}

fn finish(app: &tauri::AppHandle, mut task: Value, phase: &str, error: Option<String>) {
    task["phase"] = json!(phase);
    task["finishedAt"] = json!(now_ms());
    if let Some(e) = error {
        task["error"] = json!(e);
    }
    publish(app, &task);
}

fn push_message(task: &mut Value, from: &str, to: &str, kind: &str, text: &str) {
    if let Some(arr) = task["messages"].as_array_mut() {
        arr.push(json!({ "from": from, "to": to, "kind": kind, "text": text, "at": now_ms() }));
    }
}

/// Who gets the handoff after sub-task `i` - the next pending sub-task's agent.
fn next_agent_of(task: &Value, i: usize) -> Option<&str> {
    task["subtasks"].as_array()?.get(i + 1)?["agent"].as_str()
}

/// Best connected agent for `kind`.
fn pick_agent(
    kind: &str,
    available: &[&str],
    tried: &[String],
    cooling: &[String],
    exhausted: &[String],
    used: &[String],
) -> Option<&'static str> {
    pick_from_route(
        kind,
        available,
        tried,
        cooling,
        exhausted,
        used,
        preferred_agent(kind),
        pinned_from(&agent_mode(), kind),
        failover_on(),
        test_on(),
    )
}

// Every argument is a distinct filter on the same choice; a params struct would
// only move the list somewhere else.
#[allow(clippy::too_many_arguments)]
fn pick_from_route(
    kind: &str,
    available: &[&str],
    tried: &[String],
    cooling: &[String],
    exhausted: &[String],
    used: &[String],
    preferred: Option<&'static str>,
    // `preferred` was named by the user, so it is not rotated past.
    pinned: bool,
    failover: bool,
    tests: bool,
) -> Option<&'static str> {
    if kind == "test" && !tests {
        return None;
    }
    let mut order: Vec<&'static str> = Vec::new();
    if let Some(p) = preferred {
        order.push(p);
    }
    if failover || order.is_empty() {
        for id in route(kind) {
            if !order.contains(id) {
                order.push(*id);
            }
        }
    }
    if !failover {
        order.truncate(1);
    }
    let candidates: Vec<&'static str> = order
        .iter()
        .filter(|id| {
            available.contains(*id)
                && !tried.iter().any(|t| t == **id)
                && !exhausted.iter().any(|e| e == **id)
        })
        .copied()
        .collect();
    let healthy: Vec<&'static str> = candidates
        .iter()
        .copied()
        .filter(|id| !cooling.iter().any(|c| c == *id))
        .collect();
    let pool = if healthy.is_empty() {
        candidates.as_slice()
    } else {
        healthy.as_slice()
    };
    // Spreading sub-tasks across the roster is what Automatic does. An agent the
    // user named for this stage is a choice, not a hint, so it runs every
    // sub-task of that stage instead of being skipped for having run the last.
    if pinned {
        if let Some(p) = preferred.filter(|p| pool.contains(p)) {
            return Some(p);
        }
    }
    pool.iter()
        .find(|id| !used.iter().any(|u| u == **id))
        .or_else(|| pool.first())
        .copied()
}

/// Ask the planning agent to decompose the goal.
fn plan(
    folder: &str,
    goal: &str,
    context: &str,
    available: &[&str],
) -> Result<(&'static str, Vec<Value>, u64, u64), String> {
    let ask = format!(
        "{PLAN_ASK_HEAD} where Claude, Codex, Cursor and \
         Antigravity collaborate on one task.\n\
         First read the repo you are in to establish what is *already implemented* - the \
         context below records what was asked before, not what landed, and a previous task \
         may have been planned, blocked or reverted. If the task says \"next\", \"continue\" \
         or refers to a list (a roadmap, a doc, a checklist), open that list, check each item \
         against the actual code, and plan the first item that is genuinely not done yet. \
         Never re-plan work the code already contains.\n\
         Then break the task into 1-5 minimal, ordered sub-tasks. For each pick the kind that \
         fits best: \"reasoning\" (analysis, design), \"code\" (edits, implementation), \
         {} \"review\" (checking work), \"docs\" (writing prose), \
         \"research\" (looking things up).\n\
         Name the concrete target in each title and instruction (file, function, list item), \
         so the executing agent doesn't have to guess which item you meant.\n\
         Reply with a JSON array only - no prose, no code fences:\n\
         [{{\"title\":\"…\",\"kind\":\"…\",\"instruction\":\"…\"}}]\n\n\
         {}\
         Task: {goal}",
        if test_on() {
            "\"test\" (verification),"
        } else {
            "Do not include test sub-tasks."
        },
        if context.is_empty() {
            String::new()
        } else {
            format!("## Persistent context (OpenViking)\n{context}\n\n")
        }
    );
    let mut tried: Vec<String> = Vec::new();
    let cool = crate::gateway::cooling();
    let dead = crate::gateway::exhausted();
    while let Some(id) = pick_agent("plan", available, &tried, &cool, &dead, &[]) {
        match crate::acp::prompt_agent_plan(id, folder, &ask) {
            Ok(reply) => {
                crate::gateway::record(id, "ok");
                if let Some(list) = parse_plan(&reply.text) {
                    return Ok((id, list, reply.input_tokens, reply.output_tokens));
                }
                // an answer that isn't a plan: run the goal as one sub-task
                return Ok((
                    id,
                    vec![json!({
                        "title": first_line(goal),
                        "kind": kind_of(goal),
                        "instruction": goal,
                    })],
                    reply.input_tokens,
                    reply.output_tokens,
                ));
            }
            Err(e) => {
                let limit = crate::acp::is_limit_error(&e);
                crate::gateway::record(id, if limit { "limit" } else { "error" });
                tried.push(id.to_string());
                if !limit && tried.len() >= available.len() {
                    return Err(format!("Planning failed: {e}"));
                }
            }
        }
    }
    Err("Planning failed: every available agent is out of quota.".into())
}

/// Pull the JSON array from a reply that may be wrapped in prose or fences.
fn parse_plan(reply: &str) -> Option<Vec<Value>> {
    let start = reply.find('[')?;
    let end = reply.rfind(']')?;
    let list: Vec<Value> = serde_json::from_str(&reply[start..=end]).ok()?;
    let list: Vec<Value> = list
        .into_iter()
        .filter(|v| v["instruction"].as_str().or(v["title"].as_str()).is_some())
        .take(5)
        .collect();
    (!list.is_empty()).then_some(list)
}

/// Run sub-task `i`, failing over along its route.
fn execute(
    app: &tauri::AppHandle,
    task: &mut Value,
    i: usize,
    folder: &str,
    goal: &str,
    context: &str,
    available: &[&str],
) -> Result<(&'static str, String, u64, u64), String> {
    let kind = task["subtasks"][i]["kind"]
        .as_str()
        .unwrap_or("code")
        .to_string();
    let mut tried: Vec<String> = Vec::new();
    let mut last_err = String::new();
    // Agents already used this run (spread work; failover ignores this).
    let used = agents_used(task, i);
    let cool = crate::gateway::cooling();
    let dead = crate::gateway::exhausted();
    while let Some(id) = pick_agent(&kind, available, &tried, &cool, &dead, &used) {
        if CANCEL.load(Ordering::SeqCst) {
            return Err("Cancelled".into());
        }
        let ask = subtask_prompt(task, i, id, goal, context);
        task["subtasks"][i]["agent"] = json!(id);
        publish(app, task);
        // Task-sized budget; answer-sized prompt_agent would kill at 120s.
        match crate::acp::prompt_agent_task(id, folder, &ask, &kind) {
            Ok(out) => {
                crate::gateway::record(id, "ok");
                return Ok((id, out.text, out.input_tokens, out.output_tokens));
            }
            Err(e) if crate::acp::is_cancel(&e) => return Err(e),
            Err(e) => {
                let limit = crate::acp::is_limit_error(&e);
                crate::gateway::record(id, if limit { "limit" } else { "error" });
                tried.push(id.to_string());
                let title = task["subtasks"][i]["title"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                log_attempt(id, &title, &e);
                if let Some(att) = task["subtasks"][i]["attempts"].as_array_mut() {
                    att.push(json!({ "agent": id, "error": e, "limit": limit, "at": now_ms() }));
                }
                // failover: ignore `used` so the next healthy agent is free to take over
                if let Some(next) = pick_agent(&kind, available, &tried, &cool, &dead, &[]) {
                    push_message(
                        task,
                        id,
                        next,
                        "failover",
                        &if limit {
                            format!(
                                "[{title}] {id} hit its usage limit - continuing on {next} \
                                 with the full context. Nothing was lost."
                            )
                        } else {
                            format!("[{title}] {id} failed ({e}) - retrying on {next}.")
                        },
                    );
                    publish(app, task);
                }
                last_err = e;
            }
        }
    }
    Err(if last_err.is_empty() {
        "No agent is available for this sub-task.".into()
    } else {
        last_err
    })
}

/// Agents already assigned to earlier sub-tasks (done or still running), used
fn agents_used(task: &Value, skip: usize) -> Vec<String> {
    task["subtasks"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(i, st)| {
            *i != skip
                && matches!(
                    st["status"].as_str(),
                    Some("done") | Some("running") | Some("pending")
                )
        })
        .filter_map(|(_, st)| st["agent"].as_str().map(str::to_string))
        .collect()
}

/// Executor prompt: context, goal, prior handoffs, then this instruction.
fn subtask_prompt(task: &Value, i: usize, agent_id: &str, goal: &str, context: &str) -> String {
    let label = crate::acp::agent(agent_id)
        .map(|a| a.label)
        .unwrap_or(agent_id);
    let st = &task["subtasks"][i];
    let mut messages = String::new();
    for m in task["messages"].as_array().into_iter().flatten() {
        if m["kind"] == "handoff" || m["kind"] == "failover" {
            messages.push_str(&format!(
                "[{} → {}] {}\n\n",
                m["from"].as_str().unwrap_or("-"),
                m["to"].as_str().unwrap_or("-"),
                m["text"].as_str().unwrap_or("")
            ));
        }
    }
    format!(
        "You are {label}, {SUBTASK_ASK_MARK}. Earlier sub-tasks were done by other \
         agents; their handoff messages are below. Do ONLY your sub-task, then reply with your \
         result. Be concrete and self-contained - the next agent sees your reply verbatim.\n\n\
         {}## Overall goal\n{goal}\n\n\
         {}## Your sub-task ({} of {}, kind: {})\n{}\n",
        if context.is_empty() {
            String::new()
        } else {
            format!("## Persistent project context (OpenViking)\n{context}\n\n")
        },
        if messages.is_empty() {
            String::new()
        } else {
            format!("## Agent-to-agent messages so far\n{messages}")
        },
        i + 1,
        task["subtasks"].as_array().map(Vec::len).unwrap_or(0),
        st["kind"].as_str().unwrap_or("code"),
        st["instruction"].as_str().unwrap_or(goal),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(
        kind: &str,
        available: &[&str],
        tried: &[String],
        cooling: &[String],
        exhausted: &[String],
        used: &[String],
    ) -> Option<&'static str> {
        pick_from_route(
            kind, available, tried, cooling, exhausted, used, None, false, true, true,
        )
    }

    /// @mentions: token boundaries, case-insensitive, longest name wins.
    #[test]
    fn mention_matching() {
        let roster = vec![
            json!({ "name": "Frontend Developer", "description": "UI" }),
            json!({ "name": "Frontend", "description": "also UI" }),
            json!({ "name": "QA", "description": "tests" }),
        ];
        let names = |g: &str| -> Vec<String> {
            mentioned(g, &roster)
                .iter()
                .map(|a| a["name"].as_str().unwrap().to_string())
                .collect()
        };
        // longest name wins; the shorter one inside it is the same @ token
        assert_eq!(
            names("@Frontend Developer add a button"),
            ["Frontend Developer"]
        );
        assert_eq!(names("@frontend only"), ["Frontend"]);
        // both, when genuinely two tokens
        let mut both = names("@QA and @Frontend Developer ship it");
        both.sort();
        assert_eq!(both, ["Frontend Developer", "QA"]);
        // not a mention
        assert!(names("email bob@qa about it").is_empty());
        assert!(names("@QAX is not QA").is_empty());
        assert!(names("just build the thing").is_empty());
    }

    /// Every kind has a failover chain; pick skips already-tried agents.
    #[test]
    fn routing_and_failover_order() {
        assert_eq!(route("code")[0], "cursor");
        assert_eq!(route("code")[1], "antigravity"); // Gemini before Claude when Cursor fails
        assert_eq!(route("test")[0], "antigravity");
        assert_eq!(route("reasoning")[0], "claude");
        assert_eq!(route("docs")[0], "antigravity");
        assert_eq!(route("unknown-kind")[0], "claude");
        for (kind, r) in ROUTES {
            assert_eq!(
                r.len(),
                crate::acp::AGENTS.len(),
                "{kind} routes every agent"
            );
            // Hosted agent is last resort; a local CLI is free.
            assert_eq!(
                r[r.len() - 1],
                "openprompt",
                "{kind} must prefer local CLIs"
            );
        }
        // …and with no CLI connected at all, it is still a complete roster.
        assert_eq!(
            pick("code", &["openprompt"], &[], &[], &[], &[]),
            Some("openprompt")
        );

        let avail = ["claude", "codex", "cursor", "antigravity"];
        let none: &[String] = &[];
        assert_eq!(pick("code", &avail, &[], none, none, none), Some("cursor"));
        assert_eq!(
            pick("code", &avail, &["cursor".into()], none, none, none),
            Some("antigravity")
        );
        assert_eq!(
            pick(
                "code",
                &avail,
                &["cursor".into(), "antigravity".into()],
                none,
                none,
                none
            ),
            Some("codex")
        );
        assert_eq!(
            pick(
                "code",
                &avail,
                &[
                    "cursor".into(),
                    "antigravity".into(),
                    "codex".into(),
                    "claude".into()
                ],
                none,
                none,
                none
            ),
            None
        );
        assert_eq!(
            pick("code", &["antigravity"], &[], none, none, none),
            Some("antigravity")
        );
    }

        /// Build pick wins; failover-off refuses to switch; Test off skips that kind.
    #[test]
    fn preferred_and_failover_follow_agent_page() {
        let avail = ["claude", "codex", "cursor", "antigravity"];
        let none: &[String] = &[];
        assert_eq!(
            pick_from_route(
                "code",
                &avail,
                none,
                none,
                none,
                none,
                Some("claude"),
                true,
                true,
                true
            ),
            Some("claude")
        );
        assert_eq!(
            pick_from_route(
                "code",
                &avail,
                none,
                none,
                none,
                none,
                Some("claude"),
                true,
                false,
                true
            ),
            Some("claude")
        );
        assert_eq!(
            pick_from_route(
                "code",
                &avail,
                none,
                none,
                &["claude".into()],
                none,
                Some("claude"),
                true,
                false,
                true
            ),
            None
        );
        assert_eq!(
            pick_from_route("test", &avail, none, none, none, none, None, false, true, false),
            None
        );
    }

    /// Automatic mode reads the prompt (and team role) instead of always using `code`.
    #[test]
    /// The reported bug: every message opened a new chat. A follow-up now joins
    /// the thread, and the thread keeps its first goal as the title.
    #[test]
    fn a_follow_up_becomes_a_second_turn_of_the_same_thread() {
        let first = json!({
            "id": 100, "projectId": "p1", "folder": "/code", "goal": "add a button",
            "phase": "done", "startedAt": 100, "subtasks": [], "messages": [],
        });
        // What `run` carries forward when the live slot holds a finished chat.
        let second = json!({
            "id": 100, "history": turns(&first), "projectId": "p1", "folder": "/code",
            "goal": "now make it blue", "phase": "done", "startedAt": 200,
            "subtasks": [], "messages": [],
        });

        let all = turns(&second);
        assert_eq!(all.len(), 2, "both turns are in the thread");
        assert!(all[1]["history"].is_null(), "a turn does not nest the thread");

        let body: String = all
            .iter()
            .enumerate()
            .map(|(i, t)| turn_markdown(t, i))
            .collect();
        assert_eq!(task_goal(&body), "add a button", "the thread keeps its title");
        assert!(body.contains("now make it blue"), "the follow-up is transcribed");
    }

    /// The reported bug: Build was set to one agent, and the second sub-task ran
    /// on another - the roster spread rotated past the agent the user named.
    #[test]
    fn a_named_agent_runs_every_sub_task_of_its_stage() {
        let avail = ["claude", "codex", "cursor"];
        let none: &[String] = &[];
        let ran_already = vec!["claude".to_string()];
        let pick = |used: &[String], pinned: bool| {
            pick_from_route(
                "code",
                &avail,
                none,
                none,
                none,
                used,
                Some("claude"),
                pinned,
                true,
                true,
            )
        };

        assert_eq!(pick(none, true), Some("claude"), "first sub-task");
        assert_eq!(pick(&ran_already, true), Some("claude"), "and the next one");
        // Automatic still spreads: nothing was named, so sharing the work is fine.
        assert_ne!(pick(&ran_already, false), Some("claude"));
        assert!(pinned_from(&json!({ "build": "claude" }), "code"));
        assert!(!pinned_from(&json!({ "preferOpenPrompt": true }), "code"));
    }

    /// The reported bug: picking a model while a task ran moved the sub-tasks
    /// still to come onto it, metered ones included.
    #[test]
    fn a_running_pipeline_keeps_the_models_it_started_with() {
        let automatic = json!({});
        let hosted = json!({ "build": "openprompt:claude-sonnet-4-6" });
        // Nothing held: whatever the store says, which is the between-runs case.
        hold_mode(None);
        assert_eq!(preferred_from(&automatic, "code", false), None);

        hold_mode(Some(automatic));
        // The Agent page writes the new pick to the store mid-run...
        let picked_mid_run = preferred_from(&agent_mode(), "code", false);
        assert_eq!(picked_mid_run, None, "the run still routes by its snapshot");

        hold_mode(Some(hosted));
        assert_eq!(
            preferred_from(&agent_mode(), "code", false),
            Some(crate::openprompt_agent::AGENT_ID),
            "the next run picks the change up"
        );
        hold_mode(None);
    }

    /// New chat, another project, or a run still going: none of those continue.
    #[test]
    fn only_this_projects_finished_chat_is_continued() {
        let set = |v: Option<Value>| *TASK.lock().unwrap_or_else(|e| e.into_inner()) = v;
        let task = |project: &str, folder: &str, phase: &str| {
            json!({ "id": 1, "projectId": project, "folder": folder, "phase": phase })
        };

        set(Some(task("p1", "/code", "done")));
        assert!(continuing("p1", "/code").is_some());
        assert!(continuing("p2", "/code").is_none(), "another project");
        assert!(continuing("p1", "/other").is_none(), "another folder");

        set(Some(task("p1", "/code", "running")));
        assert!(continuing("p1", "/code").is_none(), "still running");

        set(None); // what New chat leaves behind
        assert!(continuing("p1", "/code").is_none());
    }

    fn automatic_kind_follows_the_prompt() {
        assert_eq!(kind_of("add a login form with Tailwind"), "code");
        assert_eq!(kind_of("write tests for the login form"), "test");
        assert_eq!(kind_of("update the README with setup steps"), "docs");
        assert_eq!(kind_of("review the auth change"), "review");
        assert_eq!(kind_of("research compare options for queues"), "research");
        assert_eq!(kind_of("architect the billing service"), "reasoning");
        assert_eq!(
            member_kind("QA", "You test the API.", "build a calculator"),
            "test"
        );
        assert_eq!(
            member_kind("Frontend", "You own the UI.", "build a calculator"),
            "code"
        );
        assert_eq!(
            member_kind("Reviewer", "You review PRs.", "build a calculator"),
            "review"
        );
    }

    /// Prioritize OpenPrompt prefers hosted; an explicit Build pick wins.
    #[test]
    fn prefer_openprompt_when_automatic() {
        assert_eq!(preferred_from(&json!({}), "code", true), Some("openprompt"));
        assert_eq!(
            preferred_from(&json!({ "preferOpenPrompt": false }), "code", true),
            None
        );
        assert_eq!(preferred_from(&json!({}), "code", false), None);
        assert_eq!(
            preferred_from(&json!({ "build": "claude" }), "code", true),
            Some("claude")
        );
        assert_eq!(
            preferred_from(
                &json!({ "build": "openprompt:claude-sonnet-4-6" }),
                "code",
                true
            ),
            Some("openprompt")
        );
        assert_eq!(
            preferred_from(
                &json!({ "testAgent": "openprompt:qwen3-coder" }),
                "test",
                true
            ),
            Some("openprompt")
        );
    }

    /// A team agent carries its own model the way an agent definition names one
    /// in front matter: `agent`, `agent:model`, or nothing at all.
    #[test]
    fn a_team_agent_can_name_its_own_agent_and_model() {
        // Agent only, agent + model, and the model half on its own.
        assert_eq!(stored_agent_id("claude"), Some("claude"));
        assert_eq!(stored_model("claude"), None, "no colon names no model");

        assert_eq!(stored_agent_id("claude:opus"), Some("claude"));
        assert_eq!(stored_model("claude:opus"), Some("opus"));

        assert_eq!(
            stored_agent_id("openprompt:qwen3-coder"),
            Some("openprompt")
        );
        assert_eq!(stored_model("openprompt:qwen3-coder"), Some("qwen3-coder"));

        // Nothing chosen leaves the pipeline in charge, which is what every
        // member did before they could carry one.
        assert_eq!(stored_agent_id(""), None);
        assert_eq!(stored_model(""), None);
        assert_eq!(stored_model("claude:"), None, "a bare colon is not a model");
        assert_eq!(stored_model("claude:  "), None);

        // And a named agent has to resolve to a real row, or it is ignored.
        assert!(crate::acp::agent("claude").is_some());
        assert!(crate::acp::agent("nope").is_none());
    }

    /// Plan is its own stage: unset means Automatic, never "same as Build".
    #[test]
    fn plan_is_automatic_until_it_is_given_an_agent() {
        // No planner chosen: Automatic, i.e. the hosted-first rule - and
        // explicitly *not* whatever Build happens to be set to.
        assert_eq!(preferred_from(&json!({}), "plan", true), Some("openprompt"));
        assert_eq!(preferred_from(&json!({}), "plan", false), None);
        assert_eq!(
            preferred_from(&json!({ "preferOpenPrompt": false }), "plan", true),
            None
        );
        let build_only = json!({ "build": "claude" });
        assert_eq!(preferred_from(&build_only, "code", true), Some("claude"));
        assert_eq!(
            preferred_from(&build_only, "plan", true),
            Some("openprompt"),
            "an unset planner is Automatic, not a copy of Build"
        );

        // Chosen: plan goes its own way and build is untouched.
        let split = json!({ "planAgent": "codex", "build": "claude" });
        assert_eq!(preferred_from(&split, "plan", true), Some("codex"));
        assert_eq!(preferred_from(&split, "code", true), Some("claude"));
        assert_eq!(preferred_from(&split, "test", true), Some("openprompt"));

        // A hosted planner alongside a CLI builder.
        let hosted_plan = json!({ "planAgent": "openprompt:qwen3-coder", "build": "cursor" });
        assert_eq!(preferred_from(&hosted_plan, "plan", true), Some("openprompt"));
        assert_eq!(preferred_from(&hosted_plan, "code", true), Some("cursor"));

        // An empty string is not a pick - it falls through to Automatic.
        let blank = json!({ "planAgent": "", "build": "claude" });
        assert_eq!(preferred_from(&blank, "plan", true), Some("openprompt"));
    }

    /// Cooldown steers around; exhausted quota is a hard skip.
    #[test]
    fn cooldown_steers_exhausted_is_hard_skip() {
        let avail = ["claude", "codex", "cursor", "antigravity"];
        let cool = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let none: &[String] = &[];

        assert_eq!(
            pick("code", &avail, &[], &cool(&["cursor"]), none, none),
            Some("antigravity")
        );
        // provider says Claude is over → never pick it, even as last resort
        assert_eq!(
            pick(
                "code",
                &avail,
                &["cursor".into(), "antigravity".into(), "codex".into()],
                none,
                &cool(&["claude"]),
                none
            ),
            None
        );
        // everyone cooling (error cooldown, not exhausted): best still runs
        assert_eq!(
            pick(
                "code",
                &avail,
                &[],
                &cool(&["cursor", "codex", "claude", "antigravity"]),
                none,
                none
            ),
            Some("cursor")
        );
        // spread: Cursor already used → Antigravity takes the next code task
        assert_eq!(
            pick("code", &avail, &[], none, none, &["cursor".into()]),
            Some("antigravity")
        );
    }

    /// Model replies arrive dressed up; the plan still has to come out.
    #[test]
    fn plan_parsing_is_lenient() {
        let fenced = "Here you go:\n```json\n[{\"title\":\"A\",\"kind\":\"code\",\"instruction\":\"do a\"}]\n```";
        let list = parse_plan(fenced).expect("plan");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["kind"], "code");

        assert!(parse_plan("no json here").is_none());
        assert!(parse_plan("[]").is_none());
        // more than five sub-tasks is over-decomposition - capped
        let many: Vec<String> = (0..8)
            .map(|i| format!("{{\"title\":\"t{i}\",\"kind\":\"code\",\"instruction\":\"x\"}}"))
            .collect();
        assert_eq!(
            parse_plan(&format!("[{}]", many.join(","))).unwrap().len(),
            5
        );
    }

    /// Relay prompt carries goal, context, and prior handoffs.
    #[test]
    fn subtask_prompt_carries_the_relay() {
        let mut task = json!({
            "subtasks": [
                { "id": 1, "title": "Design", "kind": "reasoning", "instruction": "design it" },
                { "id": 2, "title": "Build", "kind": "code", "instruction": "build it" },
            ],
            "messages": [],
        });
        push_message(
            &mut task,
            "claude",
            "cursor",
            "handoff",
            "[Design] use a queue",
        );
        let p = subtask_prompt(
            &task,
            1,
            "cursor",
            "ship feature X",
            "### Abstract (L0)\n- prior task",
        );
        assert!(p.contains("ship feature X"));
        assert!(p.contains("use a queue"), "handoff relayed");
        assert!(p.contains("Persistent project context (OpenViking)"));
        assert!(p.contains("kind: code"));
    }

    #[test]
    fn transcript_roundtrips_token_counts() {
        assert_eq!(parse_in_out("800 in / 400 out"), Some((800, 400)));
        let body = "# Task 1\n\nGoal: ship it\n\nPlanner tokens: 10 in / 5 out\n\n## Sub-tasks\n\n\
             ### 1 - Build (done)\nAgent: openprompt\nTokens: 800 in / 400 out\n\nchanged a.rs\n";
        let t = parse_task_transcript("p", 1, body);
        assert_eq!(t["plannerInputTokens"], 10);
        assert_eq!(t["plannerOutputTokens"], 5);
        assert_eq!(t["subtasks"][0]["inputTokens"], 800);
        assert_eq!(t["subtasks"][0]["outputTokens"], 400);
    }
}

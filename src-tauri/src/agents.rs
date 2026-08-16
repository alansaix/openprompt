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

/// Stable marker inside every sub-task ask - the head itself starts with the executing agent's name, so this following phrase is what capture matches.
pub const SUBTASK_ASK_MARK: &str = "one agent in a collaborative multi-agent pipeline";

/// Sub-task kind → agents in preference order.
//
// `openprompt` is the hosted agent (crate::openprompt_agent): no CLI to install,
// and its model is an account setting. It sits last on every route so failover
// after a local CLI still reaches it. Automatic + Prioritize OpenPrompt puts it
// first via `preferred_agent` instead. On a machine with no CLI at all it is
// the only entry that resolves.
const ROUTES: &[(&str, &[&str])] = &[
    ("plan", &["claude", "antigravity", "codex", "cursor", "openprompt"]),
    ("reasoning", &["claude", "antigravity", "codex", "cursor", "openprompt"]),
    ("review", &["claude", "antigravity", "codex", "cursor", "openprompt"]),
    ("code", &["cursor", "antigravity", "codex", "claude", "openprompt"]),
    ("test", &["antigravity", "cursor", "codex", "claude", "openprompt"]),
    ("docs", &["antigravity", "claude", "codex", "cursor", "openprompt"]),
    ("research", &["antigravity", "codex", "claude", "cursor", "openprompt"]),
];

fn route(kind: &str) -> &'static [&'static str] {
    ROUTES
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, r)| *r)
        .unwrap_or(&["claude", "codex", "cursor", "antigravity", "openprompt"])
}

fn agent_mode() -> Value {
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

/// Agent id stored on the Agent page, which may be `openprompt:claude-sonnet-4-6`.
fn stored_agent_id(raw: &str) -> Option<&str> {
    let id = raw.split_once(':').map(|(a, _)| a).unwrap_or(raw).trim();
    if id.is_empty() { None } else { Some(id) }
}

/// User's preferred agent for this kind. An explicit Build/Test pick wins;
/// otherwise Prioritize OpenPrompt (default on) uses the hosted agent when it
/// is on the plan.
fn preferred_from(mode: &Value, kind: &str, hosted: bool) -> Option<&'static str> {
    let key = if kind == "test" { "testAgent" } else { "build" };
    if let Some(raw) = mode[key].as_str().and_then(stored_agent_id) {
        return crate::acp::agent(raw).map(|a| a.id);
    }
    if hosted && mode["preferOpenPrompt"].as_bool().unwrap_or(true) {
        return Some(crate::openprompt_agent::AGENT_ID);
    }
    None
}

fn preferred_agent(kind: &str) -> Option<&'static str> {
    preferred_from(
        &agent_mode(),
        kind,
        crate::openprompt_agent::available(),
    )
}

/// Cap on what one agent's output contributes to the next agent's prompt - relaying everything verbatim is how pipelines blow their own windows.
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
fn viking_commit(task: &Value) -> Result<String, String> {
    let project_id = task["projectId"].as_str().unwrap_or("unknown");
    let dir = viking_session_dir(project_id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    // L2: everything, one file per task
    let ts = task["startedAt"].as_i64().unwrap_or_else(|| now_ms() as i64);
    let goal = task["goal"].as_str().unwrap_or("");
    let mut l2 = format!("# Task {ts}\n\nGoal: {goal}\n");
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
    std::fs::write(dir.join(format!("task-{ts}.md")), &l2).map_err(|e| e.to_string())?;
    viking_rebuild_levels(project_id)?;
    Ok(viking_uri(project_id))
}

/// Every stored task transcript on disk, newest first.
fn viking_task_entries(dir: &PathBuf) -> Result<Vec<(i64, String)>, String> {
    let mut tasks: Vec<(i64, String)> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ts: i64 = name.strip_prefix("task-")?.strip_suffix(".md")?.parse().ok()?;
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
    viking_rebuild_levels(project_id)?;
    crate::commands::scan::mark_dirty(project_id);
    Ok(())
}

/// Load one saved task transcript for the Agent Mode chat view.
pub fn get_context_task(project_id: &str, task_id: i64) -> Result<Value, String> {
    let dir = viking_session_dir(project_id);
    let path = dir.join(format!("task-{task_id}.md"));
    let body = std::fs::read_to_string(&path).map_err(|_| "That saved task wasn't found.".to_string())?;
    Ok(parse_task_transcript(project_id, task_id, &body))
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
            let ts: i64 = name.strip_prefix("task-")?.strip_suffix(".md")?.parse().ok()?;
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

/// Drop the in-memory conversation so the view starts fresh. The persisted OpenViking context survives - new chat, same project memory.
pub fn new_chat() -> Result<(), String> {
    if RUNNING.load(Ordering::SeqCst) {
        return Err("A task is running - stop it before starting a new chat.".into());
    }
    *TASK.lock().unwrap() = None;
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
    *TASK.lock().unwrap() = Some(task.clone());
    let _ = app.emit(EVENT, task.clone());
}

/// What the Agent Mode view renders when it opens: the running/last task, the
pub fn status(project_id: &str) -> Value {
    let available = crate::acp::available_agent_ids();
    let routes: Vec<Value> = ROUTES
        .iter()
        .map(|(k, r)| json!({ "kind": k, "agents": r.to_vec() }))
        .collect();
    let dir = viking_session_dir(project_id);
    let tasks_stored = std::fs::read_dir(&dir)
        .map(|d| {
            d.flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("task-"))
                .count()
        })
        .unwrap_or(0);
    json!({
        "running": RUNNING.load(Ordering::SeqCst),
        "task": TASK.lock().unwrap().clone(),
        "available": available,
        "routes": routes,
        // per-agent plan, provider windows, activity and cooldown state - the gateway's view of the fleet (see crate::gateway)
        "usage": crate::gateway::usage(),
        "contextUri": viking_uri(project_id),
        "contextTasks": tasks_stored,
        "contextItems": list_context_tasks(project_id),
        "contextAbstract": std::fs::read_to_string(dir.join(".abstract.md")).unwrap_or_default(),
    })
}

pub fn cancel() {
    CANCEL.store(true, Ordering::SeqCst);
}

/// Kick off a pipeline for `goal` in `folder`. One at a time - a second task while one runs is a user mistake worth surfacing, not queueing silently.
pub fn start(
    app: tauri::AppHandle,
    project_id: String,
    folder: String,
    goal: String,
) -> Result<(), String> {
    // Which project, and may we? Agent Mode reads and rewrites real files, so
    // it runs against one named project the user has explicitly authorised -
    // never against "whatever folder is open".
    if project_id.trim().is_empty() || folder.trim().is_empty() {
        return Err("Choose a project first - Agent Mode works inside one project's folders.".into());
    }
    crate::permissions::require(
        &format!("folders:{}", project_id.trim()),
        "read and change files in this project's folders",
    )?;
    crate::permissions::require(
        &format!("agent:{}", project_id.trim()),
        "run AI-powered changes on this project",
    )?;
    let goal = goal.trim().to_string();
    if goal.is_empty() {
        return Err("Describe the task first.".into());
    }
    if crate::acp::available_agent_ids().is_empty() {
        return Err("No agent is connected - connect one in Settings first.".into());
    }
    // A project the plan no longer covers is not a place to spend the account's
    // Bedrock allowance - it is the most expensive thing a locked project could
    // still do, so it is refused here rather than left to the UI.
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
    std::thread::spawn(move || {
        run(&app, &project_id, &folder, &goal);
        RUNNING.store(false, Ordering::SeqCst);
    });
    Ok(())
}

/// The whole pipeline, on its own thread. Every transition is published, so the UI is a pure render of the emitted task.
fn run(app: &tauri::AppHandle, project_id: &str, folder: &str, goal: &str) {
    // The goal is this project's prompt like any IDE prompt - stored under its
    if let Ok(conn) = crate::db::open() {
        // edits already on disk belong to the previous prompt of this folder
        let _ = crate::track::scan(&conn, folder);
        if crate::db::insert(&conn, project_id, goal, "agent", now_ms(), None, Some(folder))
            .unwrap_or(false)
        {
            crate::commands::mark_dirty(project_id);
        }
    }
    let available = crate::acp::available_agent_ids();
    // One universal context: the agents' own memory (viking L0/L1) plus the
    // project index digest Git Mode maintains - codebase, tech stack, and the
    // CLI/IDE prompts captured so far all reach the pipeline too.
    let mut context = viking_load(project_id);
    if let Ok(digest) = crate::context::ide_digest(project_id) {
        if !digest.trim().is_empty() {
            context.push_str("\n\n### Project index digest\n");
            context.push_str(&truncate_chars(&digest, 4000));
        }
    }
    let mut task = json!({
        "id": now_ms(),
        "projectId": project_id,
        "folder": folder,
        "goal": goal,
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

    // -- plan --
    let (planner, subtasks, plan_in, plan_out) = match plan(folder, goal, &context, &available) {
        Ok(v) => v,
        Err(e) => return finish(app, task, "error", Some(e)),
    };
    task["planner"] = json!(planner);
    task["plannerInputTokens"] = json!(plan_in);
    task["plannerOutputTokens"] = json!(plan_out);
    // Assign agents up front, spreading across the healthy roster so one CLI
    // (usually Cursor) doesn't monopolise every sub-task while Antigravity
    // sits idle until a late failover.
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
                let title = task["subtasks"][i]["title"].as_str().unwrap_or("").to_string();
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
                let title = task["subtasks"][i]["title"].as_str().unwrap_or("").to_string();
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

    // -- attribute what the sub-tasks just edited to this prompt --
    // The background scan loop would get there within a tick, but only for
    // folders a project actually watches, and the diff should be on screen the
    // moment the run ends rather than up to 15s later.
    if let Ok(conn) = crate::db::open() {
        if crate::track::scan(&conn, folder).unwrap_or(0) > 0 {
            crate::commands::scan::mark_dirty(project_id);
        }
    }

    // -- persist to OpenViking so the next session picks this up --
    match viking_commit(&task) {
        Ok(uri) => {
            // the transcript just written is part of the universal project index - let the scan loop fold it in on its next tick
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
    let failed = task["subtasks"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|st| st["status"] == "failed");
    finish(
        app,
        task,
        if failed { "error" } else { "done" },
        failed.then(|| "Some sub-tasks failed - see the pipeline log.".to_string()),
    );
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
        failover_on(),
        test_on(),
    )
}

fn pick_from_route(
    kind: &str,
    available: &[&str],
    tried: &[String],
    cooling: &[String],
    exhausted: &[String],
    used: &[String],
    preferred: Option<&'static str>,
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
         Antigravity collaborate on one task over the Agent Client Protocol.\n\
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
                    "kind": "code",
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

/// Pull the JSON array out of a model reply that may be wrapped in prose or code fences - take everything from the first `[` to the last `]`.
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
    let kind = task["subtasks"][i]["kind"].as_str().unwrap_or("code").to_string();
    let mut tried: Vec<String> = Vec::new();
    let mut last_err = String::new();
    // Agents that already finished (or are finishing) a sub-task this run -
    // used to spread work; failover ignores this so a working agent can still
    // take over.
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
        // Task-sized budget + task flags: a sub-task edits files and runs commands, which the answer-sized prompt_agent would kill at 120s.
        match crate::acp::prompt_agent_task(id, folder, &ask, &kind) {
            Ok(out) => {
                crate::gateway::record(id, "ok");
                return Ok((id, out.text, out.input_tokens, out.output_tokens));
            }
            Err(e) => {
                let limit = crate::acp::is_limit_error(&e);
                crate::gateway::record(id, if limit { "limit" } else { "error" });
                tried.push(id.to_string());
                if let Some(att) = task["subtasks"][i]["attempts"].as_array_mut() {
                    att.push(json!({ "agent": id, "error": e, "limit": limit, "at": now_ms() }));
                }
                let title = task["subtasks"][i]["title"].as_str().unwrap_or("").to_string();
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

/// The prompt one executor sees: persistent context, the goal, everything the previous agents handed off, then its own instruction.
fn subtask_prompt(task: &Value, i: usize, agent_id: &str, goal: &str, context: &str) -> String {
    let label = crate::acp::agent(agent_id).map(|a| a.label).unwrap_or(agent_id);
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
        "You are {label}, {SUBTASK_ASK_MARK} (Claude, Codex, \
         Cursor, Antigravity over the Agent Client Protocol). Earlier sub-tasks were done by other \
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
        pick_from_route(kind, available, tried, cooling, exhausted, used, None, true, true)
    }

    /// Every kind routes to a full failover chain, and picking skips what was already tried - the mechanism uninterrupted switching rests on.
    #[test]
    fn routing_and_failover_order() {
        assert_eq!(route("code")[0], "cursor");
        assert_eq!(route("code")[1], "antigravity"); // Gemini before Claude when Cursor fails
        assert_eq!(route("test")[0], "antigravity");
        assert_eq!(route("reasoning")[0], "claude");
        assert_eq!(route("docs")[0], "antigravity");
        assert_eq!(route("unknown-kind")[0], "claude");
        for (kind, r) in ROUTES {
            assert_eq!(r.len(), crate::acp::AGENTS.len(), "{kind} routes every agent");
            // The hosted agent is the fallback of last resort on every kind: a
            // connected local CLI is free, the hosted one spends the account's
            // Bedrock allowance.
            assert_eq!(r[r.len() - 1], "openprompt", "{kind} must prefer local CLIs");
        }
        // …and with no CLI connected at all, it is still a complete roster.
        assert_eq!(pick("code", &["openprompt"], &[], &[], &[], &[]), Some("openprompt"));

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
                &["cursor".into(), "antigravity".into(), "codex".into(), "claude".into()],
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

    /// Agent-page Build pick is preferred; failover-off refuses to switch; Test off skips that kind.
    #[test]
    fn preferred_and_failover_follow_agent_page() {
        let avail = ["claude", "codex", "cursor", "antigravity"];
        let none: &[String] = &[];
        assert_eq!(
            pick_from_route("code", &avail, none, none, none, none, Some("claude"), true, true),
            Some("claude")
        );
        assert_eq!(
            pick_from_route("code", &avail, none, none, none, none, Some("claude"), false, true),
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
                false,
                true
            ),
            None
        );
        assert_eq!(
            pick_from_route("test", &avail, none, none, none, none, None, true, false),
            None
        );
    }

    /// Automatic + Prioritize OpenPrompt prefers the hosted agent; an explicit
    /// Build pick wins; `openprompt:modelKey` still routes to the hosted agent.
    #[test]
    fn prefer_openprompt_when_automatic() {
        assert_eq!(
            preferred_from(&json!({}), "code", true),
            Some("openprompt")
        );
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
            preferred_from(&json!({ "build": "openprompt:claude-sonnet-4-6" }), "code", true),
            Some("openprompt")
        );
        assert_eq!(
            preferred_from(&json!({ "testAgent": "openprompt:qwen3-coder" }), "test", true),
            Some("openprompt")
        );
    }

    /// Cooldown steers around an agent; exhausted (provider quota over) is a hard skip - Claude at 100% must never be the "last resort".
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
        assert_eq!(parse_plan(&format!("[{}]", many.join(","))).unwrap().len(), 5);
    }

    /// The relay prompt actually carries the goal, the context, and the previous agents' handoffs - the agent-to-agent channel end to end.
    #[test]
    fn subtask_prompt_carries_the_relay() {
        let mut task = json!({
            "subtasks": [
                { "id": 1, "title": "Design", "kind": "reasoning", "instruction": "design it" },
                { "id": 2, "title": "Build", "kind": "code", "instruction": "build it" },
            ],
            "messages": [],
        });
        push_message(&mut task, "claude", "cursor", "handoff", "[Design] use a queue");
        let p = subtask_prompt(&task, 1, "cursor", "ship feature X", "### Abstract (L0)\n- prior task");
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

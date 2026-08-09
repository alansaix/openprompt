//! Agent Mode: the connected CLIs (Claude, Codex, Cursor, Antigravity)
//! working one task together as a pipeline.
//!
//! How a task runs:
//! 1. **Plan** — the best available "reasoning" agent decomposes the goal into
//!    ordered sub-tasks, each tagged with a kind (`code`, `reasoning`, `docs`…).
//! 2. **Route** — every sub-task is assigned to the agent whose model suits
//!    that kind best ([`ROUTES`]), restricted to agents connected in Settings.
//! 3. **Execute + relay** — sub-tasks run in order. Each agent receives the
//!    goal, the persistent OpenViking context, and the handoff messages the
//!    previous agents wrote — that message log *is* the agent-to-agent
//!    channel, so agents build on each other instead of starting over.
//! 4. **Failover** — when an agent answers with a quota / rate / token-limit
//!    error ([`crate::acp::is_limit_error`]), the sub-task moves to the next
//!    routed agent with the full message log attached. The pipeline never
//!    stops for a limit; the switch itself becomes a message so the next agent
//!    knows what happened.
//! 5. **Commit** — the finished task is written into the OpenViking store
//!    (below), so the next task — or a brand-new session after this chat is
//!    long gone — starts from what was learned.
//!
//! ## The OpenViking context store
//!
//! Persistent context follows the OpenViking file-system paradigm
//! (<https://docs.openviking.ai>): a `viking://` tree of plain files under the
//! app data dir, three levels per session so prompts load context on demand
//! instead of wholesale:
//!
//! ```text
//! ~/.openprompt/viking/user/default/sessions/<project>/
//! ├── .abstract.md    # L0 — ~100 tokens, one line per past task
//! ├── .overview.md    # L1 — ~2k tokens, per-task outcomes
//! └── task-<ts>.md    # L2 — full transcript, loaded only if an agent asks
//! ```
//!
//! Pipeline prompts carry L0+L1 only; L2 stays on disk. Talking to the CLIs
//! happens over ACP / print mode via [`crate::acp`] — this module never spawns
//! a process itself.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde_json::{json, Value};
use tauri::Emitter;

use crate::store::now_ms;

/// Event the UI listens on; every state transition emits the whole task.
const EVENT: &str = "agent-pipeline";

/// Opening words of the planning ask. Shared with capture::parse for the same
/// reason as [`crate::acp::COMMIT_ASK_HEAD`]: the CLIs log every ask we send
/// as a `user` turn, so without a marker to drop, the pipeline's own machine-
/// written prompts come back into the prompt list as if the user typed them.
pub const PLAN_ASK_HEAD: &str = "You are the planning agent in a multi-agent pipeline";

/// Stable marker inside every sub-task ask — the head itself starts with the
/// executing agent's name, so this following phrase is what capture matches.
pub const SUBTASK_ASK_MARK: &str = "one agent in a collaborative multi-agent pipeline";

/// Sub-task kind → agents in preference order. First healthy win; the rest
/// are the failover chain. Antigravity sits ahead of Claude on code/test so
/// a Claude quota-over doesn't leave every execution stuck on Cursor until
/// the last failover — Gemini takes the next slot while Claude cools.
const ROUTES: &[(&str, &[&str])] = &[
    ("plan", &["claude", "antigravity", "codex", "cursor"]),
    ("reasoning", &["claude", "antigravity", "codex", "cursor"]),
    ("review", &["claude", "antigravity", "codex", "cursor"]),
    ("code", &["cursor", "antigravity", "codex", "claude"]),
    ("test", &["antigravity", "cursor", "codex", "claude"]),
    ("docs", &["antigravity", "claude", "codex", "cursor"]),
    ("research", &["antigravity", "codex", "claude", "cursor"]),
];

fn route(kind: &str) -> &'static [&'static str] {
    ROUTES
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, r)| *r)
        .unwrap_or(&["claude", "codex", "cursor", "antigravity"])
}

/// Cap on what one agent's output contributes to the next agent's prompt —
/// relaying everything verbatim is how pipelines blow their own windows.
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

/// L0 + L1 of the project's session directory — what a prompt can afford.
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
/// abstract and L1 overview from the newest task files. Newest-first, bounded,
/// so the levels keep their token budgets no matter how long the project runs.
fn viking_commit(task: &Value) -> Result<String, String> {
    let project_id = task["projectId"].as_str().unwrap_or("unknown");
    let dir = viking_session_dir(project_id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    // L2: everything, one file per task
    let ts = task["startedAt"].as_i64().unwrap_or_else(|| now_ms() as i64);
    let goal = task["goal"].as_str().unwrap_or("");
    let mut l2 = format!("# Task {ts}\n\nGoal: {goal}\n\n## Sub-tasks\n");
    for st in task["subtasks"].as_array().into_iter().flatten() {
        l2.push_str(&format!(
            "\n### {} — {} ({})\nAgent: {}\n\n{}\n",
            st["id"],
            st["title"].as_str().unwrap_or(""),
            st["status"].as_str().unwrap_or(""),
            st["agent"].as_str().unwrap_or("-"),
            st["output"].as_str().unwrap_or("")
        ));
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

/// Saved agent tasks for one project — what the Agent Mode context manager lists.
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

/// The stored task transcripts (L2), newest first, as (viking URI, content)
/// pairs — what the universal project index ingests so Enhance and search see
/// what the agents did, not only what the user prompted. Bounded so a
/// long-running project doesn't swell the index.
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

/// Drop the in-memory conversation so the view starts fresh. The persisted
/// OpenViking context survives — new chat, same project memory.
pub fn new_chat() -> Result<(), String> {
    if RUNNING.load(Ordering::SeqCst) {
        return Err("A task is running — stop it before starting a new chat.".into());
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
/// agents that can take part right now, the routing table, and where the
/// persistent context lives.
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
        // per-agent plan, provider windows, activity and cooldown state —
        // the gateway's view of the fleet (see crate::gateway)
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

/// Kick off a pipeline for `goal` in `folder`. One at a time — a second task
/// while one runs is a user mistake worth surfacing, not queueing silently.
pub fn start(
    app: tauri::AppHandle,
    project_id: String,
    folder: String,
    goal: String,
) -> Result<(), String> {
    let goal = goal.trim().to_string();
    if goal.is_empty() {
        return Err("Describe the task first.".into());
    }
    if crate::acp::available_agent_ids().is_empty() {
        return Err("No agent is connected — connect one in Settings first.".into());
    }
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("An agent task is already running — cancel it first.".into());
    }
    CANCEL.store(false, Ordering::SeqCst);
    std::thread::spawn(move || {
        run(&app, &project_id, &folder, &goal);
        RUNNING.store(false, Ordering::SeqCst);
    });
    Ok(())
}

/// The whole pipeline, on its own thread. Every transition is published, so
/// the UI is a pure render of the emitted task.
fn run(app: &tauri::AppHandle, project_id: &str, folder: &str, goal: &str) {
    // The goal is this project's prompt like any IDE prompt — stored under its
    // own "agent" source so the list shows what the user asked. The machine-
    // written plan/sub-task asks the CLIs log are dropped by capture instead
    // (see PLAN_ASK_HEAD / SUBTASK_ASK_MARK), so file changes made by the run
    // attribute to this prompt, not to pipeline internals.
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
    // project index digest Git Mode maintains — codebase, tech stack, and the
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
        "startedAt": now_ms(),
        "finishedAt": Value::Null,
        "subtasks": [],
        "messages": [],
        "contextUri": viking_uri(project_id),
        "error": Value::Null,
    });
    publish(app, &task);

    // -- plan --
    let (planner, subtasks) = match plan(folder, goal, &context, &available) {
        Ok(v) => v,
        Err(e) => return finish(app, task, "error", Some(e)),
    };
    task["planner"] = json!(planner);
    // Assign agents up front, spreading across the healthy roster so one CLI
    // (usually Cursor) doesn't monopolise every sub-task while Antigravity
    // sits idle until a late failover.
    let cool = crate::gateway::cooling();
    let dead = crate::gateway::exhausted();
    let mut used: Vec<String> = Vec::new();
    let assigned: Vec<Value> = subtasks
        .iter()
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
            Ok((agent_id, output)) => {
                task["subtasks"][i]["agent"] = json!(agent_id);
                task["subtasks"][i]["status"] = json!("done");
                task["subtasks"][i]["output"] = json!(output);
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
                    &format!("[{title}] every routed agent failed — {e}"),
                );
            }
        }
        publish(app, &task);
    }

    // -- persist to OpenViking so the next session picks this up --
    match viking_commit(&task) {
        Ok(uri) => {
            // the transcript just written is part of the universal project
            // index — let the scan loop fold it in on its next tick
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
        failed.then(|| "Some sub-tasks failed — see the pipeline log.".to_string()),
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

/// Who gets the handoff after sub-task `i` — the next pending sub-task's agent.
fn next_agent_of(task: &Value, i: usize) -> Option<&str> {
    task["subtasks"].as_array()?.get(i + 1)?["agent"].as_str()
}

/// Best connected agent for `kind`.
///
/// Order of filters:
/// 1. must be connected and not already tried this sub-task
/// 2. hard-skip [`crate::gateway::exhausted`] (provider says quota over)
/// 3. prefer agents not on an error cooldown
/// 4. prefer agents that haven't run a sub-task yet this pipeline (`used`) —
///    so Cursor and Antigravity share work instead of Cursor taking all three
/// 5. fall back to a cooling agent only when every remaining candidate is
///    cooling (never resurrect an exhausted one)
fn pick_agent(
    kind: &str,
    available: &[&str],
    tried: &[String],
    cooling: &[String],
    exhausted: &[String],
    used: &[String],
) -> Option<&'static str> {
    let candidates: Vec<&'static str> = route(kind)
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

/// Ask the planning agent to decompose the goal. Falls back through the plan
/// route on limit errors like any other sub-task; if no plan can be produced
/// at all, the goal runs as a single `code` sub-task rather than not at all.
fn plan(
    folder: &str,
    goal: &str,
    context: &str,
    available: &[&str],
) -> Result<(&'static str, Vec<Value>), String> {
    let ask = format!(
        "{PLAN_ASK_HEAD} where Claude, Codex, Cursor and \
         Antigravity collaborate on one task over the Agent Client Protocol.\n\
         Break the task below into 1-5 minimal, ordered sub-tasks. For each pick the kind that \
         fits best: \"reasoning\" (analysis, design), \"code\" (edits, implementation), \
         \"test\" (verification), \"review\" (checking work), \"docs\" (writing prose), \
         \"research\" (looking things up).\n\
         Reply with a JSON array only — no prose, no code fences:\n\
         [{{\"title\":\"…\",\"kind\":\"…\",\"instruction\":\"…\"}}]\n\n\
         {}\
         Task: {goal}",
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
        match crate::acp::prompt_agent(id, folder, &ask) {
            Ok(reply) => {
                crate::gateway::record(id, "ok");
                if let Some(list) = parse_plan(&reply) {
                    return Ok((id, list));
                }
                // an answer that isn't a plan: run the goal as one sub-task
                return Ok((id, vec![json!({
                    "title": first_line(goal),
                    "kind": "code",
                    "instruction": goal,
                })]));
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

/// Pull the JSON array out of a model reply that may be wrapped in prose or
/// code fences — take everything from the first `[` to the last `]`.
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

/// Run sub-task `i`, failing over along its route. A limit error moves to the
/// next agent with the same prompt — the message log travels with it, so no
/// context is lost in the switch. Other errors also fail over (a dead CLI
/// shouldn't stall the pipeline), but are recorded as failures, not limits.
fn execute(
    app: &tauri::AppHandle,
    task: &mut Value,
    i: usize,
    folder: &str,
    goal: &str,
    context: &str,
    available: &[&str],
) -> Result<(&'static str, String), String> {
    let kind = task["subtasks"][i]["kind"].as_str().unwrap_or("code").to_string();
    let mut tried: Vec<String> = Vec::new();
    let mut last_err = String::new();
    // Agents that already finished (or are finishing) a sub-task this run —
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
        // Task-sized budget + task flags: a sub-task edits files and runs
        // commands, which the answer-sized prompt_agent would kill at 120s.
        match crate::acp::prompt_agent_task(id, folder, &ask) {
            Ok(out) => {
                crate::gateway::record(id, "ok");
                return Ok((id, out));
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
                                "[{title}] {id} hit its usage limit — continuing on {next} \
                                 with the full context. Nothing was lost."
                            )
                        } else {
                            format!("[{title}] {id} failed ({e}) — retrying on {next}.")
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
/// to spread work across the roster. `skip` is the current index so a
/// re-pick mid-failover doesn't count this row as "already used".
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

/// The prompt one executor sees: persistent context, the goal, everything the
/// previous agents handed off, then its own instruction.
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
         result. Be concrete and self-contained — the next agent sees your reply verbatim.\n\n\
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

    /// Every kind routes to a full failover chain, and picking skips what was
    /// already tried — the mechanism uninterrupted switching rests on.
    #[test]
    fn routing_and_failover_order() {
        assert_eq!(route("code")[0], "cursor");
        assert_eq!(route("code")[1], "antigravity"); // Gemini before Claude when Cursor fails
        assert_eq!(route("test")[0], "antigravity");
        assert_eq!(route("reasoning")[0], "claude");
        assert_eq!(route("docs")[0], "antigravity");
        assert_eq!(route("unknown-kind")[0], "claude");
        for (kind, r) in ROUTES {
            assert_eq!(r.len(), 4, "{kind} routes all agents");
        }

        let avail = ["claude", "codex", "cursor", "antigravity"];
        let none: &[String] = &[];
        assert_eq!(pick_agent("code", &avail, &[], none, none, none), Some("cursor"));
        assert_eq!(
            pick_agent("code", &avail, &["cursor".into()], none, none, none),
            Some("antigravity")
        );
        assert_eq!(
            pick_agent(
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
            pick_agent(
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
            pick_agent("code", &["antigravity"], &[], none, none, none),
            Some("antigravity")
        );
    }

    /// Cooldown steers around an agent; exhausted (provider quota over) is a
    /// hard skip — Claude at 100% must never be the "last resort".
    #[test]
    fn cooldown_steers_exhausted_is_hard_skip() {
        let avail = ["claude", "codex", "cursor", "antigravity"];
        let cool = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let none: &[String] = &[];

        assert_eq!(
            pick_agent("code", &avail, &[], &cool(&["cursor"]), none, none),
            Some("antigravity")
        );
        // provider says Claude is over → never pick it, even as last resort
        assert_eq!(
            pick_agent(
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
            pick_agent(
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
            pick_agent("code", &avail, &[], none, none, &["cursor".into()]),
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
        // more than five sub-tasks is over-decomposition — capped
        let many: Vec<String> = (0..8)
            .map(|i| format!("{{\"title\":\"t{i}\",\"kind\":\"code\",\"instruction\":\"x\"}}"))
            .collect();
        assert_eq!(parse_plan(&format!("[{}]", many.join(","))).unwrap().len(), 5);
    }

    /// The relay prompt actually carries the goal, the context, and the
    /// previous agents' handoffs — the agent-to-agent channel end to end.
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
}

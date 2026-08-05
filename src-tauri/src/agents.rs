//! Agent Mode: the connected CLIs (Claude, Codex, Cursor, Antigravity)
//! working one task together as a pipeline.
//!
//! How a task runs:
//! 1. **Plan** — the best available "reasoning" agent decomposes the goal into
//!    ordered sub-tasks, each tagged with a kind (`code`, `reasoning`, `docs`…).
//! 2. **Route** — every sub-task is assigned to the agent whose model suits
//!    that kind best ([`ROUTES`]), restricted to what is installed here.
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

/// Sub-task kind → agents in preference order. First installed wins; the rest
/// are the failover chain. The split follows what each CLI's model is best at:
/// Claude for planning/reasoning/review, Cursor's coding models and Codex
/// (OpenAI) for edits and tests, Antigravity (Gemini) for docs, research and
/// fast summaries.
const ROUTES: &[(&str, &[&str])] = &[
    ("plan", &["claude", "codex", "cursor", "antigravity"]),
    ("reasoning", &["claude", "codex", "cursor", "antigravity"]),
    ("review", &["claude", "codex", "cursor", "antigravity"]),
    ("code", &["cursor", "codex", "claude", "antigravity"]),
    ("test", &["cursor", "codex", "claude", "antigravity"]),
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

    // Rebuild L0/L1 from the newest task files.
    let mut tasks: Vec<(i64, String)> = std::fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ts: i64 = name.strip_prefix("task-")?.strip_suffix(".md")?.parse().ok()?;
            Some((ts, std::fs::read_to_string(e.path()).ok()?))
        })
        .collect();
    tasks.sort_by_key(|(ts, _)| -*ts);

    let l0: String = tasks
        .iter()
        .take(8)
        .filter_map(|(ts, body)| {
            let goal = body.lines().find_map(|l| l.strip_prefix("Goal: "))?;
            Some(format!("- {ts}: {}\n", truncate_chars(goal, 90)))
        })
        .collect();
    std::fs::write(dir.join(".abstract.md"), &l0).map_err(|e| e.to_string())?;

    let l1: String = tasks
        .iter()
        .take(4)
        .map(|(_, body)| truncate_chars(body, 2000) + "\n\n---\n\n")
        .collect();
    std::fs::write(dir.join(".overview.md"), &l1).map_err(|e| e.to_string())?;
    Ok(viking_uri(project_id))
}

/// Wipe a project's persisted agent context. Returns how many files went.
pub fn clear_context(project_id: &str) -> Result<usize, String> {
    let dir = viking_session_dir(project_id);
    if !dir.exists() {
        return Ok(0);
    }
    let n = std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0);
    std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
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
        return Err("No agent CLI is installed — connect one in Settings first.".into());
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
    let available = crate::acp::available_agent_ids();
    let context = viking_load(project_id);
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
    task["subtasks"] = Value::Array(
        subtasks
            .iter()
            .enumerate()
            .map(|(i, st)| {
                let kind = st["kind"].as_str().unwrap_or("code");
                let agent = pick_agent(kind, &available, &[], &crate::gateway::cooling());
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
            .collect(),
    );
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
        Ok(uri) => push_message(
            &mut task,
            "pipeline",
            "openviking",
            "context",
            &format!("Context committed to {uri}"),
        ),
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

/// Best installed agent for `kind`, skipping ones already tried this sub-task.
///
/// `cooling` is the gateway's limit-cooldown list: an agent that recently hit
/// its quota is routed *around*, not refused — when every candidate is
/// cooling down, the best one is still used rather than stalling the task.
fn pick_agent(
    kind: &str,
    available: &[&str],
    tried: &[String],
    cooling: &[String],
) -> Option<&'static str> {
    let candidates: Vec<&'static str> = route(kind)
        .iter()
        .filter(|id| available.contains(*id) && !tried.iter().any(|t| t == **id))
        .copied()
        .collect();
    candidates
        .iter()
        .find(|id| !cooling.iter().any(|c| c == **id))
        .or_else(|| candidates.first())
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
        "You are the planning agent in a multi-agent pipeline where Claude, Codex, Cursor and \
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
    while let Some(id) = pick_agent("plan", available, &tried, &crate::gateway::cooling()) {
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
    while let Some(id) = pick_agent(&kind, available, &tried, &crate::gateway::cooling()) {
        if CANCEL.load(Ordering::SeqCst) {
            return Err("Cancelled".into());
        }
        let ask = subtask_prompt(task, i, id, goal, context);
        task["subtasks"][i]["agent"] = json!(id);
        publish(app, task);
        match crate::acp::prompt_agent(id, folder, &ask) {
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
                if let Some(next) = pick_agent(&kind, available, &tried, &crate::gateway::cooling()) {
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
        "You are {label}, one agent in a collaborative multi-agent pipeline (Claude, Codex, \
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
        assert_eq!(route("code")[1], "codex"); // OpenAI models are the code fallback
        assert_eq!(route("reasoning")[0], "claude");
        assert_eq!(route("docs")[0], "antigravity");
        assert_eq!(route("unknown-kind")[0], "claude");
        // every kind fails over across all four agents
        for (kind, r) in ROUTES {
            assert_eq!(r.len(), 4, "{kind} routes all agents");
        }

        let avail = ["claude", "codex", "cursor", "antigravity"];
        assert_eq!(pick_agent("code", &avail, &[], &[]), Some("cursor"));
        assert_eq!(pick_agent("code", &avail, &["cursor".into()], &[]), Some("codex"));
        assert_eq!(
            pick_agent("code", &avail, &["cursor".into(), "codex".into()], &[]),
            Some("claude")
        );
        assert_eq!(
            pick_agent(
                "code",
                &avail,
                &["cursor".into(), "codex".into(), "claude".into(), "antigravity".into()],
                &[]
            ),
            None
        );
        // only installed agents are ever picked
        assert_eq!(pick_agent("code", &["antigravity"], &[], &[]), Some("antigravity"));
    }

    /// An agent on limit cooldown is routed around while alternatives exist —
    /// and still used when it is the only one left, so a cooldown can never
    /// stall a task the way a hard block would.
    #[test]
    fn cooldown_steers_routing_without_blocking() {
        let avail = ["claude", "codex", "cursor", "antigravity"];
        let cool = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        assert_eq!(pick_agent("code", &avail, &[], &cool(&["cursor"])), Some("codex"));
        assert_eq!(
            pick_agent("code", &avail, &[], &cool(&["cursor", "codex"])),
            Some("claude")
        );
        // everyone is cooling: the best candidate still runs
        assert_eq!(
            pick_agent(
                "code",
                &avail,
                &[],
                &cool(&["cursor", "codex", "claude", "antigravity"])
            ),
            Some("cursor")
        );
        // cooling never resurrects an agent that was already tried
        assert_eq!(
            pick_agent("code", &["cursor"], &["cursor".into()], &cool(&["cursor"])),
            None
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

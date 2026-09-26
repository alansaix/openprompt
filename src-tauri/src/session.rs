//! Agent Mode sessions: one chat, one connected CLI, Plan or Build.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use tauri::Emitter;

use crate::store::now_ms;

/// Unique phrase in every Build-mode session ask sent to a connected CLI.
pub const SESSION_BUILD_ASK_HEAD: &str =
    "Build mode: you may read, edit, and run commands to complete the request.";
/// Unique phrase in every Plan-mode session ask sent to a connected CLI.
pub const SESSION_PLAN_ASK_HEAD: &str =
    "Plan mode: investigate and answer. Do not create, edit, or delete any file. Read-only commands are fine.";

const EVENT: &str = "agent-session";
const HISTORY_CHARS: usize = 12_000;

static RUNNING: AtomicBool = AtomicBool::new(false);
static SEQ: AtomicU64 = AtomicU64::new(1);
static LIVE: Mutex<Option<LivePtr>> = Mutex::new(None);

struct LivePtr {
    session_id: String,
    project_id: String,
}

fn new_id(prefix: &str) -> String {
    format!(
        "{prefix}{}-{}",
        now_ms(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

fn live_lock() -> std::sync::MutexGuard<'static, Option<LivePtr>> {
    LIVE.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

pub fn cancel() {
    crate::acp::abort_now();
}

pub fn new_chat() -> Result<(), String> {
    if RUNNING.load(Ordering::SeqCst) {
        return Err("A task is running - stop it before starting a new chat.".into());
    }
    *live_lock() = None;
    Ok(())
}

/// Make this session the one the next prompt continues, if none is running.
pub fn resume(project_id: &str, session_id: &str) -> Result<Value, String> {
    if RUNNING.load(Ordering::SeqCst) {
        return Err("Stop the running task before continuing another chat.".into());
    }
    let snap = get(session_id)?;
    if snap["projectId"].as_str() != Some(project_id) {
        return Err("That chat belongs to another project.".into());
    }
    *live_lock() = Some(LivePtr {
        session_id: session_id.to_string(),
        project_id: project_id.to_string(),
    });
    Ok(snap)
}

pub fn live_snapshot() -> Option<Value> {
    let id = live_lock().as_ref()?.session_id.clone();
    get(&id).ok()
}

pub fn list(project_id: &str) -> Result<Vec<Value>, String> {
    let conn = crate::db::open()?;
    let mut stmt = conn
        .prepare(
            "SELECT id, folder, title, mode, cli, created_at, updated_at
             FROM agent_sessions WHERE project_id = ?1
             ORDER BY updated_at DESC",
        )
        .map_err(err)?;
    let rows = stmt
        .query_map(params![project_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
            ))
        })
        .map_err(err)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, folder, title, mode, cli, created_at, updated_at) = row.map_err(err)?;
        let goal = first_user_text(&conn, &id).unwrap_or_default();
        out.push(json!({
            "id": id,
            "at": updated_at,
            "goal": if goal.is_empty() { title.clone() } else { goal },
            "title": title,
            "mode": mode,
            "cli": cli,
            "folder": folder,
            "createdAt": created_at,
            "updatedAt": updated_at,
        }));
    }
    Ok(out)
}

pub fn get(session_id: &str) -> Result<Value, String> {
    let conn = crate::db::open()?;
    load(&conn, session_id)
}

pub fn delete(session_id: &str) -> Result<(), String> {
    if live_lock()
        .as_ref()
        .is_some_and(|l| l.session_id == session_id)
        && RUNNING.load(Ordering::SeqCst)
    {
        return Err("Stop the running task before deleting this chat.".into());
    }
    let conn = crate::db::open()?;
    let project_id: String = conn
        .query_row(
            "SELECT project_id FROM agent_sessions WHERE id = ?1",
            params![session_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(err)?
        .ok_or_else(|| "Chat not found.".to_string())?;
    conn.execute(
        "DELETE FROM agent_messages WHERE session_id = ?1",
        params![session_id],
    )
    .map_err(err)?;
    conn.execute(
        "DELETE FROM agent_sessions WHERE id = ?1",
        params![session_id],
    )
    .map_err(err)?;
    if live_lock()
        .as_ref()
        .is_some_and(|l| l.session_id == session_id)
    {
        *live_lock() = None;
    }
    crate::context::forget_indexed(
        &conn,
        &project_id,
        &[crate::context::chat_path(&session_id)],
    );
    Ok(())
}

pub fn rename(session_id: &str, title: &str) -> Result<String, String> {
    let title = title.trim();
    let conn = crate::db::open()?;
    let next = if title.is_empty() {
        first_user_text(&conn, session_id).unwrap_or_else(|| "New chat".into())
    } else {
        title.to_string()
    };
    conn.execute(
        "UPDATE agent_sessions SET title = ?1, updated_at = ?2 WHERE id = ?3",
        params![next, now_ms() as i64, session_id],
    )
    .map_err(err)?;
    Ok(next)
}

pub fn set_mode(session_id: &str, mode: &str) -> Result<(), String> {
    let mode = normalize_mode(mode)?;
    let conn = crate::db::open()?;
    conn.execute(
        "UPDATE agent_sessions SET mode = ?1, updated_at = ?2 WHERE id = ?3",
        params![mode, now_ms() as i64, session_id],
    )
    .map_err(err)?;
    Ok(())
}

pub fn set_cli(session_id: &str, cli: &str) -> Result<(), String> {
    let cli = cli.trim();
    if cli.is_empty() {
        return Err("Pick a connected agent.".into());
    }
    let conn = crate::db::open()?;
    conn.execute(
        "UPDATE agent_sessions SET cli = ?1, updated_at = ?2 WHERE id = ?3",
        params![cli, now_ms() as i64, session_id],
    )
    .map_err(err)?;
    Ok(())
}

pub fn clear_project(project_id: &str) -> Result<usize, String> {
    if live_lock()
        .as_ref()
        .is_some_and(|l| l.project_id == project_id)
        && RUNNING.load(Ordering::SeqCst)
    {
        return Err("Stop the running task before clearing chats.".into());
    }
    let conn = crate::db::open()?;
    let n: usize = conn
        .query_row(
            "SELECT COUNT(*) FROM agent_sessions WHERE project_id = ?1",
            params![project_id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let chats: Vec<String> = conn
        .prepare("SELECT id FROM agent_sessions WHERE project_id = ?1")
        .and_then(|mut st| {
            let rows = st.query_map(params![project_id], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<Vec<String>, _>>()
        })
        .unwrap_or_default()
        .into_iter()
        .map(|id| crate::context::chat_path(&id))
        .collect();
    conn.execute(
        "DELETE FROM agent_messages WHERE session_id IN
         (SELECT id FROM agent_sessions WHERE project_id = ?1)",
        params![project_id],
    )
    .map_err(err)?;
    conn.execute(
        "DELETE FROM agent_sessions WHERE project_id = ?1",
        params![project_id],
    )
    .map_err(err)?;
    if live_lock()
        .as_ref()
        .is_some_and(|l| l.project_id == project_id)
    {
        *live_lock() = None;
    }
    crate::context::forget_indexed(&conn, project_id, &chats);
    Ok(n)
}

/// Send a user message. Creates a session when `session_id` is empty and none is live.
pub fn prompt(
    app: tauri::AppHandle,
    project_id: String,
    folder: String,
    text: String,
    session_id: Option<String>,
    mode: Option<String>,
    cli: Option<String>,
) -> Result<Value, String> {
    if project_id.trim().is_empty() || folder.trim().is_empty() {
        return Err(
            "Choose a project first - Agent Mode works inside one project's folders.".into(),
        );
    }
    crate::permissions::require(
        &crate::permissions::project_key(project_id.trim()),
        "read and change files in this project, and let an agent work on it",
    )?;
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("Write a message first.".into());
    }
    let connected = crate::agents::runnable_agents();
    if connected.is_empty() {
        return Err("No agent is connected - connect one in Settings first.".into());
    }
    let healthy = crate::agents::healthy_agents();
    if healthy.is_empty() {
        let why: Vec<String> = connected
            .iter()
            .filter_map(|id| crate::acp::problem_of(id))
            .collect();
        return Err(format!(
            "No connected agent can run right now. {} Fix that, then press Refresh.",
            why.join(" ")
        ));
    }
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
    crate::acp::clear_abort();

    let result = (|| -> Result<String, String> {
        let conn = crate::db::open()?;
        let id = resolve_session(
            &conn,
            &project_id,
            &folder,
            session_id.as_deref(),
            mode.as_deref(),
            cli.as_deref(),
            &healthy,
            &text,
        )?;
        append_message(&conn, &id, "user", &json!([{"type": "text", "text": text}]))?;
        let assistant_id = append_message(&conn, &id, "assistant", &json!([]))?;
        touch(&conn, &id)?;
        *live_lock() = Some(LivePtr {
            session_id: id.clone(),
            project_id: project_id.clone(),
        });
        Ok(format!("{id}\n{assistant_id}"))
    })();

    let (session_id, assistant_id) = match result {
        Ok(pair) => {
            let mut bits = pair.splitn(2, '\n');
            (
                bits.next().unwrap_or_default().to_string(),
                bits.next().unwrap_or_default().to_string(),
            )
        }
        Err(e) => {
            RUNNING.store(false, Ordering::SeqCst);
            return Err(e);
        }
    };

    let mut snap = get(&session_id)?;
    snap["status"] = json!("running");
    publish(&app, &snap);

    let started = json!({ "started": true, "sessionId": session_id.clone() });
    std::thread::spawn(move || {
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_turn(
                &app,
                &project_id,
                &folder,
                &session_id,
                &assistant_id,
                &text,
            );
        }));
        RUNNING.store(false, Ordering::SeqCst);
        if out.is_err() {
            if let Ok(mut snap) = get(&session_id) {
                snap["status"] = json!("error");
                snap["error"] = json!("The run stopped unexpectedly.");
                publish(&app, &snap);
            }
        }
    });
    Ok(started)
}

fn run_turn(
    app: &tauri::AppHandle,
    project_id: &str,
    folder: &str,
    session_id: &str,
    assistant_id: &str,
    goal: &str,
) {
    let conn = match crate::db::open() {
        Ok(c) => c,
        Err(e) => {
            fail(app, session_id, assistant_id, &e);
            return;
        }
    };
    let row = match load_row(&conn, session_id) {
        Ok(r) => r,
        Err(e) => {
            fail(app, session_id, assistant_id, &e);
            return;
        }
    };
    let mode = row.mode.clone();
    let failover = session_failover_on();
    let healthy = crate::agents::healthy_agents();
    let cooling = crate::gateway::cooling();
    let dead = crate::gateway::exhausted();
    let order = cli_failover_order(&row.cli, &healthy, &cooling, &dead, failover);
    if order.is_empty() {
        fail(
            app,
            session_id,
            assistant_id,
            "Every connected agent is out of quota. Wait, or connect another CLI.",
        );
        return;
    }

    let history = match load_messages(&conn, session_id) {
        Ok(ms) => ms,
        Err(e) => {
            fail(app, session_id, assistant_id, &e);
            return;
        }
    };
    let context = crate::context::agent_context(project_id, folder, goal);
    let ask = assemble_prompt(&mode, folder, &context, &history, assistant_id, goal);

    let mut prompt_id = Value::Null;
    if mode == "build" {
        let _ = crate::track::close_open_prompts(&conn, project_id);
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
            let id = conn.last_insert_rowid();
            let _ = crate::track::begin_prompt(&conn, project_id, id);
            let id_s = id.to_string();
            let _ = conn.execute(
                "UPDATE agent_sessions SET prompt_id = ?1 WHERE id = ?2",
                params![id_s, session_id],
            );
            prompt_id = json!(id_s);
            crate::commands::mark_dirty(project_id);
        }
    }

    let kind = if mode == "plan" { "plan" } else { "code" };
    let mut last_err = String::new();
    let mut cancelled = false;
    let mut winner: Option<crate::acp::PromptOut> = None;
    // The CLI (and model) the answer came from, for the prompt's token tally.
    let mut ran_on = String::new();

    crate::live::begin_session(project_id, session_id, order[0]);
    'cli: for cli in order {
        if let Ok(mut snap) = load(&conn, session_id) {
            snap["status"] = json!("running");
            snap["cli"] = json!(cli);
            snap["promptId"] = prompt_id.clone();
            publish(app, &snap);
        }
        crate::live::set_agent(cli);
        let models = family_model_order(cli);
        let last = models.len().saturating_sub(1);
        for (i, model) in models.into_iter().enumerate() {
            let result = if mode == "plan" {
                crate::acp::prompt_agent_task_readonly(cli, folder, &ask, kind, model.as_deref())
            } else {
                crate::acp::prompt_agent_task_on(cli, folder, &ask, kind, model.as_deref())
            };
            match result {
                Ok(out) => {
                    crate::agents::record_success(cli);
                    if cli != row.cli {
                        let _ = conn.execute(
                            "UPDATE agent_sessions SET cli = ?1 WHERE id = ?2",
                            params![cli, session_id],
                        );
                    }
                    ran_on = match &model {
                        Some(m) => format!("{cli}:{m}"),
                        None => cli.to_string(),
                    };
                    winner = Some(out);
                    break 'cli;
                }
                Err(e) if crate::acp::is_cancel(&e) => {
                    cancelled = true;
                    last_err = e;
                    break 'cli;
                }
                Err(e) => {
                    if i == last {
                        crate::agents::record_failure(cli, &e);
                    }
                    if !last_err.is_empty() {
                        last_err.push_str(" / ");
                    }
                    last_err.push_str(&e);
                    // Stay on this CLI for the rest of the family. Other CLIs
                    // only when quota failover is on.
                    if i == last && !failover {
                        break 'cli;
                    }
                }
            }
        }
    }
    let live = crate::live::snapshot().unwrap_or_else(|| json!({}));
    crate::live::end();
    settle_prompt_files(&conn, project_id, &prompt_id, &live);

    match winner {
        Some(out) => {
            if let Some(id) = prompt_id.as_str().and_then(|s| s.parse::<i64>().ok()) {
                let tokens = crate::usage::Tokens {
                    input: out.input_tokens,
                    output: out.output_tokens,
                    requests: 1,
                    ..Default::default()
                };
                let _ = crate::db::set_usage(&conn, id, &tokens, Some(&ran_on));
            }
            let text = pick_answer(&out.text, live["text"].as_str().unwrap_or(""));
            let parts = parts_from_live(&live, &text, None, prompt_id.as_str());
            let _ = conn.execute(
                "UPDATE agent_messages SET parts = ?1 WHERE id = ?2",
                params![parts.to_string(), assistant_id],
            );
            let _ = touch(&conn, session_id);
            if let Ok(mut snap) = load(&conn, session_id) {
                snap["status"] = json!("idle");
                snap["error"] = Value::Null;
                snap["promptId"] = prompt_id;
                publish(app, &snap);
            }
        }
        None => {
            let text = live["text"].as_str().unwrap_or("").to_string();
            let err = if cancelled {
                "Stopped."
            } else {
                last_err.as_str()
            };
            let parts = parts_from_live(&live, &text, Some(err), prompt_id.as_str());
            let _ = conn.execute(
                "UPDATE agent_messages SET parts = ?1 WHERE id = ?2",
                params![parts.to_string(), assistant_id],
            );
            let _ = touch(&conn, session_id);
            if let Ok(mut snap) = load(&conn, session_id) {
                snap["status"] = json!(if cancelled { "cancelled" } else { "error" });
                snap["error"] = json!(err);
                snap["promptId"] = prompt_id;
                publish(app, &snap);
            }
        }
    }
    crate::commands::scan::mark_dirty(project_id);
}

/// Record this turn's files, then close the prompt so later hand edits stay
/// on the Git tab instead of this capture.
fn settle_prompt_files(
    conn: &rusqlite::Connection,
    project_id: &str,
    prompt_id: &Value,
    live: &Value,
) {
    let Some(id) = prompt_id.as_str().and_then(|s| s.parse::<i64>().ok()) else {
        return;
    };
    let files: Vec<String> = live["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let _ = crate::track::settle_prompt_with_paths(conn, project_id, id, &files);
}

fn fail(app: &tauri::AppHandle, session_id: &str, assistant_id: &str, e: &str) {
    if let Ok(conn) = crate::db::open() {
        let parts = json!([{"type": "error", "text": e}]);
        let _ = conn.execute(
            "UPDATE agent_messages SET parts = ?1 WHERE id = ?2",
            params![parts.to_string(), assistant_id],
        );
        if let Ok(mut snap) = load(&conn, session_id) {
            snap["status"] = json!("error");
            snap["error"] = json!(e);
            publish(app, &snap);
        }
    }
}

fn publish(app: &tauri::AppHandle, session: &Value) {
    let _ = app.emit(EVENT, session.clone());
    crate::notch::sessions::pipeline(&notch_task(session));
}

/// Shape an Agent Mode session the way the notch's pipeline listener expects,
/// so the CLI this turn is using lights its ring while it works.
fn notch_task(session: &Value) -> Value {
    let status = session["status"].as_str().unwrap_or("idle");
    let phase = match status {
        "running" => "running",
        "error" => "error",
        _ => "done",
    };
    let cli = session["cli"].as_str().unwrap_or("");
    let running = status == "running";
    let mode = if session["mode"].as_str() == Some("plan") {
        "Plan"
    } else {
        "Build"
    };
    let goal = last_user_text(session)
        .or_else(|| session["title"].as_str().map(str::to_string))
        .unwrap_or_default();
    json!({
        "id": session["id"],
        "phase": phase,
        "projectId": session["projectId"],
        "goal": goal,
        "error": session["error"],
        "startedAt": session["updatedAt"],
        "subtasks": [{
            "status": if running { "running" } else { "done" },
            "agent": cli,
            "title": mode,
        }]
    })
}

fn last_user_text(session: &Value) -> Option<String> {
    let messages = session["messages"].as_array()?;
    messages.iter().rev().find_map(|m| {
        if m["role"] != "user" {
            return None;
        }
        let text = text_of(&m["parts"]);
        (!text.is_empty()).then_some(text)
    })
}

fn resolve_session(
    conn: &rusqlite::Connection,
    project_id: &str,
    folder: &str,
    session_id: Option<&str>,
    mode: Option<&str>,
    cli: Option<&str>,
    healthy: &[&str],
    text: &str,
) -> Result<String, String> {
    if let Some(id) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
        let mut row = load_row(conn, id)?;
        if row.project_id != project_id {
            return Err("That chat belongs to another project.".into());
        }
        if let Some(m) = mode {
            row.mode = normalize_mode(m)?.to_string();
            conn.execute(
                "UPDATE agent_sessions SET mode = ?1 WHERE id = ?2",
                params![row.mode, id],
            )
            .map_err(err)?;
        }
        if let Some(c) = cli.map(str::trim).filter(|s| !s.is_empty()) {
            conn.execute(
                "UPDATE agent_sessions SET cli = ?1 WHERE id = ?2",
                params![c, id],
            )
            .map_err(err)?;
        }
        let _ = conn.execute(
            "UPDATE agent_sessions SET folder = ?1 WHERE id = ?2",
            params![folder, id],
        );
        return Ok(id.to_string());
    }
    let continue_id = live_lock()
        .as_ref()
        .filter(|l| l.project_id == project_id)
        .map(|l| l.session_id.clone());
    if let Some(id) = continue_id {
        return resolve_session(
            conn,
            project_id,
            folder,
            Some(&id),
            mode,
            cli,
            healthy,
            text,
        );
    }
    // No chat to continue: this is a new one.
    crate::policy::check(crate::policy::Rule::CreateChats)?;
    let mode = normalize_mode(mode.unwrap_or("build"))?;
    let cli = cli
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| healthy[0].to_string());
    let id = new_id("s");
    let now = now_ms() as i64;
    conn.execute(
        "INSERT INTO agent_sessions(id, project_id, folder, title, mode, cli, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![id, project_id, folder, title_from(text), mode, cli, now, now],
    )
    .map_err(err)?;
    Ok(id)
}

struct SessionRow {
    project_id: String,
    mode: String,
    cli: String,
}

fn load_row(conn: &rusqlite::Connection, id: &str) -> Result<SessionRow, String> {
    conn.query_row(
        "SELECT project_id, mode, cli FROM agent_sessions WHERE id = ?1",
        params![id],
        |r| {
            Ok(SessionRow {
                project_id: r.get(0)?,
                mode: r.get(1)?,
                cli: r.get(2)?,
            })
        },
    )
    .optional()
    .map_err(err)?
    .ok_or_else(|| "Chat not found.".into())
}

fn load(conn: &rusqlite::Connection, id: &str) -> Result<Value, String> {
    let (project_id, folder, title, mode, cli, prompt_id, created_at, updated_at): (
        String,
        String,
        String,
        String,
        String,
        Option<String>,
        i64,
        i64,
    ) = conn
        .query_row(
            "SELECT project_id, folder, title, mode, cli, prompt_id, created_at, updated_at
             FROM agent_sessions WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()
        .map_err(err)?
        .ok_or_else(|| "Chat not found.".to_string())?;
    let messages = load_messages(conn, id)?;
    Ok(json!({
        "id": id,
        "projectId": project_id,
        "folder": folder,
        "title": title,
        "mode": mode,
        "cli": cli,
        "status": if running()
            && live_lock()
                .as_ref()
                .is_some_and(|l| l.session_id == id)
        {
            "running"
        } else {
            "idle"
        },
        "error": Value::Null,
        "promptId": prompt_id,
        "createdAt": created_at,
        "updatedAt": updated_at,
        "messages": messages,
    }))
}

fn load_messages(conn: &rusqlite::Connection, session_id: &str) -> Result<Vec<Value>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, role, parts, created_at FROM agent_messages
             WHERE session_id = ?1 ORDER BY created_at ASC",
        )
        .map_err(err)?;
    let rows = stmt
        .query_map(params![session_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })
        .map_err(err)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, role, parts, created_at) = row.map_err(err)?;
        let parts: Value = serde_json::from_str(&parts).unwrap_or_else(|_| json!([]));
        out.push(json!({
            "id": id,
            "role": role,
            "parts": parts,
            "createdAt": created_at,
        }));
    }
    Ok(out)
}

fn append_message(
    conn: &rusqlite::Connection,
    session_id: &str,
    role: &str,
    parts: &Value,
) -> Result<String, String> {
    let id = new_id("m");
    conn.execute(
        "INSERT INTO agent_messages(id, session_id, role, parts, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, session_id, role, parts.to_string(), now_ms() as i64],
    )
    .map_err(err)?;
    Ok(id)
}

fn touch(conn: &rusqlite::Connection, session_id: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE agent_sessions SET updated_at = ?1 WHERE id = ?2",
        params![now_ms() as i64, session_id],
    )
    .map_err(err)?;
    Ok(())
}

fn first_user_text(conn: &rusqlite::Connection, session_id: &str) -> Option<String> {
    let parts: String = conn
        .query_row(
            "SELECT parts FROM agent_messages
             WHERE session_id = ?1 AND role = 'user'
             ORDER BY created_at ASC LIMIT 1",
            params![session_id],
            |r| r.get(0),
        )
        .ok()?;
    let parts: Value = serde_json::from_str(&parts).ok()?;
    Some(text_of(&parts)).filter(|s| !s.is_empty())
}

/// Connected CLIs to try this turn: preferred first, skip exhausted quota,
/// cooling last. With failover off, only the first of that list runs.
fn cli_failover_order(
    preferred: &str,
    healthy: &[&'static str],
    cooling: &[String],
    exhausted: &[String],
    failover: bool,
) -> Vec<&'static str> {
    let dead = |id: &str| exhausted.iter().any(|d| d == id);
    let cool = |id: &str| cooling.iter().any(|c| c == id);
    let mut pool: Vec<&'static str> = healthy.iter().copied().filter(|id| !dead(id)).collect();
    if pool.is_empty() {
        return Vec::new();
    }
    if let Some(i) = pool.iter().position(|id| *id == preferred) {
        let id = pool.remove(i);
        pool.insert(0, id);
    }
    if !failover {
        return vec![pool[0]];
    }
    let head = pool[0];
    let rest = &pool[1..];
    let mut out = vec![head];
    out.extend(rest.iter().copied().filter(|id| !cool(id)));
    out.extend(rest.iter().copied().filter(|id| cool(id)));
    out
}

fn session_failover_on() -> bool {
    crate::store::read_store()["settings"]["agentMode"]["failover"]
        .as_bool()
        .unwrap_or(true)
}

/// Vendor family a model id or label belongs to. `None` for Auto / Default.
fn model_family(name: &str) -> Option<&'static str> {
    let n = name.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["claude", "sonnet", "opus", "haiku", "fable"]) {
        Some("claude")
    } else if has(&["gpt", "o1", "o3", "o4", "codex"]) {
        Some("openai")
    } else if n.contains("gemini") {
        Some("gemini")
    } else if n.contains("grok") {
        Some("grok")
    } else {
        None
    }
}

fn cli_family(cli: &str) -> Option<&'static str> {
    match cli {
        "claude" => Some("claude"),
        "codex" => Some("openai"),
        _ => None,
    }
}

/// Models to try on one CLI: the pinned/default first (`None` lets ACP use
/// the binding), then other variants in that family (Sonnet → Fable).
fn family_order(cli: &str, bound: Option<&str>, offered: &[(&str, &str)]) -> Vec<Option<String>> {
    let family = bound.and_then(model_family).or_else(|| cli_family(cli));
    let mut out = vec![None];
    let Some(family) = family else {
        return out;
    };
    for (id, label) in offered {
        if bound == Some(*id) {
            continue;
        }
        if model_family(id) == Some(family) || model_family(label) == Some(family) {
            out.push(Some((*id).to_string()));
        }
    }
    out
}

fn family_model_order(cli: &str) -> Vec<Option<String>> {
    let bound = crate::acp::bound_model(cli);
    let offered = if crate::acp::is_hosted(cli) {
        let listed = crate::acp::offered_models(cli);
        if listed.is_empty() {
            crate::openprompt_agent::models()
        } else {
            listed
        }
    } else {
        crate::acp::offered_models(cli)
    };
    let rows: Vec<(&str, &str)> = offered
        .iter()
        .map(|(id, label)| (id.as_str(), label.as_str()))
        .collect();
    family_order(cli, bound.as_deref(), &rows)
}

fn normalize_mode(mode: &str) -> Result<&'static str, String> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "plan" => Ok("plan"),
        "build" | "" => Ok("build"),
        other => Err(format!("Unknown mode '{other}' - use plan or build.")),
    }
}

fn title_from(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("New chat");
    let words: Vec<&str> = line.split_whitespace().take(8).collect();
    let t = words.join(" ");
    if t.is_empty() {
        "New chat".into()
    } else {
        t
    }
}

fn text_of(parts: &Value) -> String {
    parts
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["type"].as_str() == Some("text"))
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn assemble_prompt(
    mode: &str,
    folder: &str,
    // The project's folders, saved context and matching indexed files.
    context: &str,
    messages: &[Value],
    skip_assistant_id: &str,
    goal: &str,
) -> String {
    let briefing = if mode == "plan" {
        format!("You are working in {folder}. {SESSION_PLAN_ASK_HEAD}")
    } else {
        format!("You are working in {folder}. {SESSION_BUILD_ASK_HEAD}")
    };
    let last_user = messages.iter().rposition(|m| m["role"] == "user");
    let mut history = String::new();
    for (i, m) in messages.iter().enumerate() {
        if m["id"].as_str() == Some(skip_assistant_id) || Some(i) == last_user {
            continue;
        }
        let role = m["role"].as_str().unwrap_or("");
        if role != "user" && role != "assistant" {
            continue;
        }
        let text = text_of(&m["parts"]);
        if text.trim().is_empty() {
            continue;
        }
        let label = if role == "user" { "User" } else { "Assistant" };
        history.push_str(&format!("### {label}\n{text}\n\n"));
    }
    if history.chars().count() > HISTORY_CHARS {
        let skip = history.chars().count() - HISTORY_CHARS;
        history = format!("…\n{}", history.chars().skip(skip).collect::<String>());
    }
    let project = if context.trim().is_empty() {
        String::new()
    } else {
        format!(
            "## Project context (from OpenPrompt)\n\n{}\n\nFor more, the `openprompt` MCP \
             server's `search_project` tool searches every folder of the project, past \
             prompts, notes and agent transcripts.\n\n",
            context.trim()
        )
    };
    // The latest user turn is already in history; still repeat it as the ask.
    format!("{briefing}\n\n{project}## Conversation\n{history}## Message\n{goal}\n")
}

/// Prefer the streamed view when the CLI's final `result` is a shorter stub.
fn pick_answer(final_text: &str, live: &str) -> String {
    let a = final_text.trim();
    let b = live.trim();
    if a.is_empty() {
        return b.to_string();
    }
    if b.is_empty() || a == b {
        return a.to_string();
    }
    if a.contains(b) || a.starts_with(b) {
        return a.to_string();
    }
    if b.contains(a) || b.starts_with(a) {
        return b.to_string();
    }
    if b.len() > a.len() {
        return b.to_string();
    }
    a.to_string()
}

fn parts_from_live(
    live: &Value,
    text: &str,
    error: Option<&str>,
    prompt_id: Option<&str>,
) -> Value {
    let mut parts = Vec::new();
    if let Some(todos) = live["todos"].as_array() {
        for t in todos {
            parts.push(json!({
                "type": "todo",
                "text": t["text"].as_str().unwrap_or(""),
                "status": t["status"].as_str().unwrap_or("pending"),
            }));
        }
    }
    if let Some(tools) = live["tools"].as_array() {
        for t in tools {
            parts.push(json!({
                "type": "tool",
                "id": t["id"],
                "kind": t["kind"],
                "title": t["title"],
                "path": t["path"],
                "status": t["status"],
            }));
        }
    }
    if !text.trim().is_empty() {
        parts.push(json!({ "type": "text", "text": text }));
    }
    if let Some(e) = error.filter(|s| !s.is_empty()) {
        parts.push(json!({ "type": "error", "text": e }));
    }
    if let Some(id) = prompt_id.filter(|s| !s.is_empty()) {
        parts.push(json!({ "type": "prompt", "id": id }));
    }
    json!(parts)
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_take_the_first_words() {
        assert_eq!(title_from("fix the login button"), "fix the login button");
        assert_eq!(
            title_from("one two three four five six seven eight nine"),
            "one two three four five six seven eight"
        );
        assert_eq!(title_from("\n\n  hi  \n"), "hi");
    }

    #[test]
    fn plan_briefing_forbids_edits() {
        let ask = assemble_prompt("plan", "/repo", "", &[], "skip", "how does auth work?");
        assert!(ask.contains("Do not create, edit"));
        assert!(ask.contains("how does auth work?"));
        assert!(ask.contains("/repo"));
    }

    #[test]
    fn build_briefing_allows_edits() {
        let ask = assemble_prompt("build", "/repo", "", &[], "skip", "add a button");
        assert!(ask.contains("you may read, edit"));
        assert!(ask.contains("add a button"));
    }

    /// The project's context sits between the briefing and the conversation,
    /// the briefing still first (capture drops a session ask by it).
    #[test]
    fn project_context_rides_along_when_there_is_any() {
        let context = "## Project folders\n\n- /repo/web\n- /repo/api (working folder)\n";
        let ask = assemble_prompt("build", "/repo/api", context, &[], "skip", "add a button");
        assert!(ask.starts_with("You are working in /repo/api."));
        let at = |s: &str| ask.find(s).unwrap_or_else(|| panic!("{s} missing:\n{ask}"));
        assert!(at("Build mode") < at("## Project context"));
        assert!(at("/repo/web") < at("## Conversation"));
        assert!(ask.contains("search_project"));
        let bare = assemble_prompt("build", "/repo", "  \n", &[], "skip", "add a button");
        assert!(!bare.contains("## Project context"));
    }

    #[test]
    fn failover_puts_preferred_cli_first() {
        assert_eq!(
            cli_failover_order("cursor", &["claude", "cursor", "codex"], &[], &[], true),
            vec!["cursor", "claude", "codex"]
        );
    }

    #[test]
    fn failover_skips_exhausted_and_uses_the_next_cli() {
        assert_eq!(
            cli_failover_order(
                "claude",
                &["claude", "cursor"],
                &[],
                &["claude".into()],
                true
            ),
            vec!["cursor"]
        );
    }

    #[test]
    fn failover_tries_cooling_clis_last() {
        assert_eq!(
            cli_failover_order(
                "claude",
                &["claude", "cursor", "codex"],
                &["cursor".into()],
                &[],
                true
            ),
            vec!["claude", "codex", "cursor"]
        );
    }

    #[test]
    fn failover_off_stays_on_one_cli() {
        assert_eq!(
            cli_failover_order("cursor", &["claude", "cursor", "codex"], &[], &[], false),
            vec!["cursor"]
        );
    }

    #[test]
    fn exhausted_preferred_still_moves_to_a_connected_cli() {
        assert_eq!(
            cli_failover_order(
                "claude",
                &["claude", "cursor"],
                &[],
                &["claude".into()],
                false
            ),
            vec!["cursor"]
        );
    }

    #[test]
    fn missing_preferred_cli_uses_the_connected_pool() {
        assert_eq!(
            cli_failover_order("missing", &["claude", "cursor"], &[], &[], true),
            vec!["claude", "cursor"]
        );
    }

    #[test]
    fn all_exhausted_means_no_cli() {
        assert!(cli_failover_order(
            "claude",
            &["claude", "cursor"],
            &[],
            &["claude".into(), "cursor".into()],
            true
        )
        .is_empty());
    }

    #[test]
    fn claude_family_covers_sonnet_and_fable() {
        assert_eq!(model_family("claude-sonnet-4"), Some("claude"));
        assert_eq!(
            model_family("claude-fable-5-1-thinking-max"),
            Some("claude")
        );
        assert_eq!(model_family("Sonnet"), Some("claude"));
        assert_eq!(model_family("Fable"), Some("claude"));
        assert_eq!(model_family("gpt-5.4"), Some("openai"));
        assert_eq!(model_family("auto"), None);
    }

    #[test]
    fn selected_claude_model_can_use_other_claude_variants() {
        let offered = [
            ("gpt-5", "GPT 5"),
            ("claude-sonnet-4", "Sonnet"),
            ("claude-fable-5", "Fable"),
        ];
        assert_eq!(
            family_order("cursor", Some("claude-sonnet-4"), &offered),
            vec![None, Some("claude-fable-5".into()),]
        );
        // Picking the Claude CLI is the whole Claude catalog, selected first.
        assert_eq!(
            family_order("claude", Some("claude-sonnet-4"), &offered),
            vec![None, Some("claude-fable-5".into())]
        );
        // No pin on a multi-model CLI stays on that CLI's default only.
        assert_eq!(family_order("cursor", None, &offered), vec![None]);
        // The Claude CLI with no pin still offers every Claude variant.
        assert_eq!(
            family_order("claude", None, &offered),
            vec![
                None,
                Some("claude-sonnet-4".into()),
                Some("claude-fable-5".into()),
            ]
        );
    }

    #[test]
    fn pick_answer_keeps_the_longer_stream() {
        assert_eq!(pick_answer("", "hello"), "hello");
        assert_eq!(pick_answer("hello", ""), "hello");
        assert_eq!(
            pick_answer("Short.", "Full answer with details and a list."),
            "Full answer with details and a list."
        );
        assert_eq!(
            pick_answer("Hello world, this is the full writeup.", "Hello world"),
            "Hello world, this is the full writeup."
        );
    }

    #[test]
    fn parts_carry_the_turn_prompt_id() {
        let parts = parts_from_live(&json!({}), "hi", None, Some("42"));
        let arr = parts.as_array().unwrap();
        assert_eq!(arr.last().unwrap()["type"], "prompt");
        assert_eq!(arr.last().unwrap()["id"], "42");
    }

    #[test]
    fn notch_payload_marks_the_cli_running() {
        let snap = json!({
            "id": "s1",
            "status": "running",
            "cli": "cursor",
            "mode": "build",
            "projectId": "p",
            "title": "add a button",
            "updatedAt": 1,
            "error": Value::Null,
            "messages": [{"role": "user", "parts": [{"type": "text", "text": "add a button"}]}]
        });
        let t = notch_task(&snap);
        assert_eq!(t["id"], "s1");
        assert_eq!(t["phase"], "running");
        assert_eq!(t["subtasks"][0]["agent"], "cursor");
        assert_eq!(t["subtasks"][0]["status"], "running");
        assert_eq!(t["goal"], "add a button");
        let done = notch_task(&json!({
            "id": "s1",
            "status": "idle",
            "cli": "cursor",
            "mode": "build",
            "messages": []
        }));
        assert_eq!(done["phase"], "done");
        assert_eq!(done["subtasks"][0]["status"], "done");
    }
}

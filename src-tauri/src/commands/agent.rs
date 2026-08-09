//! Coding-agent setup: detect the CLIs on this machine, connect many, drop one.
//!
//! Each connection is validated by the real ACP handshake (see [`crate::acp`])
//! and only then persisted, so a stored binding always means "this worked".
//! The connected set is the universal roster for Enhance, Commit and Agent Mode.

use serde_json::{json, Value};

use crate::store::{read_store, write_store};

/// What the Settings page shows: what is installed, what is bound, and what
/// would run. Cheap enough to call on every render — one `--version` per CLI.
#[tauri::command(async)]
pub fn acp_status() -> Value {
    crate::acp::detect_fresh()
}

/// Add (or refresh) one agent in the connected roster: run the ACP handshake
/// against `command` (or whatever discovery finds), and merge it into
/// `settings.agents` only if the agent answered. Connecting B never disconnects A.
#[tauri::command(async)]
pub fn acp_bind(agent: Option<String>, command: Option<String>) -> Result<Value, String> {
    let binding = crate::acp::check(agent.as_deref(), command.as_deref())?;
    let id = binding["agentId"].as_str().unwrap_or("").to_string();
    let mut store = read_store();
    let mut list = current_agents(&store);
    if let Some(i) = list.iter().position(|b| b["agentId"].as_str() == Some(id.as_str())) {
        list[i] = binding;
    } else {
        list.push(binding);
    }
    store["settings"]["agents"] = Value::Array(list);
    // legacy single-binding keys must not win on the next read
    if let Some(s) = store["settings"].as_object_mut() {
        s.remove("agent");
        s.remove("claude");
    }
    write_store(&store)?;
    Ok(crate::acp::detect_fresh())
}

/// Disconnect one agent (or every agent when `agent` is omitted). Enhance,
/// Commit and Agent Mode all stop using whoever was removed; with an empty
/// roster those jobs fall through to OpenPrompt cloud.
#[tauri::command(async)]
pub fn acp_unbind(agent: Option<String>) -> Result<Value, String> {
    let mut store = read_store();
    let mut list = current_agents(&store);
    if let Some(id) = agent.as_deref().filter(|s| !s.is_empty()) {
        list.retain(|b| b["agentId"].as_str() != Some(id));
    } else {
        list.clear();
    }
    store["settings"]["agents"] = Value::Array(list);
    if let Some(s) = store["settings"].as_object_mut() {
        s.remove("agent");
        s.remove("claude");
    }
    write_store(&store)?;
    Ok(crate::acp::detect_fresh())
}

/// The multi-connect list, or a one-element vec migrated from the legacy
/// singular `settings.agent` / `settings.claude`.
fn current_agents(store: &Value) -> Vec<Value> {
    if let Some(arr) = store["settings"]["agents"].as_array() {
        return arr.clone();
    }
    for key in ["agent", "claude"] {
        let v = &store["settings"][key];
        if v.is_object() && v["command"].is_string() {
            return vec![v.clone()];
        }
    }
    vec![]
}

// ---- Agent Mode: the collaborative pipeline (see crate::agents) ----

/// Everything the Agent Mode view needs on open: the running/last task, which
/// agents can take part, the routing table, and the OpenViking context state.
/// Pass `refresh: true` when the user hits Refresh — busts cached provider
/// quotas so usage gauges re-read from disk/API.
#[tauri::command(async)]
pub fn agent_mode_status(project_id: String, refresh: Option<bool>) -> Value {
    if refresh == Some(true) {
        crate::gateway::invalidate_usage_cache();
    }
    crate::agents::status(&project_id)
}

/// Start a pipeline run for one task. Returns immediately; progress streams on
/// the `agent-pipeline` event as the plan, hand-offs and failovers happen.
#[tauri::command(async)]
pub fn agent_run_task(
    app: tauri::AppHandle,
    project_id: String,
    folder: String,
    goal: String,
) -> Result<Value, String> {
    crate::agents::start(app, project_id, folder, goal)?;
    Ok(json!({ "started": true }))
}

/// Stop the running pipeline at the next sub-task boundary. Finished sub-task
/// results are kept and still committed to the OpenViking store.
#[tauri::command(async)]
pub fn agent_cancel_task() -> Value {
    crate::agents::cancel();
    json!({ "cancelled": true })
}

/// Forget the project's persisted agent context (the viking:// session tree).
#[tauri::command(async)]
pub fn agent_clear_context(project_id: String) -> Result<Value, String> {
    let cleared = crate::agents::clear_context(&project_id)?;
    Ok(json!({ "cleared": cleared }))
}

/// Drop one saved agent task from the project's context store.
#[tauri::command(async)]
pub fn agent_delete_context_task(project_id: String, task_id: String) -> Result<Value, String> {
    let ts: i64 = task_id
        .parse()
        .map_err(|_| "Invalid task id.".to_string())?;
    crate::agents::delete_context_task(&project_id, ts)?;
    Ok(json!({ "deleted": true }))
}

/// Rewrite an Agent Mode composer draft — the tray's Smart Enhance, in-app.
/// Returns the enhanced text; the composer replaces the draft with it.
#[tauri::command(async)]
pub fn agent_enhance_draft(
    project_id: String,
    folder: String,
    text: String,
) -> Result<Value, String> {
    let out = crate::enhance::enhance_chat_draft(&project_id, &folder, &text)?;
    Ok(json!({ "text": out }))
}

/// Start a fresh conversation: drop the in-memory task so the view is empty.
/// The persisted OpenViking context is kept — new chat, same project memory.
#[tauri::command(async)]
pub fn agent_new_chat() -> Result<Value, String> {
    crate::agents::new_chat()?;
    Ok(json!({ "cleared": true }))
}

// ---- rtk, the token saver (see crate::rtk) ----

/// Token-saver state for the Agent Mode card: installed, version, on, savings.
#[tauri::command(async)]
pub fn rtk_status() -> Value {
    crate::rtk::status()
}

/// Install rtk hooks for every connected agent. `folder` is the project
/// folder, needed for the project-scoped integrations (Antigravity).
#[tauri::command(async)]
pub fn rtk_enable(folder: Option<String>) -> Result<Value, String> {
    crate::rtk::enable(folder.as_deref())
}

/// Remove the global rtk hooks and turn the card back off.
#[tauri::command(async)]
pub fn rtk_disable() -> Result<Value, String> {
    crate::rtk::disable()
}

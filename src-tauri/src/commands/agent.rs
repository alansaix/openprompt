//! Detect and connect coding-agent CLIs (ACP handshake before persist).

use serde_json::{json, Value};

/// What the Settings page shows: what is installed, what is bound, and what would run. Cheap enough to call on every render - one `--version` per CLI.
#[tauri::command(async)]
pub fn acp_status() -> Value {
    crate::acp::detect_fresh()
}

/// Add (or refresh) one agent in the connected roster: run the ACP handshake
#[tauri::command(async)]
pub fn acp_bind(agent: Option<String>, command: Option<String>) -> Result<Value, String> {
    // Connecting starts that CLI on this machine, under the user's own account
    // with that vendor, and lets it read and edit project folders. That is a
    // permission, not a preference.
    if let Some(id) = agent.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        crate::permissions::require(
            &format!("cli:{id}"),
            "start this coding agent on your machine and give it your project folders",
        )?;
    }
    let binding = crate::acp::check(agent.as_deref(), command.as_deref())?;
    let id = binding["agentId"].as_str().unwrap_or("").to_string();
    // Hosted OpenPrompt follows the plan - nothing to persist, and Connect is
    // not a real action. Returning the live roster is enough if anything still
    // calls this.
    if crate::acp::is_hosted(&id) {
        return Ok(crate::acp::detect_fresh());
    }
    crate::store::update(|store| {
    let mut list = current_agents(store);
    if let Some(i) = list.iter().position(|b| b["agentId"].as_str() == Some(id.as_str())) {
        // Reconnecting rewrites the binding; the model the user picked is
        // theirs, not handshake output, so it survives - unless the agent
        // stopped offering it.
        let mut binding = binding;
        let keep = list[i]["model"].clone();
        let offered = binding["models"]
            .as_array()
            .is_some_and(|ms| ms.iter().any(|m| m["id"] == keep));
        if offered {
            binding["model"] = keep;
        }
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
    Ok(())
    })?;
    Ok(crate::acp::detect_fresh())
}

/// Disconnect one agent (or every agent when `agent` is omitted).
#[tauri::command(async)]
pub fn acp_unbind(agent: Option<String>) -> Result<Value, String> {
    if agent.as_deref().is_some_and(crate::acp::is_hosted) {
        return Ok(crate::acp::detect_fresh());
    }
    crate::store::update(|store| {
        let mut list = current_agents(store);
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
        Ok(())
    })?;
    Ok(crate::acp::detect_fresh())
}

/// Point one connected CLI at a model it offered at connect time. An empty
/// `model` hands the choice back to the CLI's own default.
#[tauri::command(async)]
pub fn acp_set_model(agent: String, model: String) -> Result<Value, String> {
    crate::store::update(|store| {
        let mut list = current_agents(store);
        let i = list
            .iter()
            .position(|b| b["agentId"].as_str() == Some(agent.as_str()))
            .ok_or("That agent isn't connected.")?;
        list[i]["model"] = json!(model.trim());
        store["settings"]["agents"] = Value::Array(list);
        Ok(())
    })?;
    Ok(crate::acp::detect_fresh())
}

/// The multi-connect list, or a one-element vec migrated from the legacy singular `settings.agent` / `settings.claude`.
fn current_agents(store: &Value) -> Vec<Value> {
    let raw = if let Some(arr) = store["settings"]["agents"].as_array() {
        arr.clone()
    } else {
        let mut found = Vec::new();
        for key in ["agent", "claude"] {
            let v = &store["settings"][key];
            if v.is_object() && v["command"].is_string() {
                found = vec![v.clone()];
                break;
            }
        }
        found
    };
    raw.into_iter()
        .filter(|b| !b["agentId"].as_str().is_some_and(crate::acp::is_hosted))
        .collect()
}

// ---- Agent Mode: the collaborative pipeline (see crate::agents) ----

/// Everything the Agent Mode view needs on open: the running/last task, which
#[tauri::command(async)]
pub fn agent_mode_status(project_id: String, refresh: Option<bool>) -> Value {
    if refresh == Some(true) {
        crate::gateway::invalidate_usage_cache();
        crate::account::snapshot(true);
    } else {
        crate::account::sync();
    }
    crate::agents::status(&project_id)
}

/// Start a pipeline run for one task. Returns immediately; progress streams on the `agent-pipeline` event as the plan, hand-offs and failovers happen.
#[tauri::command(async)]
pub fn agent_run_task(
    app: tauri::AppHandle,
    project_id: String,
    folder: String,
    goal: String,
) -> Result<Value, String> {
    crate::account::sync();
    crate::agents::start(app, project_id, folder, goal)?;
    Ok(json!({ "started": true }))
}

/// Stop the running pipeline at the next sub-task boundary. Finished sub-task results are kept and still committed to the OpenViking store.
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

/// Load one saved task so Agent Mode can show that chat in the detail pane.
#[tauri::command(async)]
pub fn agent_get_context_task(project_id: String, task_id: String) -> Result<Value, String> {
    let ts: i64 = task_id
        .parse()
        .map_err(|_| "Invalid task id.".to_string())?;
    crate::agents::get_context_task(&project_id, ts)
}

/// Rewrite an Agent Mode composer draft - the tray's Smart Enhance, in-app. Returns the enhanced text; the composer replaces the draft with it.
#[tauri::command(async)]
pub fn agent_enhance_draft(
    project_id: String,
    folder: String,
    text: String,
) -> Result<Value, String> {
    crate::account::sync();
    let out = crate::enhance::enhance_chat_draft(&project_id, &folder, &text)?;
    Ok(json!({ "text": out }))
}

/// Start a fresh conversation: drop the in-memory task so the view is empty. The persisted OpenViking context is kept - new chat, same project memory.
#[tauri::command(async)]
pub fn agent_new_chat() -> Result<Value, String> {
    crate::agents::new_chat()?;
    Ok(json!({ "cleared": true }))
}

// ---- the hosted OpenPrompt agent (see crate::openprompt_agent) ----

/// Which Bedrock model backs each agent mode on this account, plus the catalog
/// to choose from and the account's agent-token allowance. Read from the API, so
/// desktop and web always show the same answer.
#[tauri::command(async)]
pub fn openprompt_agent_config() -> Result<Value, String> {
    // The allowance shown here comes from the plan in the caller's token, and
    // Cognito only writes attributes into a token when it mints one - so mint
    // one first rather than reporting an hour-old limit. Bursts are coalesced
    // (see auth::refresh_id_token), so this is free when the Plan card on the
    // same page has just done it.
    crate::auth::refresh_id_token();
    crate::openprompt_agent::config()
}

/// Point one or more modes at a different model: `{"code":"nova-pro"}`. The
/// choice is stored on the account, not on this machine.
#[tauri::command(async)]
pub fn openprompt_agent_set_model(
    mode: Option<String>,
    model: Option<String>,
    patch: Option<Value>,
) -> Result<Value, String> {
    let body = match patch {
        Some(p) => p,
        None => match (mode, model) {
            (Some(mode), Some(model)) => json!({ mode: model }),
            _ => return Err("Need a mode and model, or a patch.".into()),
        },
    };
    crate::openprompt_agent::set_config(&body)
}

// ---- rtk, the token saver (see crate::rtk) ----

/// Token-saver state for the Agent Mode card: installed, version, on, savings.
#[tauri::command(async)]
pub fn rtk_status() -> Value {
    crate::rtk::status()
}

/// Install rtk hooks for every connected agent. `folder` is the project folder, needed for the project-scoped integrations (Antigravity).
#[tauri::command(async)]
pub fn rtk_enable(folder: Option<String>) -> Result<Value, String> {
    crate::rtk::enable(folder.as_deref())
}

/// Remove the global rtk hooks and turn the card back off.
#[tauri::command(async)]
pub fn rtk_disable() -> Result<Value, String> {
    crate::rtk::disable()
}

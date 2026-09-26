//! Detect and connect coding-agent CLIs (ACP handshake before persist).

use serde_json::{json, Value};

use crate::policy::Rule;

/// Installed, bound, and how each CLI would start.
#[tauri::command(async)]
pub fn acp_status() -> Value {
    crate::acp::detect_fresh()
}

/// Add or refresh one agent: ACP handshake, then persist.
#[tauri::command(async)]
pub fn acp_bind(agent: Option<String>, command: Option<String>) -> Result<Value, String> {
    crate::policy::check(Rule::ConnectAgents)?;
    // Hosted agent: sign-in is the handshake; this flag is the Connect switch.
    if agent
        .as_deref()
        .is_some_and(|id| crate::acp::is_hosted(id.trim()))
    {
        crate::policy::check_agent(crate::openprompt_agent::AGENT_ID)?;
        if !crate::openprompt_agent::available() {
            return Err(
                "Sign in to OpenPrompt first - the OpenPrompt agent runs on your account.".into(),
            );
        }
        crate::openprompt_agent::set_enabled(true)?;
        crate::notch::notch_refresh();
        return Ok(crate::acp::detect_fresh());
    }
    // Connecting a CLI is a permission, not a preference.
    if let Some(id) = agent.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        crate::permissions::require(
            &format!("cli:{id}"),
            "start this coding agent on your machine and give it your project folders",
        )?;
    }
    let binding = crate::acp::check(agent.as_deref(), command.as_deref())?;
    let id = binding["agentId"].as_str().unwrap_or("").to_string();
    crate::policy::check_agent(&id)?;
    crate::store::update(|store| {
        let mut list = current_agents(store);
        if let Some(i) = list
            .iter()
            .position(|b| b["agentId"].as_str() == Some(id.as_str()))
        {
            // Keep the user's model pick unless the agent no longer offers it.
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
        crate::openprompt_agent::set_enabled(false)?;
        crate::notch::notch_refresh();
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

/// Point a connected CLI at a model; empty `model` restores the CLI default.
#[tauri::command(async)]
pub fn acp_set_model(agent: String, model: String) -> Result<Value, String> {
    crate::policy::check(Rule::ConnectAgents)?;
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

/// Connected agents, or a 1-vec migrated from `settings.agent` / `settings.claude`.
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

/// Start a session turn; progress streams on `agent-session`.
/// `stages` / `chat` are ignored: Agent Mode is Plan or Build on one CLI.
#[tauri::command(async)]
pub fn agent_run_task(
    app: tauri::AppHandle,
    project_id: String,
    folder: String,
    goal: String,
    stages: Option<Vec<String>>,
    chat: Option<bool>,
) -> Result<Value, String> {
    crate::account::sync();
    let mode = if chat == Some(true) {
        Some("plan".into())
    } else if stages.as_ref().is_some_and(|s| {
        s.iter().any(|x| x.eq_ignore_ascii_case("plan"))
            && !s.iter().any(|x| x.eq_ignore_ascii_case("build"))
    }) {
        Some("plan".into())
    } else {
        Some("build".into())
    };
    crate::session::prompt(app, project_id, folder, goal, None, mode, None)
}

/// Send a message in an Agent Mode session (creates one when `session_id` is empty).
#[tauri::command(async)]
pub fn agent_session_prompt(
    app: tauri::AppHandle,
    project_id: String,
    folder: String,
    text: String,
    session_id: Option<String>,
    mode: Option<String>,
    cli: Option<String>,
) -> Result<Value, String> {
    crate::account::sync();
    crate::session::prompt(app, project_id, folder, text, session_id, mode, cli)
}

#[tauri::command(async)]
pub fn agent_session_list(project_id: String) -> Result<Vec<Value>, String> {
    crate::session::list(&project_id)
}

#[tauri::command(async)]
pub fn agent_session_get(session_id: String) -> Result<Value, String> {
    crate::session::get(&session_id)
}

#[tauri::command(async)]
pub fn agent_session_set_mode(session_id: String, mode: String) -> Result<Value, String> {
    crate::session::set_mode(&session_id, &mode)?;
    crate::session::get(&session_id)
}

#[tauri::command(async)]
pub fn agent_session_set_cli(session_id: String, cli: String) -> Result<Value, String> {
    crate::session::set_cli(&session_id, &cli)?;
    crate::session::get(&session_id)
}

/// Whether a message would be answered as chat or run as a task, and which
/// stages the task would go through - the same reads Send makes, so the
/// composer can say what will happen before the user presses it.
#[tauri::command]
pub fn agent_classify_goal(goal: String) -> Value {
    json!({
        "chat": crate::agents::is_chat(&goal),
        "stages": crate::agents::infer_stages(&goal),
    })
}

/// Stop the in-flight Agent Mode turn.
#[tauri::command(async)]
pub fn agent_cancel_task() -> Value {
    crate::session::cancel();
    crate::agents::cancel();
    json!({ "cancelled": true })
}

/// Forget the project's persisted agent chats.
#[tauri::command(async)]
pub fn agent_clear_context(project_id: String) -> Result<Value, String> {
    crate::policy::check(Rule::DeleteChats)?;
    let sessions = crate::session::clear_project(&project_id)?;
    let viking = crate::agents::clear_context(&project_id).unwrap_or(0);
    Ok(json!({ "cleared": sessions + viking }))
}

/// Drop one saved agent chat.
#[tauri::command(async)]
pub fn agent_delete_context_task(project_id: String, task_id: String) -> Result<Value, String> {
    crate::policy::check(Rule::DeleteChats)?;
    match crate::session::delete(&task_id) {
        Ok(()) => Ok(json!({ "deleted": true })),
        Err(e) => {
            let id: i64 = task_id.parse().map_err(|_| e.clone())?;
            crate::agents::delete_context_task(&project_id, id)?;
            Ok(json!({ "deleted": true }))
        }
    }
}

/// Rename one saved chat; an empty title goes back to the first message.
#[tauri::command(async)]
pub fn agent_rename_context_task(
    project_id: String,
    task_id: String,
    title: String,
) -> Result<Value, String> {
    let _ = project_id;
    let title = crate::session::rename(&task_id, &title)?;
    Ok(json!({ "title": title }))
}

/// Load one saved session so Agent Mode can show that chat in the detail pane.
#[tauri::command(async)]
pub fn agent_get_context_task(project_id: String, task_id: String) -> Result<Value, String> {
    let _ = project_id;
    crate::session::get(&task_id)
}

/// Reopen a saved chat as the live one so the next message continues its thread.
#[tauri::command(async)]
pub fn agent_resume_chat(
    project_id: String,
    folder: String,
    task_id: String,
) -> Result<Value, String> {
    let _ = folder;
    crate::session::resume(&project_id, &task_id)
}

/// New chat: drop the in-memory session pointer; saved chats stay.
#[tauri::command(async)]
pub fn agent_new_chat() -> Result<Value, String> {
    crate::session::new_chat()?;
    let _ = crate::agents::new_chat();
    Ok(json!({ "cleared": true }))
}

/// Rewrite an Agent Mode composer draft (in-app Smart Enhance).
#[tauri::command(async)]
pub fn agent_enhance_draft(
    project_id: String,
    folder: String,
    text: String,
    // Quick Enhance: the draft alone, no project files.
    quick: Option<bool>,
) -> Result<Value, String> {
    crate::account::sync();
    // A Stop pressed earlier must not cancel this one before it starts.
    crate::acp::clear_abort();
    let out = if quick.unwrap_or(false) {
        crate::enhance::enhance_chat_draft_quick(&text)?
    } else {
        crate::enhance::enhance_chat_draft(&project_id, &folder, &text)?
    };
    Ok(json!({ "text": out }))
}

/// Stop a composer Enhance. The hosted request cannot be interrupted; the
/// composer drops its reply instead.
#[tauri::command(async)]
pub fn agent_cancel_enhance() {
    crate::acp::abort_now();
}

// ---- Team agents: named roles the composer @mentions (see crate::db) ----

/// Every named agent defined for this project - the @ autocomplete list.
#[tauri::command(async)]
pub fn list_team_agents(project_id: String) -> Vec<Value> {
    crate::db::open()
        .map(|c| crate::db::list_team_agents(&c, &project_id))
        .unwrap_or_default()
}

/// Create (no `id`) or update one named agent.
#[tauri::command(async)]
pub fn save_team_agent(
    project_id: String,
    name: String,
    description: String,
    url: Option<String>,
    id: Option<String>,
    // `agent` or `agent:model` this member runs on; empty leaves it automatic.
    model: Option<String>,
) -> Result<Value, String> {
    crate::policy::check(Rule::ManageTeamAgents)?;
    // A remote agent is another app reached over the network.
    if url.as_deref().is_some_and(|u| !u.trim().is_empty()) {
        crate::policy::check(Rule::ConnectApps)?;
    }
    let id = match id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => Some(
            s.parse::<i64>()
                .map_err(|_| "Agent not found".to_string())?,
        ),
        None => None,
    };
    let conn = crate::db::open()?;
    // Editing an existing agent never trips the cap - only adding one more does.
    if id.is_none() {
        if let Some(limit) = crate::account::team_agent_limit() {
            let have = crate::db::list_team_agents(&conn, &project_id).len() as u64;
            if have >= limit {
                return Err(format!(
                    "Your plan keeps up to {limit} agents per project, and you have {have}. \
                     Delete one you're finished with, or upgrade to Pro for unlimited agents."
                ));
            }
        }
    }
    crate::db::save_team_agent(
        &conn,
        id,
        &project_id,
        &name,
        &description,
        url.as_deref().unwrap_or(""),
        model.as_deref().unwrap_or("").trim(),
    )
}

/// Where this project's team agents are reachable as A2A agents. Starting the
/// server is the point: the URLs are real and any A2A client can call them.
#[tauri::command(async)]
pub fn a2a_endpoints(project_id: String) -> Result<Value, String> {
    let roster = crate::db::open()
        .map(|c| crate::db::list_team_agents(&c, &project_id))
        .unwrap_or_default();
    let members: Vec<crate::a2a::Member> = roster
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
    if members.is_empty() {
        return Ok(json!({ "base": "", "agents": [] }));
    }
    let base = crate::a2a::serve(&members)?;
    let agents: Vec<Value> = members
        .iter()
        .map(|m| {
            let url = crate::a2a::card_url(m, &base);
            json!({
                "name": m.name,
                "remote": m.remote_url.is_some(),
                "url": url,
                "card": format!("{url}/.well-known/agent-card.json"),
            })
        })
        .collect();
    Ok(json!({ "base": base, "agents": agents }))
}

/// Smart Enhance for a team agent's role brief - role rules, not task rules.
#[tauri::command(async)]
pub fn enhance_team_agent(
    project_id: String,
    folder: String,
    name: String,
    description: String,
) -> Result<Value, String> {
    crate::account::sync();
    let out = crate::enhance::enhance_role_brief(&project_id, &folder, &name, &description)?;
    Ok(json!({ "text": out }))
}

#[tauri::command(async)]
pub fn delete_team_agent(id: String) -> Result<(), String> {
    crate::policy::check(Rule::ManageTeamAgents)?;
    let id: i64 = id.parse().map_err(|_| "Agent not found".to_string())?;
    crate::db::delete_team_agent(&crate::db::open()?, id)
}

// ---- the hosted OpenPrompt agent (see crate::openprompt_agent) ----

/// Per-mode Bedrock model, catalog, and agent-token allowance.
#[tauri::command(async)]
pub fn openprompt_agent_config() -> Result<Value, String> {
    // Mint first so Cognito attributes (plan/allowance) are current.
    crate::auth::refresh_id_token();
    crate::openprompt_agent::config()
}

/// Point modes at a different model; stored on the account.
#[tauri::command(async)]
pub fn openprompt_agent_set_model(
    mode: Option<String>,
    model: Option<String>,
    patch: Option<Value>,
) -> Result<Value, String> {
    crate::policy::check(Rule::ConnectAgents)?;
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

/// Install rtk hooks for every connected agent.
#[tauri::command(async)]
pub fn rtk_enable(folder: Option<String>) -> Result<Value, String> {
    crate::rtk::enable(folder.as_deref())
}

/// Remove the global rtk hooks and turn the card back off.
#[tauri::command(async)]
pub fn rtk_disable() -> Result<Value, String> {
    crate::rtk::disable()
}

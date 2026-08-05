//! Coding-agent setup: detect the CLIs on this machine, connect one, drop it.
//!
//! The connection is validated by the real ACP handshake (see [`crate::acp`])
//! and only then persisted, so a stored binding always means "this worked".

use serde_json::Value;

use crate::store::{read_store, write_store};

/// What the Settings page shows: what is installed, what is bound, and what
/// would run. Cheap enough to call on every render — one `claude --version`.
#[tauri::command(async)]
pub fn acp_status() -> Value {
    crate::acp::detect_fresh()
}

/// Bind the Claude CLI to the app: run the ACP handshake against `command`
/// (or whatever discovery finds), and persist it only if the agent answered.
///
/// Persisting the *validated* command is what lets later runs skip setup —
/// `acp_status().bound` stays true until the user changes or clears it, and the
/// commit path reads the same stored command without probing anything.
#[tauri::command(async)]
pub fn acp_bind(agent: Option<String>, command: Option<String>) -> Result<Value, String> {
    let binding = crate::acp::check(agent.as_deref(), command.as_deref())?;
    let mut store = read_store();
    store["settings"]["agent"] = binding;
    // the pre-multi-agent key, so a stale one can't win on the next read
    if let Some(s) = store["settings"].as_object_mut() {
        s.remove("claude");
    }
    write_store(&store)?;
    Ok(crate::acp::detect_fresh())
}

/// Disconnect: forget the binding, and with it the commit path's only way to
/// reach Claude. Generating a commit message falls back to the local
/// prompt-based suggestion until the user connects again.
#[tauri::command(async)]
pub fn acp_unbind() -> Result<Value, String> {
    let mut store = read_store();
    if let Some(s) = store["settings"].as_object_mut() {
        s.remove("agent");
        s.remove("claude");
    }
    write_store(&store)?;
    Ok(crate::acp::detect_fresh())
}

// ---- Agent Mode: the collaborative pipeline (see crate::agents) ----

/// Everything the Agent Mode view needs on open: the running/last task, which
/// agents can take part, the routing table, and the OpenViking context state.
#[tauri::command(async)]
pub fn agent_mode_status(project_id: String) -> Value {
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
    Ok(serde_json::json!({ "started": true }))
}

/// Stop the running pipeline at the next sub-task boundary. Finished sub-task
/// results are kept and still committed to the OpenViking store.
#[tauri::command(async)]
pub fn agent_cancel_task() -> Value {
    crate::agents::cancel();
    serde_json::json!({ "cancelled": true })
}

/// Forget the project's persisted agent context (the viking:// session tree).
#[tauri::command(async)]
pub fn agent_clear_context(project_id: String) -> Result<Value, String> {
    let cleared = crate::agents::clear_context(&project_id)?;
    Ok(serde_json::json!({ "cleared": cleared }))
}

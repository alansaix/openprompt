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

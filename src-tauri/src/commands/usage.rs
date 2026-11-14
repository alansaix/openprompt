//! The Usage tab: AI tool usage across a project, per branch - and its sync
//! to openprompt.tech.

use serde_json::Value;

/// Every prompt of the project with its tokens, file changes and the commit
/// that carried them, plus each repository's branches - what the Usage tab
/// slices by tool, branch and time range.
#[tauri::command(async)]
pub fn get_usage(project_id: String) -> Result<Value, String> {
    let conn = crate::db::open()?;
    Ok(crate::usage::report(&conn, &project_id))
}

/// Whether usage syncs to openprompt.tech, when it last did, and why it failed if it did.
#[tauri::command(async)]
pub fn usage_sync_status() -> Value {
    crate::usage_sync::status()
}

/// Turn syncing on or off. Off keeps what the website already has.
#[tauri::command(async)]
pub fn usage_sync_set(on: bool) -> Result<Value, String> {
    if !on {
        // the team's view of its usage is monitoring too
        crate::policy::check(crate::policy::Rule::ChangeCapture)?;
    }
    crate::usage_sync::set_enabled(on)?;
    if on {
        // whatever piled up while it was off
        crate::usage_sync::changed();
    }
    Ok(crate::usage_sync::status())
}

/// Start over on this device: usage counts from now, here and in what syncs,
/// and what this device synced to openprompt.tech is deleted. Prompts stay.
#[tauri::command(async)]
pub fn usage_reset() -> Result<Value, String> {
    // erasing what a team owner sees is turning their monitoring off, in part
    crate::policy::check(crate::policy::Rule::ChangeCapture)?;
    crate::usage_sync::reset()
}

/// Sync now, without waiting for a change.
#[tauri::command(async)]
pub fn usage_sync_now() -> Result<Value, String> {
    if !crate::usage_sync::enabled() {
        return Err("Usage sync is off.".into());
    }
    crate::usage_sync::sync()
}

/// Plan and limit windows of each AI tool used on this machine, as its own
/// provider reports them. `refresh` asks the providers again.
#[tauri::command(async)]
pub fn tool_limits(refresh: Option<bool>) -> Value {
    if refresh == Some(true) {
        crate::limits::invalidate_usage_cache();
    }
    crate::limits::rows()
}

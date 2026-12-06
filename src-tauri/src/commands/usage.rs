//! The Usage tab: AI tool usage across a project, per branch.

use serde_json::Value;

/// Every prompt of the project with its tokens, file changes and the commit
/// that carried them, plus each repository's branches - what the Usage tab
/// slices by tool, branch and time range.
#[tauri::command(async)]
pub fn get_usage(project_id: String) -> Result<Value, String> {
    let conn = crate::db::open()?;
    Ok(crate::usage::report(&conn, &project_id))
}

/// Start a project's usage over on this device: its Usage tab counts from
/// now. Its prompts and batches stay.
#[tauri::command(async)]
pub fn usage_reset(project_id: String) -> Result<Value, String> {
    let at = crate::store::now_ms() as i64;
    crate::usage::count_from(&project_id, at)?;
    Ok(serde_json::json!({ "countedFrom": at }))
}

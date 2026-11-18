//! A project's Batches pane: the pit commands, one project at a time (`pit.rs`).
//! None of them reads or runs git.

use serde_json::Value;

fn rows(ids: &[String]) -> Vec<i64> {
    ids.iter().filter_map(|id| id.parse().ok()).collect()
}

/// `pit status` and `pit log`: main, the made batches, and which is current.
#[tauri::command(async)]
pub fn pit_status(project_id: String) -> Result<Value, String> {
    crate::pit::status(&project_id)
}

/// `pit batch <name>`: make a batch, move `ids` into it, and check it out
/// if `current`.
#[tauri::command(async)]
pub fn pit_create_batch(
    project_id: String,
    title: String,
    ids: Option<Vec<String>>,
    current: bool,
) -> Result<Value, String> {
    crate::pit::create(
        &project_id,
        &title,
        &rows(&ids.unwrap_or_default()),
        current,
    )
}

/// `pit checkout <batch>`: the batch new prompts join. No `batch_id` is main.
#[tauri::command(async)]
pub fn pit_checkout(project_id: String, batch_id: Option<String>) -> Result<(), String> {
    crate::pit::checkout(&project_id, batch_id.as_deref())
}

/// `pit commit`: the batch's prompts that are in no commit yet, under one
/// message. No `batch_id` is main. Nothing is committed in git.
#[tauri::command(async)]
pub fn pit_commit(
    project_id: String,
    batch_id: Option<String>,
    message: String,
) -> Result<Value, String> {
    crate::pit::commit(&project_id, batch_id.as_deref(), &message)
}

/// Undo a commit. Its prompts are in no commit again.
#[tauri::command(async)]
pub fn pit_undo_commit(commit_id: String) -> Result<usize, String> {
    crate::pit::undo_commit(&commit_id)
}

/// Move prompts into a batch of their project. No `batch_id` is main.
#[tauri::command(async)]
pub fn pit_move_to_batch(
    project_id: String,
    ids: Vec<String>,
    batch_id: Option<String>,
) -> Result<usize, String> {
    crate::pit::move_to_batch(&project_id, &rows(&ids), batch_id.as_deref())
}

/// Delete a made batch. Its prompts go back to main.
#[tauri::command(async)]
pub fn pit_delete_batch(batch_id: String) -> Result<usize, String> {
    crate::pit::delete(&batch_id)
}

/// `pit push`: send the project to Pithub. It pushes no code.
#[tauri::command(async)]
pub fn pit_push(project_id: String) -> Result<Value, String> {
    crate::pit::push(&project_id)
}

/// `pit fetch`: what the account's other devices pushed for the project.
#[tauri::command(async)]
pub fn pit_fetch(project_id: String) -> Result<Value, String> {
    crate::pit::fetch(&project_id)
}

/// `pit show`: one batch with its prompts, files and usage. No `batch_id` is main.
#[tauri::command(async)]
pub fn pit_show(project_id: String, batch_id: Option<String>) -> Result<Value, String> {
    crate::pit::show(&project_id, batch_id.as_deref())
}

/// Move prompts to another project. Returns how many moved.
#[tauri::command(async)]
pub fn pit_move_prompts(ids: Vec<String>, project_id: String) -> Result<usize, String> {
    crate::pit::move_prompts(&rows(&ids), &project_id)
}

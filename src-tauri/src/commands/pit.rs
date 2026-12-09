//! A project's Batches pane: the pit commands, one project at a time (`pit.rs`).
//! None of them reads or runs git.

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

/// Heard by every window when a batch was made, switched or deleted, so an
/// open Batches pane follows a switch made in the notch. The payload is the
/// project, or null when the command did not name one.
const CHANGED: &str = "pit-changed";

fn rows(ids: &[String]) -> Vec<i64> {
    ids.iter().filter_map(|id| id.parse().ok()).collect()
}

/// After a command that changed which batches there are or which is current.
fn changed(app: &AppHandle, project: Option<&str>) {
    crate::notch::batches_changed();
    let _ = app.emit(CHANGED, project);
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
    app: AppHandle,
    project_id: String,
    title: String,
    ids: Option<Vec<String>>,
    current: bool,
) -> Result<Value, String> {
    let made = crate::pit::create(
        &project_id,
        &title,
        &rows(&ids.unwrap_or_default()),
        current,
    )?;
    changed(&app, Some(project_id.as_str()));
    Ok(made)
}

/// `pit checkout <batch>`: the batch new prompts join. No `batch_id` is main.
#[tauri::command(async)]
pub fn pit_checkout(
    app: AppHandle,
    project_id: String,
    batch_id: Option<String>,
) -> Result<(), String> {
    crate::pit::checkout(&project_id, batch_id.as_deref())?;
    changed(&app, Some(project_id.as_str()));
    Ok(())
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

/// A message for `pit commit`: written by the model on Pithub from the
/// batch's prompts in no commit yet and the lines they changed, or the first
/// of those prompts when Pithub does not answer. No `batch_id` is main.
#[tauri::command(async)]
pub fn pit_suggest_commit(project_id: String, batch_id: Option<String>) -> Result<Value, String> {
    let (prompts, diff) = crate::pit::commit_brief(&project_id, batch_id.as_deref())?;
    if prompts.is_empty() {
        return Err("Nothing to commit: every prompt of this batch is in a commit.".into());
    }
    let reply = |message: String, source: &str, why: &str| json!({ "message": message, "prompts": prompts.len(), "source": source, "error": why });
    match crate::hosted::pit_commit_message(&prompts, &diff) {
        Ok(message) => Ok(reply(message, "api", "")),
        Err(why) => {
            super::log_line(&format!("pit commit: {why}, using the prompts"));
            // The first that has a first line: a prompt copied from another
            // device can come without its text, and an empty message is none.
            match prompts
                .iter()
                .map(|p| super::repo::subject(p))
                .find(|s| !s.is_empty())
            {
                Some(message) => Ok(reply(message, "prompts", &why)),
                None => Err(why),
            }
        }
    }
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
pub fn pit_delete_batch(app: AppHandle, batch_id: String) -> Result<usize, String> {
    let back = crate::pit::delete(&batch_id)?;
    changed(&app, None);
    Ok(back)
}

/// `pit push`: send the project to Pithub. It pushes no code.
#[tauri::command(async)]
pub fn pit_push(project_id: String) -> Result<Value, String> {
    crate::pit::push(&project_id)
}

/// `pit fetch`: what the account's other devices pushed for the project.
#[tauri::command(async)]
pub fn pit_fetch(app: AppHandle, project_id: String) -> Result<Value, String> {
    // Another device's batches may have come with it.
    let got = crate::pit::fetch(&project_id)?;
    changed(&app, Some(project_id.as_str()));
    Ok(got)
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

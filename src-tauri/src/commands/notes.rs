//! Project notes: create, list, save, delete. Context rewrite is best-effort.

use serde_json::Value;

fn parse_id(id: &str) -> Result<i64, String> {
    id.parse().map_err(|_| "Note not found".into())
}

fn refresh(project_id: &str) {
    let _ = crate::context::refresh_context_file_if_present(project_id);
}

#[tauri::command(async)]
pub fn list_notes(project_id: String) -> Vec<Value> {
    crate::db::open()
        .map(|c| crate::db::list_notes(&c, &project_id))
        .unwrap_or_default()
}

#[tauri::command(async)]
pub fn get_note(id: String) -> Result<Value, String> {
    crate::db::get_note(&crate::db::open()?, parse_id(&id)?)
}

#[tauri::command(async)]
pub fn create_note(project_id: String) -> Result<Value, String> {
    let note = crate::db::create_note(&crate::db::open()?, &project_id)?;
    refresh(&project_id);
    Ok(note)
}

#[tauri::command(async)]
pub fn save_note(id: String, title: String, delta: String, text: String) -> Result<Value, String> {
    let note = crate::db::save_note(&crate::db::open()?, parse_id(&id)?, &title, &delta, &text)?;
    if let Some(pid) = note["projectId"].as_str() {
        refresh(pid);
    }
    Ok(note)
}

#[tauri::command(async)]
pub fn rename_note(id: String, title: String) -> Result<Value, String> {
    let note = crate::db::rename_note(&crate::db::open()?, parse_id(&id)?, &title)?;
    if let Some(pid) = note["projectId"].as_str() {
        refresh(pid);
    }
    Ok(note)
}

#[tauri::command(async)]
pub fn delete_note(id: String) -> Result<(), String> {
    let id = parse_id(&id)?;
    let conn = crate::db::open()?;
    let pid = crate::db::get_note(&conn, id)?["projectId"]
        .as_str()
        .unwrap_or("")
        .to_string();
    crate::db::delete_note(&conn, id)?;
    if !pid.is_empty() {
        refresh(&pid);
    }
    Ok(())
}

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
        let nid = parse_id(&id)?;
        sync_note_index(pid, nid, &title, &text);
        refresh(pid);
    }
    Ok(note)
}

#[tauri::command(async)]
pub fn rename_note(id: String, title: String) -> Result<Value, String> {
    let note = crate::db::rename_note(&crate::db::open()?, parse_id(&id)?, &title)?;
    if let Some(pid) = note["projectId"].as_str() {
        let nid = parse_id(&id)?;
        let text = note["text"].as_str().unwrap_or("");
        sync_note_index(pid, nid, &title, text);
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
        crate::context::forget_indexed(&conn, &pid, &[crate::context::note_path(id)]);
    }
    Ok(())
}

fn sync_note_index(project_id: &str, id: i64, title: &str, text: &str) {
    let Ok(conn) = crate::db::open() else {
        return;
    };
    let path = crate::context::note_path(id);
    if text.trim().is_empty() {
        crate::context::forget_indexed(&conn, project_id, &[path]);
        return;
    }
    let heading = if title.trim().is_empty() {
        "Untitled"
    } else {
        title.trim()
    };
    let _ = crate::context::upsert(&conn, project_id, &path, &format!("# {heading}\n{text}\n"));
    crate::commands::scan::mark_dirty(project_id);
}

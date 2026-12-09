//! The project's Skills tab (see `skills.rs`). Each command answers with
//! every skill of the project after it.

use crate::skills::{Skill, SkillInput};
use crate::store::read_store;

/// Skills are not in `get_store` - the window polls that - so the tab asks.
#[tauri::command(async)]
pub fn get_skills(project_id: String) -> Result<Vec<Skill>, String> {
    let store = read_store();
    if !crate::store::project_exists(&store, &project_id) {
        return Err("Project not found".into());
    }
    Ok(crate::skills::all(&store, &project_id))
}

/// Add a skill (no `id`) or change one. Agents get it on their next call; open
/// sessions are told their tool descriptions changed.
#[tauri::command(async)]
pub fn save_skill(project_id: String, skill: SkillInput) -> Result<Vec<Skill>, String> {
    crate::skills::save(&project_id, skill)
}

#[tauri::command(async)]
pub fn delete_skill(project_id: String, skill_id: String) -> Result<Vec<Skill>, String> {
    crate::skills::delete(&project_id, &skill_id)
}

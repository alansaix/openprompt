//! Permission grants stored in settings. Keys: `project:<id>`, `cli:<agentId>`, `ide`.

use serde_json::{json, Value};

use crate::store::{now_ms, read_store};

/// Where the grants live inside `settings`.
const KEY: &str = "permissions";

/// Grant key for one project; removed when the project is deleted.
pub fn project_key(project_id: &str) -> String {
    format!("project:{project_id}")
}

/// True if this grant is currently recorded.
pub fn granted(key: &str) -> bool {
    granted_in(&read_store()["settings"], key)
}

/// Same as [`granted`], but against a settings object (for tests).
pub fn granted_in(settings: &Value, key: &str) -> bool {
    settings[KEY][key]["grantedAt"]
        .as_u64()
        .is_some_and(|at| at > 0)
}

/// Error if `key` is not granted; names `what` for the toast.
pub fn require(key: &str, what: &str) -> Result<(), String> {
    require_in(&read_store()["settings"], key, what)
}

/// Same as [`require`], but against a settings object (for tests).
pub fn require_in(settings: &Value, key: &str, what: &str) -> Result<(), String> {
    if granted_in(settings, key) {
        return Ok(());
    }
    Err(format!(
        "permission-required:{key}: OpenPrompt needs your permission to {what}."
    ))
}

/// Record a grant. Idempotent - re-granting refreshes when, not whether.
pub fn grant(key: &str) -> Result<Value, String> {
    write(key, Some(now_ms()))
}

/// Take a grant back. The next operation that needs it asks again.
pub fn revoke(key: &str) -> Result<Value, String> {
    write(key, None)
}

fn write(key: &str, at: Option<u64>) -> Result<Value, String> {
    let key = key.trim().to_string();
    if key.is_empty() {
        return Err("Which permission?".into());
    }
    // One lock across read+write so a concurrent scan cannot drop the grant.
    crate::store::update(|store| {
        if !store["settings"][KEY].is_object() {
            store["settings"][KEY] = json!({});
        }
        let map = store["settings"][KEY]
            .as_object_mut()
            .ok_or("corrupt permissions")?;
        match at {
            Some(at) => {
                map.insert(key.clone(), json!({ "grantedAt": at }));
            }
            None => {
                map.remove(&key);
            }
        }
        Ok(())
    })?;
    Ok(list())
}

/// Backfill `cli:<id>` for CLIs connected before that grant existed. Runs once.
pub fn backfill_cli_grants() {
    const DONE: &str = "cliGrantsBackfilled";
    let store = read_store();
    if store["settings"][DONE].as_bool() == Some(true) {
        return;
    }
    let bound: Vec<String> = store["settings"]["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .chain([&store["settings"]["agent"], &store["settings"]["claude"]])
        .filter_map(|b| b["agentId"].as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect();
    let _ = crate::store::update(|store| {
        if !store["settings"][KEY].is_object() {
            store["settings"][KEY] = json!({});
        }
        if let Some(map) = store["settings"][KEY].as_object_mut() {
            for id in &bound {
                map.entry(format!("cli:{id}"))
                    .or_insert_with(|| json!({ "grantedAt": now_ms() }));
            }
        }
        store["settings"][DONE] = json!(true);
        Ok(())
    });
}

/// Drop every grant belonging to a project.
pub fn forget_project(project_id: &str) {
    let _ = revoke(&project_key(project_id));
    // Installs from before the two grants were merged carry these as well.
    for legacy in [
        format!("folders:{project_id}"),
        format!("agent:{project_id}"),
    ] {
        let _ = revoke(&legacy);
    }
}

/// Everything granted, for Settings to show and revoke.
pub fn list() -> Value {
    let store = read_store();
    let granted = store["settings"][KEY].clone();
    json!({ "granted": if granted.is_object() { granted } else { json!({}) } })
}


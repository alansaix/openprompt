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

/// Backfill `cli:<id>` for CLIs that were connected before that grant existed.
///
/// A stored binding is written only by Connect, so it is itself the record of
/// consent - but installs from before the per-CLI grant have the binding and no
/// grant, which reads as "not connected" and fails every prompt. Runs once:
/// after that a revoke stays revoked.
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
    for legacy in [format!("folders:{project_id}"), format!("agent:{project_id}")] {
        let _ = revoke(&legacy);
    }
}

/// Everything granted, for Settings to show and revoke.
pub fn list() -> Value {
    let store = read_store();
    let granted = store["settings"][KEY].clone();
    json!({ "granted": if granted.is_object() { granted } else { json!({}) } })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Settings holding exactly these grants, as the store would.
    fn settings(keys: &[&str]) -> Value {
        let mut map = serde_json::Map::new();
        for k in keys {
            map.insert((*k).to_string(), json!({ "grantedAt": 1_700_000_000_000u64 }));
        }
        json!({ KEY: Value::Object(map) })
    }

    #[test]
    fn only_an_explicit_grant_counts() {
        let none = json!({});
        assert!(!granted_in(&none, "ide"), "an empty store grants nothing");
        assert!(require_in(&none, "ide", "watch your IDE").is_err());

        let some = settings(&["ide", "folders:proj-1"]);
        assert!(granted_in(&some, "ide"));
        assert!(granted_in(&some, "folders:proj-1"));
        assert!(require_in(&some, "ide", "watch your IDE").is_ok());
        assert!(!granted_in(&some, "folders:proj-2"));
        assert!(!granted_in(&some, "agent:proj-1"));
        assert!(!granted_in(&some, "folders"));
        assert!(!granted_in(&some, "cli:claude"));
    }

    #[test]
    fn a_malformed_grant_is_not_a_grant() {
        assert!(!granted_in(&json!({ KEY: { "ide": {} } }), "ide"));
        assert!(!granted_in(&json!({ KEY: { "ide": { "grantedAt": 0 } } }), "ide"));
        assert!(!granted_in(&json!({ KEY: { "ide": { "grantedAt": "yes" } } }), "ide"));
        assert!(!granted_in(&json!({ KEY: { "ide": true } }), "ide"));
        assert!(!granted_in(&json!({ KEY: "all" }), "ide"));
    }

    #[test]
    fn a_project_owns_exactly_one_key() {
        assert_eq!(project_key("proj-1"), "project:proj-1");
        let one = settings(&["project:proj-1"]);
        assert!(granted_in(&one, &project_key("proj-1")));
        assert!(!granted_in(&one, &project_key("proj-2")));
        // Legacy folders:/agent: keys do not grant project:.
        let legacy = settings(&["folders:proj-1", "agent:proj-1"]);
        assert!(!granted_in(&legacy, &project_key("proj-1")));
    }

    /// The bug this fixes: three CLIs connected, no `cli:` grants, so Agent Mode
    /// showed them all as disconnected and refused to route to any of them.
    #[test]
    fn a_legacy_binding_is_evidence_of_consent() {
        let legacy = json!({
            "settings": {
                "agents": [
                    { "agentId": "claude", "command": "claude" },
                    { "agentId": "cursor", "command": "cursor-agent" },
                ]
            }
        });
        for id in ["cli:claude", "cli:cursor"] {
            assert!(!granted_in(&legacy["settings"], id), "{id} starts ungranted");
        }
        // …and what the backfill writes is a normal grant.
        let filled = settings(&["cli:claude", "cli:cursor"]);
        assert!(granted_in(&filled, "cli:claude"));
        assert!(granted_in(&filled, "cli:cursor"));
        assert!(!granted_in(&filled, "cli:codex"), "only bound CLIs are backfilled");
    }

    #[test]
    fn a_refusal_says_what_to_do() {
        let msg = require_in(&json!({}), "project:x", "work on this project").unwrap_err();
        assert!(msg.contains("work on this project"), "{msg}");
        assert!(
            msg.starts_with("permission-required:project:x:"),
            "{msg}"
        );
    }
}

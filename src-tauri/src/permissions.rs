//! What the user has agreed to let OpenPrompt do, and the gate that reads it.
//!
//! Four things need asking before they happen, and each is asked once and
//! remembered rather than nagged:
//!
//!  - **`folders:<projectId>`** - read and write inside a project's folders.
//!    Creating, changing and deleting files there is the app's whole job, so
//!    the grant covers all of it and is taken when the project is created.
//!  - **`agent:<projectId>`** - run AI-powered operations against that project.
//!    Separate from folder access on purpose: watching a folder and letting a
//!    model rewrite it are different asks, and Agent Mode needs the second.
//!  - **`cli:<agentId>`** - start a coding-agent CLI on this machine and hand it
//!    a project folder.
//!  - **`ide`** - watch the IDE paths prompts are captured from.
//!
//! The grants live in the settings store, so they survive restarts and are
//! visible and revocable in Settings - which is what makes this a permission
//! rather than a click-through.

use serde_json::{json, Value};

use crate::store::{now_ms, read_store};

/// Where the grants live inside `settings`.
const KEY: &str = "permissions";

/// The prefix of every per-project grant, so revoking a project takes its
/// permissions with it rather than leaving them to authorise the next project
/// that happens to reuse an id.
pub fn project_keys(project_id: &str) -> [String; 2] {
    [format!("folders:{project_id}"), format!("agent:{project_id}")]
}

/// Has the user agreed to this, and not taken it back?
pub fn granted(key: &str) -> bool {
    granted_in(&read_store()["settings"], key)
}

/// The decision itself, over a settings object rather than the store.
///
/// Split out so it can be exercised without writing to the real
/// `~/.openprompt/store.json` - a test that grants itself permissions in the
/// user's own settings is not a test worth having.
pub fn granted_in(settings: &Value, key: &str) -> bool {
    settings[KEY][key]["grantedAt"]
        .as_u64()
        .is_some_and(|at| at > 0)
}

/// The message a blocked operation returns.
///
/// It names the permission in the user's terms rather than the key's, because
/// this reaches a toast: "OpenPrompt needs your permission to …".
pub fn require(key: &str, what: &str) -> Result<(), String> {
    require_in(&read_store()["settings"], key, what)
}

/// The refusal itself, over a settings object. See [`granted_in`].
pub fn require_in(settings: &Value, key: &str, what: &str) -> Result<(), String> {
    if granted_in(settings, key) {
        return Ok(());
    }
    Err(format!(
        "OpenPrompt needs your permission to {what}. Grant it when prompted, or in Settings › Permissions."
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
    // Read and write under one lock. A grant used to be lost whenever another
    // writer - a background scan during an agent run, say - had read the store
    // first and wrote its own copy back afterwards.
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

/// Drop every grant belonging to a project - what deleting one has to do.
pub fn forget_project(project_id: &str) {
    for key in project_keys(project_id) {
        let _ = revoke(&key);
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

    /// Nothing is granted by default, and only the exact key granted counts -
    /// a permission system that answers "yes" to a near-miss is not one.
    #[test]
    fn only_an_explicit_grant_counts() {
        let none = json!({});
        assert!(!granted_in(&none, "ide"), "an empty store grants nothing");
        assert!(require_in(&none, "ide", "watch your IDE").is_err());

        let some = settings(&["ide", "folders:proj-1"]);
        assert!(granted_in(&some, "ide"));
        assert!(granted_in(&some, "folders:proj-1"));
        assert!(require_in(&some, "ide", "watch your IDE").is_ok());
        // …and not for a different project, a different agent, or a prefix.
        assert!(!granted_in(&some, "folders:proj-2"));
        assert!(!granted_in(&some, "agent:proj-1"));
        assert!(!granted_in(&some, "folders"));
        assert!(!granted_in(&some, "cli:claude"));
    }

    /// A malformed or falsified entry must not read as a grant.
    #[test]
    fn a_malformed_grant_is_not_a_grant() {
        assert!(!granted_in(&json!({ KEY: { "ide": {} } }), "ide"));
        assert!(!granted_in(&json!({ KEY: { "ide": { "grantedAt": 0 } } }), "ide"));
        assert!(!granted_in(&json!({ KEY: { "ide": { "grantedAt": "yes" } } }), "ide"));
        assert!(!granted_in(&json!({ KEY: { "ide": true } }), "ide"));
        assert!(!granted_in(&json!({ KEY: "all" }), "ide"));
    }

    /// The two keys a project owns, so deleting one can take both away.
    #[test]
    fn a_project_owns_exactly_its_two_keys() {
        let keys = project_keys("proj-1");
        assert_eq!(keys, ["folders:proj-1".to_string(), "agent:proj-1".to_string()]);
        // Folder access does not imply agent access: watching a folder and
        // letting a model rewrite it are different asks.
        let folders_only = settings(&["folders:proj-1"]);
        assert!(granted_in(&folders_only, &keys[0]));
        assert!(!granted_in(&folders_only, &keys[1]));
    }

    /// The refusal has to say what is needed and where to grant it - a bare
    /// "denied" leaves the user with nothing to do.
    #[test]
    fn a_refusal_says_what_to_do() {
        let msg = require_in(&json!({}), "folders:x", "watch this folder").unwrap_err();
        assert!(msg.contains("watch this folder"), "{msg}");
        assert!(msg.contains("Settings"), "{msg}");
    }
}

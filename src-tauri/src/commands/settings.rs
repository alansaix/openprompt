//! App settings and onboarding.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::store::read_store;

/// Patch settings: every field is optional and anything omitted keeps its
#[tauri::command(async)]
pub fn set_settings(
    app: tauri::AppHandle,
    autostart: Option<bool>,
    background: Option<bool>,
    sources: Option<HashMap<String, bool>>,
    engines: Option<HashMap<String, bool>>,
    enhance_agent: Option<bool>,
    commit_agent: Option<bool>,
    agent_mode: Option<Value>,
) -> Result<Value, String> {
    let store = patch_settings(
        autostart,
        background,
        sources,
        engines,
        enhance_agent,
        commit_agent,
        agent_mode,
    )?;
    let autostart = store["settings"]["autostart"].as_bool().unwrap_or(false);
    use tauri_plugin_autostart::ManagerExt;
    let launcher = app.autolaunch();
    // The preference is already saved; a launcher failure must not read as "nothing happened", so it reports itself with the store still written.
    if autostart {
        launcher
            .enable()
            .map_err(|e| format!("Saved, but registering the login item failed: {e}"))?;
    } else {
        let _ = launcher.disable(); // fine if it was never registered
    }
    Ok(store)
}

/// Merge a settings patch into the stored settings and persist it.
fn patch_settings(
    autostart: Option<bool>,
    background: Option<bool>,
    sources: Option<HashMap<String, bool>>,
    engines: Option<HashMap<String, bool>>,
    enhance_agent: Option<bool>,
    commit_agent: Option<bool>,
    agent_mode: Option<Value>,
) -> Result<Value, String> {
    // Read and write under one lock: a toggle saved while a background writer
    // held its own copy of the store used to be discarded by it.
    crate::store::update(|store| {
        store["settings"] = merge_settings(
            &store["settings"],
            autostart,
            background,
            sources,
            engines,
            enhance_agent,
            commit_agent,
            agent_mode,
        );
        Ok(store.clone())
    })
}

/// The merge itself, kept pure so it can be tested without touching disk.
fn merge_settings(
    current: &Value,
    autostart: Option<bool>,
    background: Option<bool>,
    sources: Option<HashMap<String, bool>>,
    engines: Option<HashMap<String, bool>>,
    enhance_agent: Option<bool>,
    commit_agent: Option<bool>,
    agent_mode: Option<Value>,
) -> Value {
    let map = |patch: Option<HashMap<String, bool>>, key: &str| match patch {
        Some(m) => json!(m),
        // untouched toggles survive a patch that only carries the other group
        None if current[key].is_object() => current[key].clone(),
        None => json!({}),
    };
    let mut out = json!({
        "autostart": autostart.unwrap_or_else(|| current["autostart"].as_bool().unwrap_or(false)),
        "background": background
            .unwrap_or_else(|| current["background"].as_bool().unwrap_or(true)),
        // per-IDE capture toggles; a missing key means "on"
        "sources": map(sources, "sources"),
        // capture-engine toggles:
        // disk / ax - missing key means on
        // mcp - missing key means off (opt-in)
        "engines": map(engines, "engines"),
    });
    // Which jobs the connected agent does.
    for (key, patch) in [("enhanceAgent", enhance_agent), ("commitAgent", commit_agent)] {
        if let Some(v) = patch.or_else(|| current[key].as_bool()) {
            out[key] = json!(v);
        }
    }
    // Agent Mode: preferred Build/Test agents and quota failover. Nested so a
    // Settings checkbox does not wipe a choice made on the Agent page.
    let mut mode = if current["agentMode"].is_object() {
        current["agentMode"].clone()
    } else {
        json!({})
    };
    if let Some(Value::Object(patch)) = agent_mode {
        for (k, v) in patch {
            mode[k] = v;
        }
    }
    if mode.as_object().is_some_and(|m| !m.is_empty()) {
        out["agentMode"] = mode;
    }
    // This rebuilds the settings object from scratch, so anything it doesn't
    // name is dropped - and the agent roster is written by acp_bind, not by
    // any of these toggles. Ticking "Run on boot" must not un-bind the CLIs.
    if current["agents"].is_array() {
        out["agents"] = current["agents"].clone();
    }
    // …same for the rtk token-saver state, written by rtk::enable/disable
    if let Some(v) = current["rtkOn"].as_bool() {
        out["rtkOn"] = json!(v);
    }
    for key in ["agent", "claude"] {
        if current[key].is_object() {
            out[key] = current[key].clone();
        }
    }
    out
}

/// Persist onboarding choices: which IDEs capture, and that onboarding ran.
#[tauri::command(async)]
pub fn complete_onboarding(
    sources: HashMap<String, bool>,
    legal_version: Option<String>,
) -> Result<Value, String> {
    // Onboarding is only complete once the policy has been accepted. Refusing
    // here rather than trusting the UI is what makes "declined" and "quit
    // halfway" the same thing: `onboarded` stays false, and the next launch
    // runs onboarding again.
    let version = legal_version
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or("Accept the Privacy Policy and Terms to finish setting up.")?;

    crate::store::update(|store| {
        for (k, v) in sources {
            store["settings"]["sources"][k] = json!(v);
        }
        // Which version was accepted, and when. A later policy carries a later
        // version, and `legal_accepted` stops matching until it is accepted again.
        store["settings"]["legal"] =
            json!({ "acceptedAt": crate::store::now_ms(), "version": version });
        store["onboarded"] = json!(true);
        Ok(store.clone())
    })
}

/// Has this machine accepted the policy that ships with this build?
///
/// Read by the app on launch: onboarding is shown again when it has not, which
/// covers a decline, a quit halfway through, and a policy that has changed
/// since it was last accepted.
#[tauri::command(async)]
pub fn legal_accepted(version: String) -> Value {
    let store = read_store();
    let accepted = store["settings"]["legal"]["version"].as_str().unwrap_or("");
    let at = store["settings"]["legal"]["acceptedAt"].as_u64().unwrap_or(0);
    json!({
        "accepted": at > 0 && !accepted.is_empty() && accepted == version.trim(),
        "version": accepted,
        "acceptedAt": at,
    })
}

/// Which supported IDEs look installed on this machine - the onboarding
#[tauri::command(async)]
pub fn detect_ides() -> Value {
    let home = crate::paths::home_dir();
    let app = |p: &str| std::path::Path::new(p).exists();
    let win = |rel: &str| {
        std::env::var("LOCALAPPDATA")
            .map(|l| std::path::Path::new(&l).join(rel).exists())
            .unwrap_or(false)
    };
    json!({
        "claude": home.join(".claude").is_dir() || app("/Applications/Claude.app"),
        "cursor": home.join(".cursor").is_dir()
            || app("/Applications/Cursor.app")
            || win("Programs/cursor"),
        "antigravity": home.join(".gemini").join("antigravity").is_dir()
            || home.join(".antigravity").is_dir()
            || app("/Applications/Antigravity.app")
            || win("Programs/Antigravity"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape onboarding leaves behind: capture sources, and neither App-behavior key. This is what the Settings checkboxes actually meet.
    fn onboarded() -> Value {
        json!({ "sources": { "claude": true, "cursor": true } })
    }

    /// The rule the acceptance step exists to enforce, over a settings object
    /// rather than the real store (see permissions.rs for why).
    fn accepted_in(settings: &Value, version: &str) -> bool {
        let stored = settings["legal"]["version"].as_str().unwrap_or("");
        let at = settings["legal"]["acceptedAt"].as_u64().unwrap_or(0);
        at > 0 && !stored.is_empty() && stored == version
    }

    /// Nothing counts as accepted until it is, and only for the version that
    /// was actually shown - a policy change asks again rather than assuming.
    #[test]
    fn acceptance_is_per_version_and_explicit() {
        let none = json!({});
        assert!(!accepted_in(&none, "2026-08-15"), "a fresh machine has accepted nothing");

        let accepted =
            json!({ "legal": { "acceptedAt": 1_700_000_000_000u64, "version": "2026-08-15" } });
        assert!(accepted_in(&accepted, "2026-08-15"));
        // A newer policy is a new ask.
        assert!(!accepted_in(&accepted, "2027-01-01"));

        // Half-written or falsified records are not acceptance.
        assert!(!accepted_in(&json!({ "legal": { "version": "2026-08-15" } }), "2026-08-15"));
        assert!(!accepted_in(
            &json!({ "legal": { "acceptedAt": 1u64, "version": "" } }),
            "2026-08-15"
        ));
        assert!(!accepted_in(&json!({ "legal": true }), "2026-08-15"));
    }

    /// A patch carries one toggle and must not disturb anything else.
    #[test]
    fn patch_keeps_untouched_settings() {
        let s = merge_settings(&onboarded(), None, Some(false), None, None, None, None, None);
        assert_eq!(s["background"], false, "the toggled key is applied");
        assert_eq!(s["autostart"], false, "absent autostart falls back to off");
        assert_eq!(s["sources"]["cursor"], true, "capture sources survive");

        // now flip autostart on the result: background must stay off
        let s = merge_settings(&s, Some(true), None, None, None, None, None, None);
        assert_eq!(s["autostart"], true);
        assert_eq!(s["background"], false, "the other checkbox is not reset");
        assert_eq!(s["sources"]["claude"], true);

        // an engines-only patch leaves both checkboxes and sources alone
        let s = merge_settings(
            &s,
            None,
            None,
            None,
            Some(HashMap::from([("mcp".to_string(), true)])),
            None,
            None,
            None,
        );
        assert_eq!(s["engines"]["mcp"], true);
        assert_eq!(s["autostart"], true);
        assert_eq!(s["background"], false);
        assert_eq!(s["sources"]["cursor"], true);
    }

    /// An untouched feature toggle must stay absent, so it keeps following the connection; an explicit choice must survive every later settings write.
    #[test]
    fn feature_toggles_stay_absent_until_chosen() {
        let s = merge_settings(&onboarded(), None, None, None, None, None, None, None);
        assert!(s["enhanceAgent"].is_null(), "untouched = follow the connection");
        assert!(s["commitAgent"].is_null());

        // an explicit "off" is a real answer and must not be lost
        let s = merge_settings(&onboarded(), None, None, None, None, Some(false), None, None);
        assert_eq!(s["enhanceAgent"], false);
        let s = merge_settings(&s, Some(true), None, None, None, None, Some(false), None);
        assert_eq!(s["enhanceAgent"], false, "survives an unrelated patch");
        assert_eq!(s["commitAgent"], false);
    }

    /// Agent-page pipeline choices live under settings.agentMode and must
    /// survive a checkbox write that never mentioned them.
    #[test]
    fn agent_mode_survives_unrelated_patches() {
        let mut current = onboarded();
        current["agentMode"] = json!({ "build": "claude", "test": false, "failover": true });
        let s = merge_settings(&current, Some(true), None, None, None, None, None, None);
        assert_eq!(s["agentMode"]["build"], "claude");
        assert_eq!(s["agentMode"]["test"], false);
        let s = merge_settings(
            &s,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(json!({ "testAgent": "codex" })),
        );
        assert_eq!(s["agentMode"]["build"], "claude", "patch merges, it does not replace");
        assert_eq!(s["agentMode"]["testAgent"], "codex");
        assert_eq!(s["agentMode"]["test"], false);
    }

    /// The Claude binding is written by `acp_bind`, and every checkbox on the
    #[test]
    fn a_toggle_does_not_unbind_the_claude_cli() {
        let mut bound = onboarded();
        bound["agent"] = json!({ "command": "claude-agent-acp", "agentId": "claude" });
        bound["rtkOn"] = json!(true);
        let s = merge_settings(&bound, Some(true), None, None, None, None, None, None);
        assert_eq!(s["agent"]["command"], "claude-agent-acp");
        assert_eq!(s["rtkOn"], true, "token-saver state survives a toggle");
        // and a store that never connected anything gains no empty binding
        assert!(merge_settings(&onboarded(), None, None, None, None, None, None, None)["agent"].is_null());
    }

    /// Defaults for a store that has no settings at all (first run).
    #[test]
    fn defaults_match_the_rest_of_the_app() {
        let s = merge_settings(&Value::Null, None, None, None, None, None, None, None);
        assert_eq!(s["autostart"], false);
        assert_eq!(
            s["background"], true,
            "closing the window keeps capture running"
        );
    }

    /// The regression itself: the command used to take `autostart: bool` /
    #[test]
    fn partial_payloads_deserialize() {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Args {
            autostart: Option<bool>,
            background: Option<bool>,
            sources: Option<HashMap<String, bool>>,
            engines: Option<HashMap<String, bool>>,
            enhance_agent: Option<bool>,
            commit_agent: Option<bool>,
            agent_mode: Option<Value>,
        }
        for payload in [
            json!({ "autostart": true }),
            json!({ "background": false }),
            json!({ "sources": { "cursor": false } }),
            json!({ "engines": { "mcp": true } }),
            json!({ "enhanceAgent": true }),
            json!({ "commitAgent": false }),
            json!({}),
        ] {
            let args: Args = serde_json::from_value(payload.clone())
                .unwrap_or_else(|e| panic!("{payload} should parse: {e}"));
            // and the merge of that payload never drops a key
            let s = merge_settings(
                &onboarded(),
                args.autostart,
                args.background,
                args.sources,
                args.engines,
                args.enhance_agent,
                args.commit_agent,
                args.agent_mode,
            );
            assert!(s["autostart"].is_boolean() && s["background"].is_boolean());
        }
    }
}

// ---- permissions (see crate::permissions) ----

/// Everything the user has agreed to, for the Permissions section in Settings.
#[tauri::command(async)]
pub fn permission_status() -> Value {
    crate::permissions::list()
}

/// Record a grant. The UI calls this from the prompt that explained it.
#[tauri::command(async)]
pub fn permission_grant(key: String) -> Result<Value, String> {
    crate::permissions::grant(&key)
}

/// Take one back. Whatever needed it asks again next time.
#[tauri::command(async)]
pub fn permission_revoke(key: String) -> Result<Value, String> {
    crate::permissions::revoke(&key)
}

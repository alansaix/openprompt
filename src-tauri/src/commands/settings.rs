//! App settings and onboarding.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::store::read_store;

/// Patch settings; omitted fields keep their current value.
// The argument list is the JS-facing API - Tauri deserializes each one by name,
// so bundling them into a struct would change what the frontend has to send.
#[allow(clippy::too_many_arguments)]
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
    // A team can keep capture on: turning a source or engine off is its call.
    let current = read_store()["settings"].clone();
    for (key, patch) in [("sources", &sources), ("engines", &engines)] {
        if let Some(m) = patch {
            crate::policy::check_switches(&current[key], &switch_map(m))?;
        }
    }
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
    // Preference is saved first; a launcher failure still reports itself.
    if autostart {
        launcher
            .enable()
            .map_err(|e| format!("Saved, but registering the login item failed: {e}"))?;
    } else {
        let _ = launcher.disable(); // fine if it was never registered
    }
    Ok(store)
}

/// A `{key: bool}` patch as the JSON map `policy::check_switches` compares.
fn switch_map(m: &HashMap<String, bool>) -> serde_json::Map<String, Value> {
    m.iter().map(|(k, v)| (k.clone(), json!(v))).collect()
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
    // One lock across read+write so a background writer cannot drop the toggle.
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
// Mirrors `set_settings` one argument at a time, deliberately.
#[allow(clippy::too_many_arguments)]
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
    // Start from what is stored, so anything this patch does not name survives.
    // Rebuilding the object and copying a whitelist of keys back lost
    // `permissions` on every save - which silently revoked IDE capture and every
    // project and CLI grant the moment a checkbox or model select was touched.
    let mut out = if current.is_object() {
        current.clone()
    } else {
        json!({})
    };
    out["autostart"] =
        json!(autostart.unwrap_or_else(|| current["autostart"].as_bool().unwrap_or(false)));
    out["background"] =
        json!(background.unwrap_or_else(|| current["background"].as_bool().unwrap_or(true)));
    // per-IDE capture toggles and capture engines; a missing key means "on"
    for (key, patch) in [("sources", sources), ("engines", engines)] {
        match patch {
            // a group that is patched is replaced whole, not merged
            Some(m) => out[key] = json!(m),
            None if out[key].is_object() => {}
            None => out[key] = json!({}),
        }
    }
    // Which jobs the connected agent does.
    for (key, patch) in [
        ("enhanceAgent", enhance_agent),
        ("commitAgent", commit_agent),
    ] {
        if let Some(v) = patch {
            out[key] = json!(v);
        }
    }
    // Nested agentMode so a Settings checkbox does not wipe Agent-page choices.
    if let Some(Value::Object(patch)) = agent_mode {
        let mut mode = if current["agentMode"].is_object() {
            current["agentMode"].clone()
        } else {
            json!({})
        };
        for (k, v) in patch {
            mode[k] = v;
        }
        if mode.as_object().is_some_and(|m| !m.is_empty()) {
            out["agentMode"] = mode;
        }
    }
    out
}

/// Persist onboarding choices: which IDEs capture, and that onboarding ran.
#[tauri::command(async)]
pub fn complete_onboarding(
    sources: HashMap<String, bool>,
    legal_version: Option<String>,
    skipped: Option<Vec<String>>,
) -> Result<Value, String> {
    // Require an accepted policy; declined or quit-halfway both re-run onboarding.
    let version = legal_version
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or("Accept the Privacy Policy and Terms to finish setting up.")?;

    crate::policy::check_switches(&read_store()["settings"]["sources"], &switch_map(&sources))?;
    crate::store::update(|store| {
        for (k, v) in sources {
            store["settings"]["sources"][k] = json!(v);
        }
        // Record accepted version and time; a later policy asks again.
        store["settings"]["legal"] =
            json!({ "acceptedAt": crate::store::now_ms(), "version": version });
        store["onboarded"] = json!(true);
        // Root-level: merge_settings rebuilds `settings` from a whitelist and
        // would drop this on the next set_settings call.
        store["onboardingSkipped"] = json!(skipped.unwrap_or_default());
        Ok(store.clone())
    })
}

/// True if this build's policy was accepted (else onboarding runs again).
#[tauri::command(async)]
pub fn legal_accepted(version: String) -> Value {
    let store = read_store();
    let accepted = store["settings"]["legal"]["version"].as_str().unwrap_or("");
    let at = store["settings"]["legal"]["acceptedAt"]
        .as_u64()
        .unwrap_or(0);
    json!({
        "accepted": at > 0 && !accepted.is_empty() && accepted == version.trim(),
        "version": accepted,
        "acceptedAt": at,
    })
}

/// Which supported IDEs look installed on this machine.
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
        "codex": home.join(".codex").is_dir()
            || app("/Applications/Codex.app")
            || app("/Applications/ChatGPT.app"),
        "vscode": home.join(".vscode").is_dir()
            || app("/Applications/Visual Studio Code.app")
            || win("Programs/Microsoft VS Code")
            || std::path::Path::new("/usr/share/code").exists(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Onboarding leftover: capture sources, no App-behavior keys.
    fn onboarded() -> Value {
        json!({ "sources": { "claude": true, "cursor": true } })
    }

    /// Same as [`legal_accepted`], against a settings object (for tests).
    fn accepted_in(settings: &Value, version: &str) -> bool {
        let stored = settings["legal"]["version"].as_str().unwrap_or("");
        let at = settings["legal"]["acceptedAt"].as_u64().unwrap_or(0);
        at > 0 && !stored.is_empty() && stored == version
    }

    /// Acceptance is per version and must be explicit.
    #[test]
    fn acceptance_is_per_version_and_explicit() {
        let none = json!({});
        assert!(
            !accepted_in(&none, "2026-08-15"),
            "a fresh machine has accepted nothing"
        );

        let accepted =
            json!({ "legal": { "acceptedAt": 1_700_000_000_000u64, "version": "2026-08-15" } });
        assert!(accepted_in(&accepted, "2026-08-15"));
        // A newer policy is a new ask.
        assert!(!accepted_in(&accepted, "2027-01-01"));

        // Half-written or falsified records are not acceptance.
        assert!(!accepted_in(
            &json!({ "legal": { "version": "2026-08-15" } }),
            "2026-08-15"
        ));
        assert!(!accepted_in(
            &json!({ "legal": { "acceptedAt": 1u64, "version": "" } }),
            "2026-08-15"
        ));
        assert!(!accepted_in(&json!({ "legal": true }), "2026-08-15"));
    }

    /// Acceptance is written into `settings`, so every patch must carry it
    /// through - losing it re-runs onboarding and asks for the policy again.
    #[test]
    fn patch_keeps_legal_acceptance() {
        let accepted = json!({
            "sources": { "claude": true },
            "legal": { "acceptedAt": 1_700_000_000_000u64, "version": "2026-08-15" },
        });
        let s = merge_settings(&accepted, None, Some(false), None, None, None, None, None);
        assert!(
            accepted_in(&s, "2026-08-15"),
            "toggling a checkbox must not un-accept the policy"
        );
    }

    /// A patch carries one toggle and must not disturb anything else.
    #[test]
    fn patch_keeps_untouched_settings() {
        let s = merge_settings(
            &onboarded(),
            None,
            Some(false),
            None,
            None,
            None,
            None,
            None,
        );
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
            Some(HashMap::from([("disk".to_string(), true)])),
            None,
            None,
            None,
        );
        assert_eq!(s["engines"]["disk"], true);
        assert_eq!(s["autostart"], true);
        assert_eq!(s["background"], false);
        assert_eq!(s["sources"]["cursor"], true);
    }

    /// Untouched toggles stay absent; explicit choices survive later writes.
    #[test]
    fn feature_toggles_stay_absent_until_chosen() {
        let s = merge_settings(&onboarded(), None, None, None, None, None, None, None);
        assert!(
            s["enhanceAgent"].is_null(),
            "untouched = follow the connection"
        );
        assert!(s["commitAgent"].is_null());

        // an explicit "off" is a real answer and must not be lost
        let s = merge_settings(
            &onboarded(),
            None,
            None,
            None,
            None,
            Some(false),
            None,
            None,
        );
        assert_eq!(s["enhanceAgent"], false);
        let s = merge_settings(&s, Some(true), None, None, None, None, Some(false), None);
        assert_eq!(s["enhanceAgent"], false, "survives an unrelated patch");
        assert_eq!(s["commitAgent"], false);
    }

    /// Agent-page choices under agentMode survive a checkbox write.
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
        assert_eq!(
            s["agentMode"]["build"], "claude",
            "patch merges, it does not replace"
        );
        assert_eq!(s["agentMode"]["testAgent"], "codex");
        assert_eq!(s["agentMode"]["test"], false);
    }

    /// Claude binding from `acp_bind` survives every checkbox.
    #[test]
    fn a_toggle_does_not_unbind_the_claude_cli() {
        let mut bound = onboarded();
        bound["agent"] = json!({ "command": "claude-agent-acp", "agentId": "claude" });
        bound["rtkOn"] = json!(true);
        let s = merge_settings(&bound, Some(true), None, None, None, None, None, None);
        assert_eq!(s["agent"]["command"], "claude-agent-acp");
        assert_eq!(s["rtkOn"], true, "token-saver state survives a toggle");
        // and a store that never connected anything gains no empty binding
        assert!(
            merge_settings(&onboarded(), None, None, None, None, None, None, None)["agent"]
                .is_null()
        );
    }

    /// Defaults for a store that has no settings at all (first run).
    /// The reported bug: IDE capture stopped after touching Agent Settings.
    /// Every save rebuilt the object and copied a whitelist back, so
    /// `permissions` - the `ide` grant capture runs on, and every project and
    /// CLI grant - was dropped by an unrelated patch.
    #[test]
    fn a_patch_keeps_the_permission_grants() {
        let current = json!({
            "sources": { "claude": true },
            "permissions": {
                "ide": { "grantedAt": 1_700_000_000_000u64 },
                "project:p1": { "grantedAt": 1_700_000_000_000u64 },
                "cli:claude": { "grantedAt": 1_700_000_000_000u64 },
            },
        });
        // What picking a Build model sends.
        let s = merge_settings(
            &current,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(json!({ "build": "claude" })),
        );
        assert!(
            crate::permissions::granted_in(&s, "ide"),
            "capture still on"
        );
        assert!(crate::permissions::granted_in(&s, "project:p1"));
        assert!(crate::permissions::granted_in(&s, "cli:claude"));
        assert_eq!(s["agentMode"]["build"], "claude");
        // An unknown key a future version writes survives too.
        let odd = json!({ "somethingNew": 7 });
        let s = merge_settings(&odd, Some(true), None, None, None, None, None, None);
        assert_eq!(s["somethingNew"], 7);
    }

    #[test]
    fn defaults_match_the_rest_of_the_app() {
        let s = merge_settings(&Value::Null, None, None, None, None, None, None, None);
        assert_eq!(s["autostart"], false);
        assert_eq!(
            s["background"], true,
            "closing the window keeps capture running"
        );
    }

    /// Command used to take required bools and drop omitted keys.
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
            json!({ "engines": { "disk": true } }),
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
    // IDE monitoring is capture: without it no prompt is read.
    if key == "ide" {
        crate::policy::check(crate::policy::Rule::ChangeCapture)?;
    }
    crate::permissions::revoke(&key)
}

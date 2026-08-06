//! App settings and onboarding.
//!
//! Every write here rebuilds the whole settings object, so the merge is the
//! only thing standing between a checkbox and someone's other preferences.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::store::{read_store, write_store};

/// Patch settings: every field is optional and anything omitted keeps its
/// stored value.
///
/// This used to take `autostart: bool` / `background: bool` and rewrite the
/// whole `settings` object. Onboarding writes `settings.sources` without those
/// two keys, so the UI had nothing to send for them and the whole call failed
/// to deserialize — both App-behavior checkboxes silently did nothing.
#[tauri::command(async)]
pub fn set_settings(
    app: tauri::AppHandle,
    autostart: Option<bool>,
    background: Option<bool>,
    sources: Option<HashMap<String, bool>>,
    engines: Option<HashMap<String, bool>>,
    enhance_agent: Option<bool>,
    commit_agent: Option<bool>,
) -> Result<Value, String> {
    let store = patch_settings(autostart, background, sources, engines, enhance_agent, commit_agent)?;
    let autostart = store["settings"]["autostart"].as_bool().unwrap_or(false);
    use tauri_plugin_autostart::ManagerExt;
    let launcher = app.autolaunch();
    // The preference is already saved; a launcher failure must not read as
    // "nothing happened", so it reports itself with the store still written.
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
) -> Result<Value, String> {
    let mut store = read_store();
    store["settings"] = merge_settings(
        &store["settings"],
        autostart,
        background,
        sources,
        engines,
        enhance_agent,
        commit_agent,
    );
    write_store(&store)?;
    Ok(store)
}

/// The merge itself, kept pure so it can be tested without touching disk.
/// Defaults match what the rest of the app assumes when a key is absent:
/// autostart off, background on.
fn merge_settings(
    current: &Value,
    autostart: Option<bool>,
    background: Option<bool>,
    sources: Option<HashMap<String, bool>>,
    engines: Option<HashMap<String, bool>>,
    enhance_agent: Option<bool>,
    commit_agent: Option<bool>,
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
        //   disk / ax — missing key means on
        //   mcp — missing key means off (opt-in)
        "engines": map(engines, "engines"),
    });
    // Which jobs the connected agent does. Absent means "follow the
    // connection" (see acp::agent_does), so an untouched key must stay absent —
    // writing a default here would freeze the answer at whatever was true the
    // first time any setting was saved.
    for (key, patch) in [("enhanceAgent", enhance_agent), ("commitAgent", commit_agent)] {
        if let Some(v) = patch.or_else(|| current[key].as_bool()) {
            out[key] = json!(v);
        }
    }
    // This rebuilds the settings object from scratch, so anything it doesn't
    // name is dropped — and the agent roster is written by acp_bind, not by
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
/// `onboarded` lives at the store root, not in `settings` — `set_settings`
/// rewrites the whole settings object and would silently drop it.
#[tauri::command(async)]
pub fn complete_onboarding(sources: HashMap<String, bool>) -> Result<Value, String> {
    let mut store = read_store();
    for (k, v) in sources {
        store["settings"]["sources"][k] = json!(v);
    }
    store["onboarded"] = json!(true);
    write_store(&store)?;
    Ok(store)
}

/// Which supported IDEs look installed on this machine — the onboarding
/// signal. Home-dir traces (an IDE that has ever run leaves them) plus the
/// obvious install locations per OS.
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

    /// The shape onboarding leaves behind: capture sources, and neither
    /// App-behavior key. This is what the Settings checkboxes actually meet.
    fn onboarded() -> Value {
        json!({ "sources": { "claude": true, "cursor": true } })
    }

    /// A patch carries one toggle and must not disturb anything else.
    #[test]
    fn patch_keeps_untouched_settings() {
        let s = merge_settings(&onboarded(), None, Some(false), None, None, None, None);
        assert_eq!(s["background"], false, "the toggled key is applied");
        assert_eq!(s["autostart"], false, "absent autostart falls back to off");
        assert_eq!(s["sources"]["cursor"], true, "capture sources survive");

        // now flip autostart on the result: background must stay off
        let s = merge_settings(&s, Some(true), None, None, None, None, None);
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
        );
        assert_eq!(s["engines"]["mcp"], true);
        assert_eq!(s["autostart"], true);
        assert_eq!(s["background"], false);
        assert_eq!(s["sources"]["cursor"], true);
    }

    /// An untouched feature toggle must stay absent, so it keeps following the
    /// connection; an explicit choice must survive every later settings write.
    #[test]
    fn feature_toggles_stay_absent_until_chosen() {
        let s = merge_settings(&onboarded(), None, None, None, None, None, None);
        assert!(s["enhanceAgent"].is_null(), "untouched = follow the connection");
        assert!(s["commitAgent"].is_null());

        // an explicit "off" is a real answer and must not be lost
        let s = merge_settings(&onboarded(), None, None, None, None, Some(false), None);
        assert_eq!(s["enhanceAgent"], false);
        let s = merge_settings(&s, Some(true), None, None, None, None, Some(false));
        assert_eq!(s["enhanceAgent"], false, "survives an unrelated patch");
        assert_eq!(s["commitAgent"], false);
    }

    /// The Claude binding is written by `acp_bind`, and every checkbox on the
    /// Settings page rewrites this same object. If it didn't survive, ticking
    /// "Run on boot" would silently send the user back through setup.
    #[test]
    fn a_toggle_does_not_unbind_the_claude_cli() {
        let mut bound = onboarded();
        bound["agent"] = json!({ "command": "claude-agent-acp", "agentId": "claude" });
        bound["rtkOn"] = json!(true);
        let s = merge_settings(&bound, Some(true), None, None, None, None, None);
        assert_eq!(s["agent"]["command"], "claude-agent-acp");
        assert_eq!(s["rtkOn"], true, "token-saver state survives a toggle");
        // and a store that never connected anything gains no empty binding
        assert!(merge_settings(&onboarded(), None, None, None, None, None, None)["agent"].is_null());
    }

    /// Defaults for a store that has no settings at all (first run).
    #[test]
    fn defaults_match_the_rest_of_the_app() {
        let s = merge_settings(&Value::Null, None, None, None, None, None, None);
        assert_eq!(s["autostart"], false);
        assert_eq!(
            s["background"], true,
            "closing the window keeps capture running"
        );
    }

    /// The regression itself: the command used to take `autostart: bool` /
    /// `background: bool`, so a UI patch that omitted one (it had nothing to
    /// send — the key wasn't in the store) failed to deserialize and the
    /// checkbox silently did nothing. Every payload the UI sends must parse.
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
            );
            assert!(s["autostart"].is_boolean() && s["background"].is_boolean());
        }
    }
}

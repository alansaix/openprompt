//! App settings and onboarding.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::store::read_store;

/// Patch settings; omitted fields keep their current value.
#[tauri::command(async)]
pub fn set_settings(
    app: tauri::AppHandle,
    autostart: Option<bool>,
    background: Option<bool>,
    sources: Option<HashMap<String, bool>>,
    engines: Option<HashMap<String, bool>>,
) -> Result<Value, String> {
    // A team can keep capture on: turning a source or engine off is its call.
    let current = read_store()["settings"].clone();
    for (key, patch) in [("sources", &sources), ("engines", &engines)] {
        if let Some(m) = patch {
            crate::policy::check_switches(&current[key], &switch_map(m))?;
        }
    }
    let store = patch_settings(autostart, background, sources, engines)?;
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
) -> Result<Value, String> {
    // One lock across read+write so a background writer cannot drop the toggle.
    crate::store::update(|store| {
        store["settings"] =
            merge_settings(&store["settings"], autostart, background, sources, engines);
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
) -> Value {
    // Start from what is stored, so anything this patch does not name survives.
    // Rebuilding the object and copying a whitelist of keys back lost
    // `permissions` on every save - which silently revoked IDE capture and every
    // project grant the moment a checkbox was touched.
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

/// The tools capture reads, by the source id their prompts carry, in the order
/// the app lists them. One id covers a tool's app and its CLI: `claude` is
/// Claude Desktop and Claude Code, `cursor` the editor and `cursor-agent`.
const CAPTURE_TOOLS: [&str; 6] = [
    "claude",
    "cursor",
    "antigravity",
    "codex",
    "vscode",
    "copilot",
];

/// Whether a tool looks installed: its app, or the folder it keeps sessions in.
fn tool_found(id: &str) -> bool {
    let home = crate::paths::home_dir();
    let app = |p: &str| std::path::Path::new(p).exists();
    let win = |rel: &str| {
        std::env::var("LOCALAPPDATA")
            .map(|l| std::path::Path::new(&l).join(rel).exists())
            .unwrap_or(false)
    };
    match id {
        "claude" => home.join(".claude").is_dir() || app("/Applications/Claude.app"),
        "cursor" => {
            home.join(".cursor").is_dir()
                || app("/Applications/Cursor.app")
                || win("Programs/cursor")
        }
        "antigravity" => {
            home.join(".gemini").join("antigravity").is_dir()
                || home.join(".antigravity").is_dir()
                || app("/Applications/Antigravity.app")
                || win("Programs/Antigravity")
        }
        "codex" => {
            home.join(".codex").is_dir()
                || app("/Applications/Codex.app")
                || app("/Applications/ChatGPT.app")
        }
        "vscode" => {
            home.join(".vscode").is_dir()
                || app("/Applications/Visual Studio Code.app")
                || win("Programs/Microsoft VS Code")
                || app("/usr/share/code")
        }
        // The Copilot CLI: no app, only the folder it keeps its sessions in.
        "copilot" => home.join(".copilot").is_dir(),
        _ => false,
    }
}

/// Which supported tools look installed on this machine.
#[tauri::command(async)]
pub fn detect_ides() -> Value {
    CAPTURE_TOOLS
        .iter()
        .map(|id| (id.to_string(), json!(tool_found(id))))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// What is watching a project: every tool capture can read, whether it is on
/// this machine and switched on, and what it has captured for `project_id`.
/// `granted` and `engine` are the two things that turn all of it off at once.
#[tauri::command(async)]
pub fn monitored_tools(project_id: Option<String>) -> Value {
    let sources = read_store()["settings"]["sources"].clone();
    let seen = project_id
        .filter(|id| !id.is_empty())
        .map(|id| captured_by_source(&id))
        .unwrap_or_default();
    let tools: Vec<Value> = CAPTURE_TOOLS
        .iter()
        .map(|id| {
            let (prompts, last_at) = seen.get(*id).copied().unwrap_or((0, None));
            json!({
                "id": id,
                "found": tool_found(id),
                // a missing key means "on", as capture itself reads it
                "on": sources[id] != json!(false),
                "prompts": prompts,
                "lastAt": last_at,
            })
        })
        .collect();
    json!({
        "granted": crate::permissions::granted("ide"),
        "engine": crate::store::engine_on("disk"),
        "tools": tools,
    })
}

/// Per capture source: how many prompts a project holds and when the newest was.
fn captured_by_source(project_id: &str) -> HashMap<String, (i64, Option<i64>)> {
    let read = || -> rusqlite::Result<HashMap<String, (i64, Option<i64>)>> {
        let conn = crate::db::open().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let mut stmt = conn.prepare(
            "SELECT LOWER(TRIM(source)), COUNT(*), MAX(at) FROM prompts
             WHERE project_id = ?1 GROUP BY 1",
        )?;
        let rows = stmt.query_map([project_id], |r| {
            Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?)))
        })?;
        rows.collect()
    };
    read().unwrap_or_default()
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

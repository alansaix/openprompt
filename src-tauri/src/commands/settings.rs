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
    skipped: Option<Vec<String>>,
) -> Result<Value, String> {
    crate::store::update(|store| {
        for (k, v) in sources {
            store["settings"]["sources"][k] = json!(v);
        }
        store["onboarded"] = json!(true);
        // Root-level: merge_settings rebuilds `settings` from a whitelist and
        // would drop this on the next set_settings call.
        store["onboardingSkipped"] = json!(skipped.unwrap_or_default());
        Ok(store.clone())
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

/// Whether a tool looks installed. Any one sign will do: the folder it keeps
/// its sessions or data in, its app (`/Applications` or `~/Applications`, a
/// per-user or machine-wide Windows install), or its command on the `PATH` -
/// so a CLI on its own, or an app put somewhere unusual, still counts.
/// The cheap folder checks go first; the `PATH` is looked through last.
fn tool_found(id: &str) -> bool {
    use std::path::Path;

    use super::system::mac_app_installed as mac_app;

    let home = crate::paths::home_dir();
    let dir = |rel: &str| home.join(rel).is_dir();
    // An Electron app's user-data folder, made on its first run.
    let user_data = |name: &str| crate::paths::code_user_dir(name).is_dir();
    // Windows: `%LOCALAPPDATA%` (per-user installs) or `%ProgramFiles%`.
    let under = |var: &str, rel: &str| {
        std::env::var_os(var).is_some_and(|base| Path::new(&base).join(rel).exists())
    };
    let local = |rel: &str| under("LOCALAPPDATA", rel);
    let program_files = |rel: &str| under("ProgramFiles", rel);
    let cli = |bins: &[&str]| bins.iter().any(|b| crate::tools::locate(b).is_some());
    match id {
        "claude" => {
            dir(".claude")
                || mac_app("Claude")
                || user_data("Claude")
                || local("AnthropicClaude")
                || cli(&["claude"])
        }
        // Cursor or Grok Build, its new name: the renamed app still keeps
        // `~/.cursor` and Cursor's user-data folder, so either is found here.
        "cursor" => {
            use crate::tools::{CURSOR, GROK_BUILD};
            dir(".cursor")
                || mac_app(GROK_BUILD.mac_app)
                || mac_app(CURSOR.mac_app)
                || user_data("Cursor")
                || local("Programs/cursor")
                || program_files("Cursor")
                || cli(&[GROK_BUILD.cli, CURSOR.cli, "cursor-agent"])
        }
        "antigravity" => {
            dir(".gemini/antigravity")
                || dir(".gemini/antigravity-cli")
                || dir(".gemini/antigravity-ide")
                || dir(".antigravity")
                || mac_app("Antigravity")
                || user_data("Antigravity")
                || local("Programs/Antigravity")
                || program_files("Antigravity")
                || cli(&["antigravity", "agy"])
        }
        "codex" => dir(".codex") || mac_app("Codex") || mac_app("ChatGPT") || cli(&["codex"]),
        "vscode" => {
            dir(".vscode")
                || dir(".vscode-insiders")
                || mac_app("Visual Studio Code")
                || mac_app("Visual Studio Code - Insiders")
                || user_data("Code")
                || user_data("Code - Insiders")
                || local("Programs/Microsoft VS Code")
                || local("Programs/Microsoft VS Code Insiders")
                || program_files("Microsoft VS Code")
                || Path::new("/usr/share/code").exists()
                || cli(&["code", "code-insiders"])
        }
        // The Copilot CLI: no app, only its command and the folder it keeps sessions in.
        "copilot" => dir(".copilot") || cli(&["copilot"]),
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

/// Settings' Rescan: look for tools again from scratch - a command installed
/// while OpenPrompt was open is on a `PATH` it read before - and, with IDE
/// sharing on, add the project index to any IDE found since launch now
/// rather than at the next one.
#[tauri::command(async)]
pub fn rescan_ides() -> Value {
    crate::tools::reload_login_path();
    crate::mcp::install::ensure();
    json!({
        "tools": detect_ides(),
        "index": crate::mcp::install::status(),
        "labels": tool_labels(),
    })
}

/// Names that depend on what is installed, by source id: `cursor` is
/// "Grok Build" where the renamed app is, else "Cursor".
#[tauri::command(async)]
pub fn tool_labels() -> Value {
    crate::tools::installed_labels()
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
    crate::permissions::revoke(&key)
}

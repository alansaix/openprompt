//! rtk token-saver integration for Agent Mode (detect, init hooks, surface `rtk gain`).

use std::process::{Command, Stdio};

use serde_json::{json, Value};

/// Run `rtk` with args, non-interactive (stdin closed so a consent prompt
fn run(args: &[&str], cwd: Option<&str>) -> Result<String, String> {
    let mut cmd = Command::new("rtk");
    cmd.args(args).stdin(Stdio::null());
    if let Some(path) = crate::acp::login_path() {
        cmd.env("PATH", path);
    }
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("rtk didn't run: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() {
        Ok(stdout)
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { stdout } else { err })
    }
}

/// `rtk --version` → "rtk 0.28.2", or None when the binary isn't installed.
fn version() -> Option<String> {
    run(&["--version"], None).ok().filter(|v| !v.is_empty())
}

/// The `rtk init` invocation per agent id, straight from rtk's README.
fn init_args(agent_id: &str) -> Option<(Vec<&'static str>, bool)> {
    let (args, needs_folder) = match agent_id {
        "claude" => (vec!["init", "-g", "--auto-patch"], false),
        "codex" => (vec!["init", "-g", "--codex", "--auto-patch"], false),
        "cursor" => (vec!["init", "-g", "--agent", "cursor", "--auto-patch"], false),
        "antigravity" => (vec!["init", "--agent", "antigravity", "--auto-patch"], true),
        _ => return None,
    };
    Some((args, needs_folder))
}

/// What the Agent Mode token-saver card renders: installed?, version, whether
pub fn status() -> Value {
    let version = version();
    let installed = version.is_some();
    let on = crate::store::read_store()["settings"]["rtkOn"]
        .as_bool()
        .unwrap_or(false);
    let gain = if installed && on {
        run(&["gain"], None)
            .ok()
            .map(|g| g.lines().take(6).collect::<Vec<_>>().join("\n"))
            .filter(|g| !g.is_empty())
    } else {
        None
    };
    json!({
        "installed": installed,
        "version": version,
        "on": on,
        "gain": gain,
    })
}

/// Install rtk hooks for every agent in the connected roster (and remember
pub fn enable(folder: Option<&str>) -> Result<Value, String> {
    if version().is_none() {
        return Err(
            "rtk isn't installed - `brew install rtk` (or see github.com/rtk-ai/rtk), then try again."
                .into(),
        );
    }
    let roster = crate::acp::available_agent_ids();
    if roster.is_empty() {
        return Err("No agent is connected - connect one in Settings first.".into());
    }
    let mut results = serde_json::Map::new();
    for id in &roster {
        let Some((args, needs_folder)) = init_args(id) else {
            continue;
        };
        let cwd = if needs_folder { folder } else { None };
        if needs_folder && cwd.is_none() {
            results.insert(id.to_string(), json!("skipped - needs a project folder"));
            continue;
        }
        match run(&args, cwd) {
            Ok(_) => results.insert(id.to_string(), json!("ok")),
            Err(e) => results.insert(id.to_string(), json!(format!("failed: {e}"))),
        };
    }
    let mut store = crate::store::read_store();
    store["settings"]["rtkOn"] = json!(true);
    crate::store::write_store(&store)?;
    Ok(json!({ "agents": results, "status": status() }))
}

/// Remove the global rtk hooks and forget the toggle.
pub fn disable() -> Result<Value, String> {
    let uninstall = run(&["init", "-g", "--uninstall"], None);
    let mut store = crate::store::read_store();
    store["settings"]["rtkOn"] = json!(false);
    crate::store::write_store(&store)?;
    uninstall?;
    Ok(json!({ "status": status() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every pipeline agent has an init recipe; unknown ids are skipped, not guessed at. Antigravity is the only one that needs the project folder.
    #[test]
    fn init_recipes_cover_the_roster() {
        for id in ["claude", "codex", "cursor"] {
            let (args, needs_folder) = init_args(id).unwrap();
            assert_eq!(args[0], "init");
            assert!(args.contains(&"--auto-patch"), "{id} must be non-interactive");
            assert!(!needs_folder, "{id} installs globally");
        }
        let (args, needs_folder) = init_args("antigravity").unwrap();
        assert!(needs_folder, "antigravity's rules file is project-scoped");
        assert!(!args.contains(&"-g"));
        assert!(init_args("openviking").is_none());
    }
}

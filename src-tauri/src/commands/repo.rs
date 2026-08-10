//! Repository commands: git state, GitHub sign-in, and commit messages.
//!
//! Prompt changes and repository changes are deliberately separate: `get_changes`
//! is "what this prompt did", `git_project` is "what is uncommitted in this
//! project right now". Neither is a subset of the other.

use serde_json::{json, Value};

use crate::store::read_store;

use super::log_line;

/// Repository state of every folder a project watches, plus the totals the
/// project header shows. Folders that aren't repositories are reported as
/// `isRepo: false` rather than dropped — the UI says so.
#[tauri::command(async)]
pub fn git_project(project_id: String) -> Value {
    let folders = crate::store::project_folders(&read_store(), &project_id);
    let repos: Vec<Value> = folders.iter().map(|f| crate::git::info(f)).collect();
    let sum = |k: &str| -> i64 { repos.iter().filter_map(|r| r[k].as_i64()).sum() };
    json!({
        "repos": repos,
        "repoCount": repos.iter().filter(|r| r["isRepo"] == true).count(),
        // aggregate working-tree changes across every folder of this project
        "changed": sum("changed"),
        "staged": sum("staged"),
        "untracked": sum("untracked"),
        "ahead": sum("ahead"),
        "behind": sum("behind"),
    })
}

/// One folder's repository state (branch, ahead/behind, changed files).
#[tauri::command(async)]
pub fn git_info(folder: String) -> Value {
    crate::git::info(&folder)
}

/// Commit history for a folder, newest first.
#[tauri::command(async)]
pub fn git_log(folder: String, limit: Option<usize>) -> Result<Vec<Value>, String> {
    crate::git::log(&folder, limit.unwrap_or(50))
}

/// Local + remote branches, the current one, and the default branch new
/// feature branches should be cut from.
#[tauri::command(async)]
pub fn git_branches(folder: String) -> Result<Value, String> {
    crate::git::branches(&folder)
}

/// Committed vs on-disk content of one working-tree file, for the diff view.
#[tauri::command(async)]
pub fn git_file_diff(folder: String, path: String) -> Result<Value, String> {
    crate::git::file_diff(&folder, &path)
}

/// Parent vs commit content of one file, for the history diff view.
#[tauri::command(async)]
pub fn git_commit_file_diff(folder: String, commit: String, path: String) -> Result<Value, String> {
    crate::git::commit_file_diff(&folder, &commit, &path)
}

/// Write operations: branch, checkout, commit, pull, push, fetch, discard.
/// All user-initiated from the repository panel.
#[tauri::command(async)]
pub fn git_action(
    folder: String,
    action: String,
    name: Option<String>,
    from: Option<String>,
    message: Option<String>,
    paths: Option<Vec<String>>,
) -> Result<Value, String> {
    let paths = paths.unwrap_or_default();
    crate::git::action(
        &folder,
        &action,
        name.as_deref(),
        from.as_deref(),
        message.as_deref(),
        &paths,
    )
}

/// Whether GitHub is connected (Settings). Never returns the token itself.
#[tauri::command(async)]
pub fn github_status() -> Value {
    crate::github::status()
}

/// Save a personal access token after verifying it with the GitHub API.
#[tauri::command(async)]
pub fn github_connect(token: String) -> Result<Value, String> {
    crate::github::connect(&token, "token")
}

#[tauri::command(async)]
pub fn github_disconnect() -> Result<Value, String> {
    crate::github::disconnect()
}

/// Start the browser sign-in: returns the code to show and the URL to open.
#[tauri::command(async)]
pub fn github_device_authorize(client_id: Option<String>) -> Result<Value, String> {
    crate::github::device_authorize(client_id.as_deref())
}

/// Poll until the user approves in the browser (`pending` until then).
#[tauri::command(async)]
pub fn github_device_poll(client_id: Option<String>, device_code: String) -> Result<Value, String> {
    crate::github::device_poll(client_id.as_deref(), &device_code)
}

/// Clone a GitHub repository (`owner/repo` or a URL) into `dest_dir`, for the
/// create-project flow. Uses the connected token when there is one, so private
/// repositories clone too. Returns `{ path, name }` of the new folder.
#[tauri::command(async)]
pub fn github_clone(repo: String, dest_dir: String) -> Result<Value, String> {
    crate::git::clone_github(&repo, &dest_dir)
}

/// Suggest a commit message for the files about to be committed.
///
/// Three sources, tried in order, because each fails in a way the next one
/// covers:
///
/// 1. **The connected agent CLI**, from the real diff — staged and unstaged
///    together, plus files git has never seen. Private and free, and it works
///    on a project added a minute ago with a working tree full of changes.
/// 2. **The hosted OpenPrompt API**, from the same diff. Covers "no agent connected",
///    "agent not signed in", "agent broke" — the cases where a local-only
///    feature would just leave a dead button.
/// 3. **The prompts that touched these files** (see track.rs). Covers being
///    offline entirely. Deterministic, no model at all.
///
/// `source` says which one answered, and `error` carries why the ones above it
/// didn't, so the UI never has to guess.
#[tauri::command(async)]
pub fn suggest_commit(folder: String, paths: Vec<String>) -> Result<Value, String> {
    let reply = |summary: String, description: String, source: &str, why: &str| {
        json!({ "summary": summary, "description": description,
                "source": source, "prompts": 0, "error": why })
    };
    let diff = match crate::git::diff(&folder, &paths) {
        Ok(d) => d,
        // no diff means nothing to describe from — the prompt index is all
        // that's left, and it may still know something
        Err(e) => return from_prompts(&folder, &paths, &e),
    };

    let agent_err = if !crate::acp::commit_on() {
        // connected but switched off for this job — go straight to the API
        "Switched off for commit messages in Settings.".to_string()
    } else {
        match crate::acp::commit_message(&folder, &diff) {
            Ok((summary, description)) if !summary.is_empty() => {
                return Ok(reply(summary, description, "agent", ""))
            }
            Ok(_) => "The agent returned no summary.".to_string(),
            Err(e) => e,
        }
    };
    log_line(&format!("commit: agent path failed ({agent_err}), trying the hosted API"));

    // Free-plan allowance. Only this hosted step is metered — the agent above
    // and the prompt index below are local, so a spent quota still leaves the
    // button working, just with the offline suggestion.
    let hosted = crate::account::check(crate::account::Op::Commit)
        .and_then(|()| crate::hosted::commit_message(&diff));

    match hosted {
        Ok((summary, description)) => Ok(reply(summary, description, "api", &agent_err)),
        Err(api_err) => {
            log_line(&format!("commit: hosted API failed too ({api_err})"));
            from_prompts(&folder, &paths, &format!("{agent_err} / {api_err}"))
        }
    }
}

/// Last resort: the local prompt index, tagged with why the model paths didn't
/// answer.
fn from_prompts(folder: &str, paths: &[String], why: &str) -> Result<Value, String> {
    let mut out = suggest_from_prompts(folder, paths)?;
    out["source"] = json!("prompts");
    out["error"] = json!(why);
    Ok(out)
}

/// The pre-agent suggestion: the newest prompt that touched these files becomes
/// the summary, the rest become the description. Local, deterministic, offline.
fn suggest_from_prompts(folder: &str, paths: &[String]) -> Result<Value, String> {
    let (folder, paths) = (folder.to_string(), paths.to_vec());
    let conn = crate::db::open()?;
    // git paths are repo-root-relative; the changes index is folder-relative
    let prefix = crate::git::info(&folder)["prefix"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let rels: Vec<String> = paths
        .iter()
        .map(|p| p.strip_prefix(&prefix).unwrap_or(p).to_string())
        .collect();
    let mut texts: Vec<String> = vec![];
    let mut st = conn
        .prepare(
            "SELECT DISTINCT p.text FROM prompts p
             JOIN changes c ON c.prompt_id = p.id
             WHERE c.folder = ?1 AND c.path = ?2
             ORDER BY p.at DESC, p.id DESC LIMIT 5",
        )
        .map_err(|e| e.to_string())?;
    for rel in &rels {
        let rows = st
            .query_map(rusqlite::params![folder, rel], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        for t in rows.flatten() {
            if !texts.contains(&t) {
                texts.push(t);
            }
        }
    }
    // one line, git-subject length; the full prompts go in the body
    let subject = |t: &str| -> String {
        let line = t
            .lines()
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if line.chars().count() <= 72 {
            line
        } else {
            let cut: String = line.chars().take(69).collect();
            format!("{}…", cut.trim_end())
        }
    };
    let summary = match texts.first() {
        Some(t) => subject(t),
        None if paths.len() == 1 => format!("Update {}", paths[0]),
        None => format!("Update {} files", paths.len()),
    };
    let description = if texts.len() > 1 {
        texts
            .iter()
            .map(|t| format!("- {}", subject(t)))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        String::new()
    };
    Ok(json!({
        "summary": summary,
        "description": description,
        "prompts": texts.len(),
    }))
}

// -- per-project context (see context.rs) --

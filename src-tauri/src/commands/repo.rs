//! Git state, GitHub sign-in, and commit-message commands.

use serde_json::{json, Value};

use crate::store::read_store;

use super::{log_line, scan::mark_dirty};

/// Repository state of every folder a project watches.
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

/// Local + remote branches, current branch, and the default for new feature branches.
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

/// Write ops from the repository panel.
#[tauri::command(async)]
pub fn git_action(
    folder: String,
    action: String,
    name: Option<String>,
    from: Option<String>,
    message: Option<String>,
    paths: Option<Vec<String>>,
) -> Result<Value, String> {
    crate::account::sync();
    let paths = paths.unwrap_or_default();
    let out = crate::git::action(
        &folder,
        &action,
        name.as_deref(),
        from.as_deref(),
        message.as_deref(),
        &paths,
    )?;
    touch_project_index(&folder);
    Ok(out)
}

/// Prompt-attributed changes and the materialized index go stale after git
/// rewrites the working tree; reconcile and queue a rebuild.
fn touch_project_index(folder: &str) {
    let store = read_store();
    let Some(project_id) = crate::store::project_for_folder(&store, folder) else {
        return;
    };
    let Ok(conn) = crate::db::open() else {
        return;
    };
    let _ = crate::track::reconcile_project_changes(&conn, &project_id);
    mark_dirty(&project_id);
}

/// Commits only on `head` vs only on `base` - the "Compare" view for two branches.
#[tauri::command(async)]
pub fn git_compare(folder: String, base: String, head: String) -> Result<Value, String> {
    crate::git::compare(&folder, &base, &head)
}

/// Whether GitHub is connected (Settings). Never returns the token itself.
#[tauri::command(async)]
pub fn github_status() -> Value {
    crate::github::status()
}

/// Save a personal access token after verifying it with the GitHub API.
#[tauri::command(async)]
pub fn github_connect(token: String) -> Result<Value, String> {
    crate::policy::check(crate::policy::Rule::ConnectGitHub)?;
    crate::github::connect(&token, "token")
}

#[tauri::command(async)]
pub fn github_disconnect() -> Result<Value, String> {
    crate::github::disconnect()
}

/// Start the browser sign-in: returns the code to show and the URL to open.
#[tauri::command(async)]
pub fn github_device_authorize(client_id: Option<String>) -> Result<Value, String> {
    crate::policy::check(crate::policy::Rule::ConnectGitHub)?;
    crate::github::device_authorize(client_id.as_deref())
}

/// Poll until the user approves in the browser (`pending` until then).
#[tauri::command(async)]
pub fn github_device_poll(client_id: Option<String>, device_code: String) -> Result<Value, String> {
    crate::github::device_poll(client_id.as_deref(), &device_code)
}

/// Clone a GitHub repository (`owner/repo` or a URL) into `dest_dir`.
#[tauri::command(async)]
pub fn github_clone(repo: String, dest_dir: String) -> Result<Value, String> {
    crate::policy::check_clone(&repo)?;
    crate::git::clone_github(&repo, &dest_dir)
}

/// Start a fresh repository in `parent_dir/name`.
#[tauri::command(async)]
pub fn git_init_repository(
    name: String,
    parent_dir: String,
    description: Option<String>,
    readme: Option<bool>,
    gitignore: Option<String>,
    license: Option<String>,
) -> Result<Value, String> {
    crate::policy::check_new_repository()?;
    crate::git::init_repository(&crate::git::NewRepository {
        name: &name,
        parent: &parent_dir,
        description: description.as_deref().unwrap_or(""),
        // The form ticks this by default, and so does a caller that omits it.
        readme: readme.unwrap_or(true),
        gitignore: gitignore.as_deref().unwrap_or(""),
        license: license.as_deref().unwrap_or(""),
    })
}

/// `git init` a folder the project already watches but git doesn't track yet.
#[tauri::command(async)]
pub fn git_init_existing(folder: String) -> Result<Value, String> {
    crate::git::init_existing(&folder)
}

/// Templates, licences, and starting folder for the New Repository form.
#[tauri::command(async)]
pub fn git_repository_options() -> Value {
    crate::git::repository_options()
}

/// Suggest a commit message for the files about to be committed.
#[tauri::command(async)]
pub fn suggest_commit(folder: String, paths: Vec<String>) -> Result<Value, String> {
    let reply = |summary: String, description: String, source: &str, why: &str| {
        json!({ "summary": summary, "description": description,
                "source": source, "prompts": 0, "error": why })
    };
    let diff = match crate::git::diff(&folder, &paths) {
        Ok(d) => d,
        // No diff: fall back to the prompt index.
        Err(e) => return from_prompts(&folder, &paths, &e),
    };

    // Project instructions, digest and the indexed files the diff touches - from
    // every folder of the project, not just this repo.
    let store = crate::store::read_store();
    let project = crate::store::project_for_folder(&store, &folder);
    let context = project
        .as_deref()
        .map(|p| {
            let probe: String =
                paths.join("\n") + "\n" + &diff.chars().take(2_000).collect::<String>();
            crate::context::request_context(p, &probe, COMMIT_CONTEXT_BUDGET)
        })
        .unwrap_or_default();
    let instructions = crate::context::instructions_for("", Some(&folder)).unwrap_or_default();

    // One allowance, whichever model writes it. Spent, the prompt index still answers.
    if let Err(why) = crate::account::check(crate::account::Op::Commit) {
        return from_prompts(&folder, &paths, &why);
    }
    let cli = || {
        let (summary, description) = crate::acp::commit_message(&folder, &diff, &context)?;
        if summary.is_empty() {
            return Err("The agent returned no summary.".to_string());
        }
        crate::account::record(crate::account::Op::Commit);
        Ok(format!("{summary}\n\n{description}"))
    };
    // The hosted route counts its own call.
    let api = || {
        let (summary, description) = crate::hosted::commit_message(
            &crate::acp::diff_with_conventions(&diff, &instructions),
            &crate::hosted::place(project.as_deref(), &folder),
        )?;
        Ok(format!("{summary}\n\n{description}"))
    };
    let mut via = "agent";
    let api_tagged = || api().map(|m| format!("{API_TAG}{m}"));
    match crate::acp::oneshot(crate::acp::commit_on(), &cli, &api_tagged) {
        Ok(message) => {
            let message = match message.strip_prefix(API_TAG) {
                Some(rest) => {
                    via = "api";
                    rest.to_string()
                }
                None => message,
            };
            let (summary, description) = message
                .split_once("\n\n")
                .map(|(s, d)| (s.to_string(), d.trim().to_string()))
                .unwrap_or((message.trim().to_string(), String::new()));
            Ok(reply(summary, description, via, ""))
        }
        Err(why) => {
            log_line(&format!(
                "commit: every provider failed ({why}), using the prompt index"
            ));
            from_prompts(&folder, &paths, &why)
        }
    }
}

/// Marks a hosted answer inside [`crate::acp::oneshot`]'s single string result.
const API_TAG: &str = "\u{1}api\u{1}";

/// Room for project context in the commit ask; the diff comes on top.
const COMMIT_CONTEXT_BUDGET: usize = 6_000;

/// Last resort: the local prompt index, tagged with why the model paths didn't answer.
fn from_prompts(folder: &str, paths: &[String], why: &str) -> Result<Value, String> {
    let mut out = suggest_from_prompts(folder, paths)?;
    out["source"] = json!("prompts");
    out["error"] = json!(why);
    Ok(out)
}

/// Offline fallback: newest prompt that touched these files.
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

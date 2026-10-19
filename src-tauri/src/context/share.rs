//! The project index as agents see it: Agent Mode's context for each message,
//! and the tools OpenPrompt's MCP server hands to any agent (see `mcp.rs`).
//! One project, every folder - a frontend and a backend in separate folders
//! are one project here.
//!
//! What goes out is chosen against the request (see `focus.rs`): an agent
//! pays for the part of the project its task is about, then searches and
//! opens exact lines for the rest, rather than reading everything up front.

use serde_json::Value;

use crate::store::read_store;

use super::file::{ide_digest, trim_digest, with_files};
use super::focus::{focused_digest, read_indexed, render_paths, render_snippets};
use super::index::{index_on, settings};

/// Agent Mode: the saved context's share of a message's context...
const AGENT_DIGEST_BUDGET: usize = 3_000;
/// ...and the whole of it, the rest going to the indexed lines that match.
/// The session has the MCP tools for anything more.
const AGENT_CONTEXT_BUDGET: usize = 8_000;
/// `project_context` with `full`: the saved context, whole unless very long.
const BRIEF_BUDGET: usize = 12_000;
/// `project_context` otherwise: the part of it a task needs.
const FOCUS_BUDGET: usize = 6_000;
/// `search_project`: excerpts returned by one search.
const SEARCH_BUDGET: usize = 8_000;
/// Most files one search returns.
pub const MAX_SEARCH_FILES: usize = 8;
/// An excerpt shorter than this says less than its path.
const MIN_EXCERPT: usize = 300;

/// The OpenPrompt project `folder` belongs to - in any spelling an IDE or MCP
/// client sends (`c:\x`, `C:/x/`, `\\?\C:\x`), and from any folder inside one
/// of the project's folders; the deepest project folder wins. A folder that
/// holds project folders - a frontend and a backend opened from their parent,
/// which is what VS Code's agent reports as its workspace - is that project
/// when everything under it belongs to one project.
pub fn project_of_folder(store: &Value, folder: &str) -> Option<String> {
    let want = key(folder);
    if want.is_empty() {
        return None;
    }
    let mut best: Option<(usize, String)> = None;
    let mut below: Vec<String> = vec![];
    let ids = store["projects"]
        .as_array()?
        .iter()
        .filter_map(|p| p["id"].as_str());
    for id in ids {
        for f in crate::store::project_folders(store, id) {
            let f = key(&f);
            if f.is_empty() {
                continue;
            }
            if inside(&want, &f) {
                if best.as_ref().is_none_or(|(n, _)| f.len() > *n) {
                    best = Some((f.len(), id.to_string()));
                }
            } else if inside(&f, &want) && !below.iter().any(|b| b == id) {
                below.push(id.to_string());
            }
        }
    }
    match (best, below.len()) {
        (Some((_, id)), _) => Some(id),
        (None, 1) => below.pop(),
        _ => None, // nothing here, or several projects below it
    }
}

/// One spelling per folder, without case where the filesystem ignores it
/// (Windows, macOS).
pub(super) fn key(path: &str) -> String {
    crate::paths::path_key(path)
}

/// `path` is `folder` or somewhere under it (both already [`key`]ed).
pub(super) fn inside(path: &str, folder: &str) -> bool {
    path == folder || path.starts_with(&format!("{folder}/"))
}

/// The project an agent working in `folder` may read, or - in words the agent
/// can pass on - why there is none: not a project, paused, or context off.
pub fn shared_project(folder: &str) -> Result<String, String> {
    let store = read_store();
    let Some(id) = project_of_folder(&store, folder) else {
        return Err(format!(
            "{folder} is not in an OpenPrompt project, so there is no project index for it."
        ));
    };
    if !crate::store::is_active(&store, &id) {
        return Err("OpenPrompt is not monitoring this project right now.".into());
    }
    if !settings(&store, &id).1 {
        return Err("Project context is switched off for this project in OpenPrompt.".into());
    }
    Ok(id)
}

/// Where an agent working in `here` stands, for the MCP server's instructions
/// and tool descriptions: the project, and each of its *other* folders with
/// what is in it. A model in a frontend that is told "Backend: JavaScript,
/// Express" searches it before writing a fetch; one told only that an index
/// exists makes up `/api/users`.
pub fn workspace_scope(project_id: &str, here: &str) -> String {
    let store = read_store();
    // what each folder holds, from the index: enough to connect "the server"
    // in a prompt with the folder that has it
    let repos = crate::db::open()
        .map(|conn| super::details(&conn, &store, project_id, false)["repos"].clone())
        .unwrap_or_default();
    describe_scope(&store, &repos, project_id, here)
}

/// [`workspace_scope`] from a store and the per-folder `repos` of
/// [`super::details`].
fn describe_scope(store: &Value, repos: &Value, project_id: &str, here: &str) -> String {
    let Ok(name) = super::bundle::project_name(store, project_id) else {
        return String::new();
    };
    let folders = crate::store::project_folders(store, project_id);
    let here_key = key(here);
    let mine = |f: &String| inside(&here_key, &key(f));
    let Some(home) = folders.iter().find(|f| mine(f)) else {
        return format!("This workspace belongs to the OpenPrompt project \"{name}\".");
    };
    let others: Vec<&String> = folders.iter().filter(|f| !mine(f)).collect();
    if others.is_empty() {
        return format!("This workspace is the OpenPrompt project \"{name}\".");
    }
    let mut out = format!(
        "This workspace ({}) is one folder of the OpenPrompt project \"{name}\". Its other \
         folders are not in this workspace:\n",
        super::details::folder_name(home)
    );
    for f in others {
        out.push_str(&folder_line(repos, f));
    }
    out.push_str(
        "Code there - the API this workspace calls, a backend's routes and models, shared \
         types and config - is in the OpenPrompt index. Before writing code that talks to \
         another part of the project, call `search_project` for it instead of guessing.",
    );
    out
}

/// `- Backend: C:\code\Backend (3 indexed files, JavaScript, Express)`: one
/// folder and what the index found in it, from [`super::details`]'s `repos`.
fn folder_line(repos: &Value, folder: &str) -> String {
    let repo = repos
        .as_array()
        .and_then(|r| r.iter().find(|r| r["folder"].as_str() == Some(folder)));
    let mut what: Vec<String> = vec![];
    if let Some(r) = repo {
        if let Some(n) = r["files"].as_u64().filter(|n| *n > 0) {
            what.push(format!("{n} indexed files"));
        }
        what.extend(
            r["languages"]
                .as_array()
                .into_iter()
                .flatten()
                .take(3)
                .filter_map(|l| l["name"].as_str().map(str::to_string)),
        );
        what.extend(
            r["frameworks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(str::to_string)),
        );
    }
    format!(
        "- {}: {folder}{}\n",
        super::details::folder_name(folder),
        if what.is_empty() {
            String::new()
        } else {
            format!(" ({})", what.join(", "))
        }
    )
}

/// Projects [`projects_scope`] lists at most.
const SCOPE_PROJECTS: usize = 10;

/// The projects that span several folders and agents may read: monitored,
/// context on. `(id, name, folders)`, as the store lists them.
pub fn multi_folder_projects(store: &Value) -> Vec<(String, String, Vec<String>)> {
    store["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let id = p["id"].as_str()?;
            let folders = crate::store::project_folders(store, id);
            (folders.len() >= 2 && crate::store::is_active(store, id) && settings(store, id).1)
                .then(|| {
                    let name = p["name"].as_str().unwrap_or(id).to_string();
                    (id.to_string(), name, folders)
                })
        })
        .take(SCOPE_PROJECTS)
        .collect()
}

/// For a server that cannot tell which workspace it serves - Cursor runs one
/// for every window, and some clients start it in their own folder - every
/// project that spans several folders, each folder with what it holds. The
/// model finds its own workspace path in the list. Empty when there are none.
pub fn projects_scope() -> String {
    let store = read_store();
    let conn = crate::db::open().ok();
    describe_projects(&store, |id| {
        conn.as_ref()
            .map(|c| super::details(c, &store, id, false)["repos"].clone())
            .unwrap_or_default()
    })
}

/// [`projects_scope`] from a store and a way to read each project's `repos`.
fn describe_projects(store: &Value, repos_of: impl Fn(&str) -> Value) -> String {
    let projects = multi_folder_projects(store);
    if projects.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "OpenPrompt projects that span several folders. If your workspace is one of these \
         folders, the others belong to the same project and their code is in the OpenPrompt \
         index: before writing code that talks to them - an API's routes, models, shared \
         types - call `search_project` with your workspace as `folder` instead of guessing.\n",
    );
    for (id, name, folders) in projects {
        let repos = repos_of(&id);
        out.push_str(&format!("\nProject \"{name}\":\n"));
        for f in &folders {
            out.push_str(&folder_line(&repos, f));
        }
    }
    out
}

/// Every folder of the project with the one at `here` marked, once there are
/// at least `min` of them.
fn folders_block(store: &Value, project_id: &str, here: Option<&str>, min: usize) -> String {
    let folders = crate::store::project_folders(store, project_id);
    if folders.len() < min.max(1) {
        return String::new();
    }
    let here = here.map(key);
    let mut out = String::from(
        "## Project folders\n\nThis project spans these folders. Read across them when \
         the task touches more than one.\n\n",
    );
    for f in &folders {
        let at = here.as_deref().is_some_and(|h| inside(h, &key(f)));
        out.push_str(&format!(
            "- {f}{}\n",
            if at { " (working folder)" } else { "" }
        ));
    }
    out
}

/// Agent Mode's context for one message in `here`: the project's other folders,
/// the saved context the message is about, and the indexed lines - from any
/// folder - that match it. A single-folder project with context off gets
/// nothing.
pub fn agent_context(project_id: &str, here: &str, message: &str) -> String {
    let store = read_store();
    let mut out = folders_block(&store, project_id, Some(here), 2);
    if settings(&store, project_id).1 {
        let digest =
            focused_digest(project_id, message, AGENT_DIGEST_BUDGET, true).unwrap_or_default();
        let body = with_files(&store, project_id, &digest, message, AGENT_CONTEXT_BUDGET);
        if !body.trim().is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(body.trim_end());
            out.push('\n');
        }
    }
    out
}

/// The `project_context` tool: the saved context, then every folder. `focus`
/// (the task, in a few words) trims it to what that task needs; without one
/// it is the overview; `full` is everything saved.
pub fn project_brief(project_id: &str, here: Option<&str>, focus: &str, full: bool) -> String {
    let store = read_store();
    let mut out = if full {
        trim_digest(&ide_digest(project_id).unwrap_or_default(), BRIEF_BUDGET)
    } else {
        focused_digest(project_id, focus, FOCUS_BUDGET, true).unwrap_or_default()
    }
    .trim_end()
    .to_string();
    let folders = folders_block(&store, project_id, here, 1);
    if !folders.is_empty() {
        out.push_str("\n\n");
        out.push_str(folders.trim_end());
    }
    out.push_str(if full {
        "\n\nThe `search_project` tool searches the project index - every folder, past \
         prompts, notes and agent transcripts - for anything this summary leaves out.\n"
    } else {
        "\n\nFor more: `project_context` again with another `focus` (or `full: true` for \
         everything saved), `search_project` to find code and earlier work in any folder, \
         `read_project` to open the lines it points at.\n"
    });
    out
}

/// How much of each match `search_project` returns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Detail {
    /// One line per file: where the best match is. The cheapest look.
    Paths,
    /// The lines around each match, numbered. The default.
    Snippets,
    /// The matching ~50-line chunks whole.
    Chunks,
}

impl Detail {
    pub fn parse(s: &str) -> Self {
        match s {
            "paths" => Self::Paths,
            "chunks" => Self::Chunks,
            _ => Self::Snippets,
        }
    }
}

/// The `search_project` tool: the indexed files, prompts, notes and agent
/// transcripts that best match `query`, from every folder of the project.
pub fn search_index(project_id: &str, query: &str, limit: usize, detail: Detail) -> String {
    let store = read_store();
    if !index_on(&store, project_id) {
        return "The file index is switched off for this project in OpenPrompt.".into();
    }
    let conn = match crate::db::open() {
        Ok(c) => c,
        Err(e) => return format!("The OpenPrompt index could not be opened: {e}"),
    };
    let limit = limit.clamp(1, MAX_SEARCH_FILES);
    if detail == Detail::Chunks {
        return chunks(&conn, project_id, query, limit);
    }
    let hits = crate::db::rank_context_hits(&conn, project_id, query, limit);
    if hits.is_empty() {
        return no_match(query);
    }
    let terms = crate::db::query_terms(query);
    if detail == Detail::Paths {
        return format!(
            "Project index matches for \"{query}\" (best line of each; `read_project` opens \
             one, `detail: \"snippets\"` shows the lines around each match):\n{}",
            render_paths(&hits, &terms)
        );
    }
    format!(
        "Project index matches for \"{query}\" (the lines around each match; \
         `read_project` opens more of a file):\n{}",
        render_snippets(&hits, &terms, SEARCH_BUDGET)
    )
}

fn no_match(query: &str) -> String {
    format!(
        "Nothing in the project index matches \"{query}\". Try identifiers, file names, \
         or other words of four letters or more."
    )
}

/// Whole matching chunks, as `search_project` returned them before snippets.
fn chunks(conn: &rusqlite::Connection, project_id: &str, query: &str, limit: usize) -> String {
    let hits = crate::db::rank_context_files(conn, project_id, query, limit);
    if hits.is_empty() {
        return no_match(query);
    }
    let mut out = format!("Project index matches for \"{query}\":\n");
    let mut left = SEARCH_BUDGET;
    for (path, body) in hits {
        if left < MIN_EXCERPT {
            out.push_str(&format!("\n--- {path} --- (left out for length)\n"));
            continue;
        }
        let excerpt: String = body.chars().take(left).collect();
        let cut = excerpt.chars().count() < body.chars().count();
        left = left.saturating_sub(excerpt.chars().count() + path.chars().count() + 16);
        out.push_str(&format!(
            "\n--- {path} ---\n{}{}\n",
            excerpt.trim_end(),
            if cut { "\n… (truncated)" } else { "" }
        ));
    }
    out
}

/// The `read_project` tool: lines of one file, prompt, note or chat in the
/// project's index - the next step after a search said where to look.
pub fn read_project(
    project_id: &str,
    path: &str,
    start: Option<usize>,
    end: Option<usize>,
) -> Result<String, String> {
    if !index_on(&read_store(), project_id) {
        return Err("The file index is switched off for this project in OpenPrompt.".into());
    }
    let conn =
        crate::db::open().map_err(|e| format!("The OpenPrompt index could not be opened: {e}"))?;
    read_indexed(&conn, project_id, path, start, end)
}


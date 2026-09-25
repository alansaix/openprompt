//! The project index as agents see it: Agent Mode's context for each message,
//! and the two tools OpenPrompt's MCP server hands to any agent (see `mcp.rs`).
//! One project, every folder - a frontend and a backend in separate folders
//! are one project here.

use serde_json::Value;

use crate::store::read_store;

use super::file::{ide_digest, trim_digest, with_files};
use super::index::{index_on, settings};

/// Agent Mode: the saved context's share of a message's context...
const AGENT_DIGEST_BUDGET: usize = 5_000;
/// ...and the whole of it, the rest going to the indexed files that match.
const AGENT_CONTEXT_BUDGET: usize = 14_000;
/// `project_context`: the saved context, whole unless it is very long.
const BRIEF_BUDGET: usize = 12_000;
/// `search_project`: excerpts returned by one search.
const SEARCH_BUDGET: usize = 12_000;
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

/// One spelling per folder. Windows paths compare without case.
fn key(path: &str) -> String {
    let k = crate::paths::folder_key(path.trim());
    if cfg!(windows) {
        k.to_lowercase()
    } else {
        k
    }
}

/// `path` is `folder` or somewhere under it (both already [`key`]ed).
fn inside(path: &str, folder: &str) -> bool {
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
/// the saved context, and the indexed files - from any folder - that match the
/// message. A single-folder project with context off gets nothing.
pub fn agent_context(project_id: &str, here: &str, message: &str) -> String {
    let store = read_store();
    let mut out = folders_block(&store, project_id, Some(here), 2);
    if settings(&store, project_id).1 {
        let digest = trim_digest(
            &ide_digest(project_id).unwrap_or_default(),
            AGENT_DIGEST_BUDGET,
        );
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

/// The `project_context` tool: every folder, then the saved context.
pub fn project_brief(project_id: &str, here: Option<&str>) -> String {
    let store = read_store();
    let digest = ide_digest(project_id).unwrap_or_default();
    let mut out = trim_digest(&digest, BRIEF_BUDGET).trim_end().to_string();
    let folders = folders_block(&store, project_id, here, 1);
    if !folders.is_empty() {
        out.push_str("\n\n");
        out.push_str(folders.trim_end());
    }
    out.push_str(
        "\n\nThe `search_project` tool searches the project index - every folder, past \
         prompts, notes and agent transcripts - for anything this summary leaves out.\n",
    );
    out
}

/// The `search_project` tool: the indexed files, prompts, notes and agent
/// transcripts that best match `query`, from every folder of the project.
pub fn search_index(project_id: &str, query: &str, limit: usize) -> String {
    let store = read_store();
    if !index_on(&store, project_id) {
        return "The file index is switched off for this project in OpenPrompt.".into();
    }
    let conn = match crate::db::open() {
        Ok(c) => c,
        Err(e) => return format!("The OpenPrompt index could not be opened: {e}"),
    };
    let limit = limit.clamp(1, MAX_SEARCH_FILES);
    let hits = crate::db::rank_context_files(&conn, project_id, query, limit);
    if hits.is_empty() {
        return format!(
            "Nothing in the project index matches \"{query}\". Try identifiers, file names, \
             or other words of four letters or more."
        );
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store() -> Value {
        json!({ "projects": [
            { "id": "web", "folders": ["C:\\code\\shop\\frontend", "C:\\code\\shop\\backend"] },
            { "id": "lib", "folders": ["C:\\code\\shop\\backend\\vendor\\lib"] },
            { "id": "old", "path": "/home/me/old" },
        ]})
    }

    /// A folder is found in whatever spelling the client sends, and the
    /// deepest project folder owns what sits inside it.
    #[test]
    fn a_folder_finds_its_project() {
        let s = store();
        assert_eq!(
            project_of_folder(&s, "/home/me/old").as_deref(),
            Some("old")
        );
        assert_eq!(
            project_of_folder(&s, "/home/me/old/src/a").as_deref(),
            Some("old")
        );
        assert_eq!(
            project_of_folder(&s, "/home/me/older"),
            None,
            "a prefix is not a parent"
        );
        assert_eq!(project_of_folder(&s, ""), None);
        if cfg!(windows) {
            for spelling in [
                "C:\\code\\shop\\backend",
                "c:/code/shop/backend/",
                "\\\\?\\C:\\code\\shop\\backend\\src",
                "C:\\CODE\\Shop\\Backend",
            ] {
                assert_eq!(
                    project_of_folder(&s, spelling).as_deref(),
                    Some("web"),
                    "{spelling}"
                );
            }
            assert_eq!(
                project_of_folder(&s, "c:\\code\\shop\\backend\\vendor\\lib\\x").as_deref(),
                Some("lib"),
                "the deeper folder wins"
            );
            assert_eq!(
                project_of_folder(&s, "C:\\code\\shop"),
                None,
                "a parent holding two projects' folders is neither"
            );
        }
    }

    /// A workspace opened one level up - the parent of a frontend and a
    /// backend - is their project, as long as only one project sits below it.
    #[test]
    fn a_parent_of_one_projects_folders_is_that_project() {
        let s = json!({ "projects": [
            { "id": "shop", "folders": ["/code/shop/frontend", "/code/shop/backend"] },
            { "id": "blog", "folders": ["/code/blog"] },
        ]});
        assert_eq!(project_of_folder(&s, "/code/shop").as_deref(), Some("shop"));
        assert_eq!(
            project_of_folder(&s, "/code/shop/").as_deref(),
            Some("shop")
        );
        assert_eq!(project_of_folder(&s, "/code"), None, "two projects below");
        assert_eq!(
            project_of_folder(&s, "/code/sho"),
            None,
            "a prefix is not a parent"
        );
        // inside a project folder still wins over anything below it
        assert_eq!(
            project_of_folder(&s, "/code/blog/src").as_deref(),
            Some("blog")
        );
    }

    /// Agent Mode lists the other folders only when there are others.
    #[test]
    fn folders_are_listed_with_the_working_one_marked() {
        let s = store();
        let here = if cfg!(windows) {
            "c:/code/shop/backend/api"
        } else {
            "/nowhere"
        };
        let block = folders_block(&s, "web", Some(here), 2);
        assert!(block.contains("frontend\n"), "{block}");
        if cfg!(windows) {
            assert!(block.contains("backend (working folder)"), "{block}");
        }
        assert!(folders_block(&s, "old", Some("/home/me/old"), 2).is_empty());
        assert!(!folders_block(&s, "old", None, 1).is_empty());
    }
}

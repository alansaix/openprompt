//! The project's saved context for Enhance and agents, and cleanup of the
//! context file earlier versions wrote into project folders.

use rusqlite::Connection;
use serde_json::{json, Value};

use crate::store::read_store;

use super::bundle::{evolution, project_name, render_notes, render_work_log, tech_stack};
use super::focus::{focused_digest, focused_files};
use super::index::{index_on, settings};
use super::walk::reindex;

/// Workspace the user is currently typing in.
pub fn current_workspace(store: &Value, conn: &Connection, source: &str) -> Option<String> {
    let newest = |src: Option<&str>| -> Option<String> {
        let sql = "SELECT folder FROM prompts
                   WHERE folder IS NOT NULL AND (?1 IS NULL OR source = ?1)
                   ORDER BY at DESC, id DESC LIMIT 20";
        let mut st = conn.prepare(sql).ok()?;
        let folders: Vec<String> = st
            .query_map([src], |r| r.get::<_, String>(0))
            .ok()?
            .filter_map(Result::ok)
            .collect();
        // Newest folder that still belongs to a monitored project.
        folders.into_iter().find(|f| {
            crate::store::project_for_folder(store, f)
                .is_some_and(|p| crate::store::is_active(store, &p))
        })
    };
    newest(Some(source).filter(|s| !s.is_empty())).or_else(|| newest(None))
}

/// Enhance payload for the workspace the IDE has open: the project's saved
/// context as far as `draft` needs it, plus the indexed lines that match it.
pub fn enhance_context(source: &str, draft: &str, budget: usize) -> Option<(String, String)> {
    let store = read_store();
    let conn = crate::db::open().ok()?;
    let folder = current_workspace(&store, &conn, source)?;
    let project = crate::store::project_for_folder(&store, &folder)?;
    if !settings(&store, &project).1 {
        return None; // "Send with Enhance" is off for this project
    }
    // the hosted API and a one-shot CLI call have no tools to fetch the rest
    let digest = focused_digest(&project, draft, FOCUSED_DIGEST_BUDGET, false).ok()?;
    Some((folder, with_files(&store, &project, &digest, draft, budget)))
}

/// Context for a request made inside a project (Agent Mode drafts, role briefs,
/// commit messages): the live digest - goal, instructions, stack, and the work
/// across every folder that `draft` is about - plus the indexed lines that
/// match it. Empty when the project has context switched off.
pub fn request_context(project_id: &str, draft: &str, budget: usize) -> String {
    let store = read_store();
    if !settings(&store, project_id).1 {
        return String::new();
    }
    let digest =
        focused_digest(project_id, draft, FOCUSED_DIGEST_BUDGET, false).unwrap_or_default();
    with_files(&store, project_id, &digest, draft, budget)
}

/// A focused digest's share of an Enhance or request payload. Half the full
/// digest's: it holds what the draft is about, not everything saved.
const FOCUSED_DIGEST_BUDGET: usize = 6_000;

/// The project's own instructions for the IDE the user is typing in, or for
/// the project `folder` belongs to.
pub fn instructions_for(source: &str, folder: Option<&str>) -> Option<String> {
    let store = read_store();
    let folder = match folder {
        Some(f) if !f.is_empty() => f.to_string(),
        _ => current_workspace(&store, &crate::db::open().ok()?, source)?,
    };
    let project = crate::store::project_for_folder(&store, &folder)?;
    let (instructions, on) = settings(&store, &project);
    (on && !instructions.is_empty()).then_some(instructions)
}

/// `digest`, trimmed, followed by the lines of the indexed files that match
/// `draft` while `budget` allows and the project has its index switched on.
pub(super) fn with_files(
    store: &Value,
    project: &str,
    digest: &str,
    draft: &str,
    budget: usize,
) -> String {
    let mut out = trim_digest(digest, DIGEST_BUDGET);
    if !index_on(store, project) {
        return out; // indexed files opted out for this project
    }
    let Ok(conn) = crate::db::open() else {
        return out;
    };

    const HEADING: &str = "\n\n## Files relevant to this request\n";
    let left = budget.saturating_sub(out.chars().count() + HEADING.len());
    if left < MIN_FILE_EXCERPT {
        return out; // the digest already fills the request
    }
    // the lines around the draft's words, not whole chunks of each file
    let files = focused_files(&conn, project, draft, MAX_RELEVANT_FILES, left);
    if !files.trim().is_empty() {
        out.push_str(HEADING);
        out.push_str(&files);
    }
    out
}

/// The digest's share of the enhance payload.
const DIGEST_BUDGET: usize = 12_000;

/// Cut `digest` to `budget` chars on line boundaries, keeping the top.
pub(super) fn trim_digest(digest: &str, budget: usize) -> String {
    if digest.chars().count() <= budget {
        return digest.to_string();
    }
    let mut out = String::new();
    for line in digest.lines() {
        if out.chars().count() + line.chars().count() >= budget {
            break;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("… (older history trimmed)\n");
    out
}

/// Skip a file stub smaller than this; the path already said more.
const MIN_FILE_EXCERPT: usize = 400;

/// Even with room to spare, a rewrite needs the few files the request touches,
/// not a tour of the project.
const MAX_RELEVANT_FILES: usize = 4;

/// The project's saved context: goal and instructions, notes, stack, how the
/// work evolved and where it left off - what Enhance, Agent Mode and the MCP
/// server's `project_context` hand an agent.
pub fn ide_digest(project_id: &str) -> Result<String, String> {
    let store = read_store();
    let name = project_name(&store, project_id)?;
    let (instructions, _) = settings(&store, project_id);
    let folders = crate::store::project_folders(&store, project_id);
    let conn = crate::db::open()?;

    let mut out = format!(
        "# Saved context: {name}\n\nThis is the running context for this project, kept by \
         OpenPrompt across chats and IDEs. Treat it as where the work already is - pick up \
         from it rather than starting over, and ask before redoing anything listed below.\n"
    );
    if !instructions.is_empty() {
        out.push_str(&format!("\n## Goal & instructions\n\n{instructions}\n"));
    }
    out.push_str(&render_notes(&conn, project_id));
    out.push_str(&tech_stack(&conn, project_id));
    out.push_str(&evolution(&conn, project_id, &folders));
    out.push_str(&render_work_log(&conn, project_id, &folders));
    Ok(out)
}

/// What earlier versions wrote into a project's folders: the context file
/// (and where it sat before that), and the Cursor rule that loaded it. The MCP
/// server hands agents the same context now, so these only ever get removed.
pub(super) const CONTEXT_DIR: &str = ".openprompt";
pub(super) const CONTEXT_FILE: &str = ".openprompt/OpenPrompt.context.mdc";
pub(super) const LEGACY_CONTEXT_FILE: &str = "OpenPrompt.context.mdc";
pub(super) const CURSOR_RULE: &str = ".cursor/rules/openprompt.mdc";

/// Files that carried a fenced pointer to the context file.
const POINTER_HOSTS: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];
pub(super) const POINTER_START: &str = "<!-- openprompt:start -->";
const POINTER_END: &str = "<!-- openprompt:end -->";

/// True when `root` still holds something an earlier version wrote there.
pub(super) fn has_leftovers(root: &std::path::Path) -> bool {
    [CONTEXT_FILE, LEGACY_CONTEXT_FILE, CURSOR_RULE]
        .iter()
        .any(|f| root.join(f).is_file())
        || POINTER_HOSTS
            .iter()
            .any(|h| std::fs::read_to_string(root.join(h)).is_ok_and(|t| t.contains(POINTER_START)))
}

/// Take out of `root` what earlier versions wrote there: the context file, its
/// Cursor rule, and our fenced block in AGENTS.md / CLAUDE.md - the user's own
/// text in those stays exactly as written, and a file left empty goes. Returns
/// the paths removed or edited, relative to `root`.
pub fn remove_context_file(root: &std::path::Path) -> Vec<String> {
    let mut gone = vec![];
    for name in [CONTEXT_FILE, LEGACY_CONTEXT_FILE, CURSOR_RULE] {
        let path = root.join(name);
        // The rule's name is generic enough to be someone else's: ours pointed
        // at the context file.
        if name == CURSOR_RULE
            && !std::fs::read_to_string(&path).is_ok_and(|t| t.contains(CONTEXT_FILE))
        {
            continue;
        }
        if path.is_file() && std::fs::remove_file(&path).is_ok() {
            gone.push(name.to_string());
        }
    }
    for host in POINTER_HOSTS {
        if strip_pointer(&root.join(host)) {
            gone.push(host.to_string());
        }
    }
    // the folders go too when nothing but our own files was in them
    let dir = root.join(CONTEXT_DIR);
    if dir.is_dir() {
        let _ = std::fs::remove_file(dir.join(".gitignore"));
        let _ = std::fs::remove_dir(&dir);
    }
    let _ = std::fs::remove_dir(root.join(".cursor/rules"));
    let _ = std::fs::remove_dir(root.join(".cursor"));
    gone
}

/// [`remove_context_file`] in every folder of the project that still has
/// something to remove. Returns full paths.
pub fn remove_leftovers(project_id: &str) -> Vec<String> {
    let mut gone = vec![];
    for folder in crate::store::project_folders(&read_store(), project_id) {
        let root = std::path::Path::new(&folder);
        if has_leftovers(root) {
            gone.extend(
                remove_context_file(root)
                    .into_iter()
                    .map(|f| format!("{folder}/{f}")),
            );
        }
    }
    gone
}

/// Re-index a project, and clear out what earlier versions wrote into its folders.
pub fn autosync(conn: &Connection, project_id: &str) -> Result<Value, String> {
    // Read fresh: a job queued before a delete must not index a dead project.
    if !crate::store::project_exists(&read_store(), project_id) {
        return Err("Project not found".into());
    }
    let mut out = reindex(conn, project_id, None)?;
    let gone = remove_leftovers(project_id);
    if !gone.is_empty() {
        out["removed"] = json!(gone);
    }
    Ok(out)
}

/// Remove our block; delete the file if nothing else is in it. True = changed.
fn strip_pointer(p: &std::path::Path) -> bool {
    let Ok(cur) = std::fs::read_to_string(p) else {
        return false;
    };
    let Some(s) = cur.find(POINTER_START) else {
        return false;
    };
    let end = cur[s..]
        .find(POINTER_END)
        .map(|e| s + e + POINTER_END.len())
        .unwrap_or(cur.len());
    let rest = format!("{}{}", cur[..s].trim_end_matches('\n'), &cur[end..])
        .trim()
        .to_string();
    if rest.is_empty() {
        std::fs::remove_file(p).is_ok()
    } else {
        std::fs::write(p, rest + "\n").is_ok()
    }
}

#[cfg(test)]
mod trim_tests {
    use super::trim_digest;

    /// Aging digest is trimmed; newest entries survive.
    #[test]
    fn digest_is_bounded_and_keeps_the_newest() {
        let head = "# Saved context: OP\n\n## Goal\n\nship it\n\n## Where we left off\n\n";
        let mut digest = String::from(head);
        for i in 0..2000 {
            digest.push_str(&format!("- prompt number {i} did a thing to the code\n"));
        }
        let out = trim_digest(&digest, 2_000);
        assert!(
            out.chars().count() <= 2_000 + 30,
            "got {}",
            out.chars().count()
        );
        assert!(out.starts_with(head), "the head sections survive whole");
        assert!(
            out.contains("- prompt number 0 "),
            "newest entries (top) survive"
        );
        assert!(
            !out.contains("- prompt number 1999"),
            "oldest history is what goes"
        );
        assert!(out.ends_with("… (older history trimmed)\n"));

        // a small digest passes through untouched - no marker, no cut
        assert_eq!(trim_digest(head, 2_000), head);
    }
}

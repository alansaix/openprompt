//! Workspace context file: `.openprompt/OpenPrompt.context.mdc`.

use rusqlite::Connection;
use serde_json::{json, Value};

use crate::store::read_store;

use super::bundle::{evolution, project_name, render_notes, render_work_log, tech_stack};
use super::err;
use super::index::{index_on, repo_files_on, settings};
use super::walk::reindex;

/// One file for every IDE - not AGENTS.md / CLAUDE.md / Cursor-only rules.
pub(super) const CONTEXT_DIR: &str = ".openprompt";

pub(super) const CONTEXT_FILE: &str = ".openprompt/OpenPrompt.context.mdc";

/// Where it used to sit; cleaned up whenever the new one is written.
pub(super) const LEGACY_CONTEXT_FILE: &str = "OpenPrompt.context.mdc";

/// Cursor always-on frontmatter; other IDEs read the markdown body.
const MDC_HEADER: &str =
    "---\ndescription: OpenPrompt saved project context\nalwaysApply: true\n---\n\n";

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
/// context, built now rather than read from a context file in the folder (the
/// folder may have none), plus the indexed files that match `draft`.
pub fn enhance_context(source: &str, draft: &str, budget: usize) -> Option<(String, String)> {
    let store = read_store();
    let conn = crate::db::open().ok()?;
    let folder = current_workspace(&store, &conn, source)?;
    let project = crate::store::project_for_folder(&store, &folder)?;
    if !settings(&store, &project).1 {
        return None; // "Send with Enhance" is off for this project
    }
    let digest = ide_digest(&project).ok()?;
    Some((folder, with_files(&store, &project, &digest, draft, budget)))
}

/// Context for a request made inside a project (Agent Mode drafts, role briefs,
/// commit messages): the live digest - goal, instructions, stack, work log
/// across every folder - plus the indexed files that match `draft`. Empty when
/// the project has context switched off.
pub fn request_context(project_id: &str, draft: &str, budget: usize) -> String {
    let store = read_store();
    if !settings(&store, project_id).1 {
        return String::new();
    }
    let digest = ide_digest(project_id).unwrap_or_default();
    with_files(&store, project_id, &digest, draft, budget)
}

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

/// `digest`, trimmed, followed by the indexed files that match `draft` while
/// `budget` allows and the project has its index switched on.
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

    let mut left = budget.saturating_sub(out.chars().count());
    if left < MIN_FILE_EXCERPT {
        return out; // the digest already fills the request
    }
    let ranked = crate::db::rank_context_files(&conn, project, draft, MAX_RELEVANT_FILES);
    if ranked.is_empty() {
        return out;
    }
    out.push_str("\n\n## Files relevant to this request\n");
    for (path, content) in ranked {
        if left < MIN_FILE_EXCERPT {
            break;
        }
        // leave room for the header, and never emit a stub too small to read
        let room = left.saturating_sub(path.chars().count() + 16);
        let body: String = content.chars().take(room).collect();
        let cut = body.chars().count() < content.chars().count();
        left = left.saturating_sub(body.chars().count() + path.chars().count() + 16);
        out.push_str(&format!(
            "\n--- {path} ---\n{body}{}\n",
            if cut { "\n… (truncated)" } else { "" }
        ));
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

/// Digest written into the repo: goal, stack, evolution, work log.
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

/// Write or remove `OpenPrompt.context.mdc` in the project's folders.
pub fn sync_ide_files(project_id: &str, write: bool) -> Result<Value, String> {
    let store = read_store();
    if write && !settings(&store, project_id).1 {
        return Err("Send with Enhance is off for this project.".into());
    }
    let folders = crate::store::project_folders(&store, project_id);
    if folders.is_empty() {
        return Err("This project has no folders - add one first.".into());
    }
    let digest = if write {
        Some(ide_digest(project_id)?)
    } else {
        None
    };
    let mut written = vec![];
    let mut failed = vec![];
    for folder in &folders {
        let root = std::path::Path::new(folder);
        if !root.is_dir() {
            failed.push(json!({ "folder": folder, "why": "folder not found" }));
            continue;
        }
        match write_context_file(root, digest.as_deref()) {
            // Full path: the filename alone is useless with several watched folders.
            Ok(files) => written.extend(files.into_iter().map(|f| format!("{folder}/{f}"))),
            Err(why) => failed.push(json!({ "folder": folder, "why": why })),
        }
    }
    if written.is_empty() && !failed.is_empty() {
        return Err(format!(
            "Couldn't write the context file: {}",
            failed
                .iter()
                .map(|f| f["why"].as_str().unwrap_or("failed").to_string())
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    Ok(json!({ "folders": folders, "written": written, "failed": failed }))
}

fn context_file_present(folder: &str) -> bool {
    let root = std::path::Path::new(folder);
    root.join(CONTEXT_FILE).is_file() || root.join(LEGACY_CONTEXT_FILE).is_file()
}

/// Write the context file into the project's folders if it wants one there,
/// or take it out if not - what Sync does after rebuilding the index.
pub fn apply_repo_files(project_id: &str) -> Result<Value, String> {
    sync_ide_files(project_id, repo_files_on(&read_store(), project_id))
}

/// Keep the context file current in every folder that already has one - or,
/// once the project no longer wants it in its folders, take it out.
pub fn refresh_context_file_if_present(project_id: &str) -> Option<Value> {
    let store = read_store();
    let folders: Vec<String> = crate::store::project_folders(&store, project_id)
        .into_iter()
        .filter(|f| context_file_present(f))
        .collect();
    if folders.is_empty() {
        return None;
    }
    if !repo_files_on(&store, project_id) {
        let mut removed = vec![];
        for folder in folders {
            if let Ok(files) = write_context_file(std::path::Path::new(&folder), None) {
                removed.extend(files.into_iter().map(|f| format!("{folder}/{f}")));
            }
        }
        return (!removed.is_empty()).then(|| json!({ "removed": removed }));
    }
    if !settings(&store, project_id).1 {
        return None;
    }
    let digest = ide_digest(project_id).ok()?;
    let mut written = vec![];
    // IDE agents load it at the start of every chat.
    for folder in folders {
        if let Ok(files) = write_context_file(std::path::Path::new(&folder), Some(&digest)) {
            written.extend(files.into_iter().map(|f| format!("{folder}/{f}")));
        }
    }
    if written.is_empty() {
        return None; // already current
    }
    Some(json!({ "written": written }))
}

/// Re-index a project and rewrite its context file.
pub fn autosync(conn: &Connection, project_id: &str) -> Result<Value, String> {
    let mut out = reindex(conn, project_id, None)?;
    if let Some(w) = refresh_context_file_if_present(project_id) {
        out["contextFile"] = w;
    }
    Ok(out)
}

/// Put `digest` into [`CONTEXT_FILE`] under `root`, or delete it with `None`.
pub fn remove_context_file(root: &std::path::Path) {
    let _ = write_context_file(root, None);
}

/// The files that make the context load automatically in a fresh chat.
pub(super) const CURSOR_RULE: &str = ".cursor/rules/openprompt.mdc";

const POINTER_HOSTS: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];

pub(super) const POINTER_START: &str = "<!-- openprompt:start -->";

const POINTER_END: &str = "<!-- openprompt:end -->";

const POINTER_BODY: &str =
    "At the start of each session, read `.openprompt/OpenPrompt.context.mdc` \
- OpenPrompt keeps this project's saved context there (goal, tech stack, how the work has \
evolved, where it left off). Pick up from that file rather than starting over. The project \
can span several folders: when the `openprompt` MCP server is available, its `search_project` \
tool searches all of them, plus past prompts and notes.";

/// Append the pointer block, or bring an older wording of it up to date.
/// True = file changed.
fn ensure_pointer(p: &std::path::Path) -> bool {
    let cur = std::fs::read_to_string(p).unwrap_or_default();
    let block = format!("{POINTER_START}\n{POINTER_BODY}\n{POINTER_END}");
    if cur.contains(&block) {
        return false;
    }
    let next = match cur.find(POINTER_START) {
        // Ours, in an older wording: replace it where it stands.
        Some(s) => {
            let end = cur[s..]
                .find(POINTER_END)
                .map(|e| s + e + POINTER_END.len())
                .unwrap_or(cur.len());
            format!("{}{block}{}", &cur[..s], &cur[end..])
        }
        None => {
            let sep = if cur.is_empty() {
                ""
            } else if cur.ends_with('\n') {
                "\n"
            } else {
                "\n\n"
            };
            format!("{cur}{sep}{block}\n")
        }
    };
    std::fs::write(p, next).is_ok()
}

/// Remove our block; delete the file if empty. True = something was removed.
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

pub(super) fn write_context_file(
    root: &std::path::Path,
    digest: Option<&str>,
) -> Result<Vec<String>, String> {
    let path = root.join(CONTEXT_FILE);
    let legacy = root.join(LEGACY_CONTEXT_FILE);
    match digest {
        Some(d) => {
            let mut touched = vec![];
            let body = format!("{MDC_HEADER}{d}");
            if std::fs::read_to_string(&path).unwrap_or_default() != body {
                let dir = path.parent().ok_or("bad context path")?;
                std::fs::create_dir_all(dir).map_err(err)?;
                // Ignore our own generated file so it never lands in commits.
                let ignore = dir.join(".gitignore");
                if !ignore.exists() {
                    let _ = std::fs::write(
                        &ignore,
                        "# OpenPrompt-generated; regenerated on every sync\n*\n",
                    );
                }
                std::fs::write(&path, body).map_err(err)?;
                let _ = std::fs::remove_file(&legacy); // superseded by the .openprompt copy
                touched.push(CONTEXT_FILE.to_string());
            }
            let rule = root.join(CURSOR_RULE);
            let rule_body = format!("{MDC_HEADER}{POINTER_BODY}\n");
            if std::fs::read_to_string(&rule).ok().as_deref() != Some(rule_body.as_str()) {
                if let Some(dir) = rule.parent() {
                    std::fs::create_dir_all(dir).map_err(err)?;
                }
                std::fs::write(&rule, &rule_body).map_err(err)?;
                touched.push(CURSOR_RULE.to_string());
            }
            for host in POINTER_HOSTS {
                if ensure_pointer(&root.join(host)) {
                    touched.push(host.to_string());
                }
            }
            Ok(touched)
        }
        None => {
            let mut gone = vec![];
            let rule = root.join(CURSOR_RULE);
            for (p, name) in [
                (&path, CONTEXT_FILE),
                (&legacy, LEGACY_CONTEXT_FILE),
                (&rule, CURSOR_RULE),
            ] {
                if p.exists() {
                    std::fs::remove_file(p).map_err(err)?;
                    gone.push(name.to_string());
                }
            }
            for host in POINTER_HOSTS {
                if strip_pointer(&root.join(host)) {
                    gone.push(host.to_string());
                }
            }
            // take the folders with them when nothing but our own files is left
            let dir = root.join(CONTEXT_DIR);
            if dir.is_dir() {
                let _ = std::fs::remove_file(dir.join(".gitignore"));
                let _ = std::fs::remove_dir(&dir);
            }
            let _ = std::fs::remove_dir(root.join(".cursor/rules"));
            let _ = std::fs::remove_dir(root.join(".cursor"));
            Ok(gone)
        }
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

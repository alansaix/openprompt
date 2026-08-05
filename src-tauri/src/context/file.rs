//! The one context file any IDE can read: `.openprompt/OpenPrompt.context.mdc`.
//!
//! Written to the workspace folder rather than kept in the app, because the
//! point is that the user (and their IDE) can see exactly what steers Enhance.

use rusqlite::Connection;
use serde_json::{json, Value};

use crate::store::read_store;

use super::bundle::{evolution, project_name, render_work_log, tech_stack};
use super::err;
use super::index::{index_on, settings};
use super::walk::reindex;

/// One file for every IDE — not AGENTS.md / CLAUDE.md / Cursor-only rules.
///
/// It lives in a dot-directory for a reason beyond tidiness: both tree walks
/// (here and in [`crate::track`]) skip hidden entries, so rewriting the context
/// can never register as a file change — which would re-index, which would
/// rewrite the context, forever. At the workspace root it was inside its own
/// input.
pub(super) const CONTEXT_DIR: &str = ".openprompt";

pub(super) const CONTEXT_FILE: &str = ".openprompt/OpenPrompt.context.mdc";

/// Where it used to sit; cleaned up whenever the new one is written.
pub(super) const LEGACY_CONTEXT_FILE: &str = "OpenPrompt.context.mdc";

/// Frontmatter so Cursor treats it as an always-on rule; other IDEs just read
/// the markdown body.
const MDC_HEADER: &str =
    "---\ndescription: OpenPrompt saved project context\nalwaysApply: true\n---\n\n";

/// The workspace the user is currently typing in, as best we can tell from a
/// menu-bar click: the folder of the newest prompt captured from `source` (the
/// IDE the draft is sitting in), falling back to the newest from any IDE.
///
/// The tray hands us a process, not a workspace, so recent capture history is
/// the signal available. Keying on the IDE first is what keeps two editors open
/// on two projects apart.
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
        // the newest folder that still belongs to a monitored project — a
        // deleted or paused project's folder is not where we are working now
        folders.into_iter().find(|f| {
            crate::store::project_for_folder(store, f)
                .is_some_and(|p| crate::store::is_active(store, &p))
        })
    };
    newest(Some(source).filter(|s| !s.is_empty())).or_else(|| newest(None))
}

/// The project context file for the workspace an IDE currently has open, read
/// straight off disk — this is what Enhance sends.
///
/// Deliberately the file and not a freshly assembled digest: the file is what
/// the user can see, edit, and version, so what steers Enhance is exactly what
/// sits in their repo. No file means no context, and Enhance runs on the raw
/// draft.
pub fn context_file_for(source: &str) -> Option<(String, String)> {
    let store = read_store();
    let conn = crate::db::open().ok()?;
    let folder = current_workspace(&store, &conn, source)?;
    let project = crate::store::project_for_folder(&store, &folder)?;
    if !settings(&store, &project).1 {
        return None; // "Send with Enhance" is off for this project
    }
    let root = std::path::Path::new(&folder);
    let body = std::fs::read_to_string(root.join(CONTEXT_FILE))
        .or_else(|_| std::fs::read_to_string(root.join(LEGACY_CONTEXT_FILE)))
        .ok()?;
    // strip the Cursor frontmatter; it is plumbing, not context
    let body = body.strip_prefix(MDC_HEADER).unwrap_or(&body).trim();
    if body.is_empty() {
        return None;
    }
    Some((folder, body.to_string()))
}

/// What Enhance sends: the workspace's context file, plus the contents of the
/// indexed files that actually match this draft, up to `budget` chars.
///
/// The context file alone names the key files but carries none of their code —
/// good for an IDE agent that can open them, useless to a rewrite endpoint that
/// can't. So the draft picks a handful of files and their contents ride along.
/// Retrieval only became worth doing once the request limit went from 8 KB to
/// 40 KB; below that the digest already filled the budget on its own.
pub fn enhance_context(source: &str, draft: &str, budget: usize) -> Option<(String, String)> {
    let (folder, digest) = context_file_for(source)?;
    let store = read_store();
    let project = crate::store::project_for_folder(&store, &folder)?;
    let mut out = trim_digest(&digest, DIGEST_BUDGET);
    if !index_on(&store, &project) {
        return Some((folder, out)); // indexed files opted out for this project
    }
    let Ok(conn) = crate::db::open() else {
        return Some((folder, out));
    };

    let mut left = budget.saturating_sub(out.chars().count());
    if left < MIN_FILE_EXCERPT {
        return Some((folder, out)); // the digest already fills the request
    }
    // None (model missing/offline) just narrows ranking to BM25 + recency
    let query_vec = crate::embed::embed_query(draft);
    let ranked =
        crate::db::rank_context_files(&conn, &project, draft, query_vec.as_deref(), MAX_RELEVANT_FILES);
    if ranked.is_empty() {
        return Some((folder, out));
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
    Some((folder, out))
}

/// The digest's share of the enhance payload. The context file grows with the
/// project — every prompt adds a work-log line — and past this size the old
/// history costs tokens and latency without sharpening the rewrite. The log is
/// newest-first, so cutting from the bottom drops exactly the oldest entries;
/// the file-excerpt budget (draft-relevant, ranked) is untouched.
const DIGEST_BUDGET: usize = 12_000;

/// Cut `digest` to `budget` chars on line boundaries, keeping the top — goal,
/// stack, and the newest work-log entries — and saying that history was cut,
/// so the model doesn't read the log as complete.
fn trim_digest(digest: &str, budget: usize) -> String {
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

/// Below this there is no point including a file — a 200-char stub of source
/// tells the model less than the path already did.
const MIN_FILE_EXCERPT: usize = 400;

/// Even with room to spare, a rewrite doesn't improve past a handful of files.
const MAX_RELEVANT_FILES: usize = 8;

/// The digest written into the repo: the user's goal, the detected stack,
/// how the work has evolved, and where it left off. No file contents and no
/// path inventory — the agent is sitting in the repo and can explore it; what
/// it can't see is the history, so the history is what this file carries.
pub fn ide_digest(project_id: &str) -> Result<String, String> {
    let store = read_store();
    let name = project_name(&store, project_id)?;
    let (instructions, _) = settings(&store, project_id);
    let folders = crate::store::project_folders(&store, project_id);
    let conn = crate::db::open()?;

    let mut out = format!(
        "# Saved context: {name}\n\nThis is the running context for this project, kept by \
         OpenPrompt across chats and IDEs. Treat it as where the work already is — pick up \
         from it rather than starting over, and ask before redoing anything listed below.\n"
    );
    if !instructions.is_empty() {
        out.push_str(&format!("\n## Goal & instructions\n\n{instructions}\n"));
    }
    out.push_str(&tech_stack(&conn, project_id));
    out.push_str(&evolution(&conn, project_id, &folders));
    out.push_str(&render_work_log(&conn, project_id, &folders));
    Ok(out)
}

/// Write (`true`) or remove (`false`) `OpenPrompt.context.mdc` in the project's
/// workspace folder.
/// Every folder of the project gets its own copy: each one is a workspace an
/// IDE may be opened on, and each needs the context file sitting there for the
/// agent to pick up.
pub fn sync_ide_files(project_id: &str, write: bool) -> Result<Value, String> {
    let store = read_store();
    if write && !settings(&store, project_id).1 {
        return Err("Send with Enhance is off for this project.".into());
    }
    let folders = crate::store::project_folders(&store, project_id);
    if folders.is_empty() {
        return Err("This project has no folders — add one first.".into());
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
            // report the full path: "OpenPrompt.context.mdc" alone is useless
            // when a project watches three folders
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

/// Refresh the context file in every folder that already has one — called
/// after each index/sync so a written context never goes stale. No-op where
/// the file isn't there: writing it is opt-in per folder.
pub fn refresh_context_file_if_present(project_id: &str) -> Option<Value> {
    let store = read_store();
    if !settings(&store, project_id).1 {
        return None;
    }
    let digest = ide_digest(project_id).ok()?;
    let mut written = vec![];
    // written into every folder unconditionally: the context file is now kept
    // up to date for the user rather than opted into, because Enhance reads it
    // and stale-or-absent is the failure they would never see coming
    for folder in crate::store::project_folders(&store, project_id) {
        if let Ok(files) = write_context_file(std::path::Path::new(&folder), Some(&digest)) {
            written.extend(files.into_iter().map(|f| format!("{folder}/{f}")));
        }
    }
    if written.is_empty() {
        return None; // already current
    }
    Some(json!({ "written": written }))
}

/// Re-index a project and rewrite its context file. This is the automatic
/// path: whatever marked the project dirty (a new prompt, a file change, a
/// fresh project) ends here, so the `.mdc` Enhance reads is never behind the
/// work it describes.
pub fn autosync(conn: &Connection, project_id: &str) -> Result<Value, String> {
    let mut out = reindex(conn, project_id, None)?;
    if let Some(w) = refresh_context_file_if_present(project_id) {
        out["contextFile"] = w;
    }
    Ok(out)
}

/// Put `digest` into [`CONTEXT_FILE`] under `root`, or delete it with `None`.
/// Returns the files touched — unchanged content is skipped.
/// Take our generated files out of a folder that is no longer ours — used when
/// a folder is dropped from a project, or the project is deleted. Best effort:
/// a folder the user already deleted is not an error.
pub fn remove_context_file(root: &std::path::Path) {
    let _ = write_context_file(root, None);
}

/// The files that make the context load automatically in a fresh chat. The
/// `.mdc` in `.openprompt/` is auto-read by nothing — Cursor loads
/// `.cursor/rules/`, Claude Code loads `CLAUDE.md`, Antigravity/Codex load
/// `AGENTS.md` — so each of those gets a short pointer to it. The Cursor rule
/// file is ours by name and freely rewritten; AGENTS.md / CLAUDE.md belong to
/// the user, so they only ever get a marker-fenced block appended, and removal
/// touches nothing outside the markers.
pub(super) const CURSOR_RULE: &str = ".cursor/rules/openprompt.mdc";

const POINTER_HOSTS: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];

pub(super) const POINTER_START: &str = "<!-- openprompt:start -->";

const POINTER_END: &str = "<!-- openprompt:end -->";

const POINTER_BODY: &str = "At the start of each session, read `.openprompt/OpenPrompt.context.mdc` \
— OpenPrompt keeps this project's saved context there (goal, tech stack, how the work has \
evolved, where it left off). Pick up from that file rather than starting over.";

/// Append the pointer block unless already present. True = file changed.
fn ensure_pointer(p: &std::path::Path) -> bool {
    let cur = std::fs::read_to_string(p).unwrap_or_default();
    if cur.contains(POINTER_START) {
        return false;
    }
    let sep = if cur.is_empty() {
        ""
    } else if cur.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    std::fs::write(
        p,
        format!("{cur}{sep}{POINTER_START}\n{POINTER_BODY}\n{POINTER_END}\n"),
    )
    .is_ok()
}

/// Remove our block; delete the file when nothing else is in it. True =
/// something was removed.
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

pub(super) fn write_context_file(root: &std::path::Path, digest: Option<&str>) -> Result<Vec<String>, String> {
    let path = root.join(CONTEXT_FILE);
    let legacy = root.join(LEGACY_CONTEXT_FILE);
    match digest {
        Some(d) => {
            let mut touched = vec![];
            let body = format!("{MDC_HEADER}{d}");
            if std::fs::read_to_string(&path).unwrap_or_default() != body {
                let dir = path.parent().ok_or("bad context path")?;
                std::fs::create_dir_all(dir).map_err(err)?;
                // A file rewritten on every prompt has no business in someone's
                // commits, and the folder ignoring itself beats editing their
                // .gitignore. Written once; a user who deletes it means it.
                let ignore = dir.join(".gitignore");
                if !ignore.exists() {
                    let _ = std::fs::write(&ignore, "# OpenPrompt-generated; regenerated on every sync\n*\n");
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

    /// An aging project's digest must stop growing the enhance payload: the
    /// head (goal, stack) and the newest work-log entries survive, the oldest
    /// history falls off, and the cut is announced so the model doesn't read
    /// the log as complete.
    #[test]
    fn digest_is_bounded_and_keeps_the_newest() {
        let head = "# Saved context: OP\n\n## Goal\n\nship it\n\n## Where we left off\n\n";
        let mut digest = String::from(head);
        for i in 0..2000 {
            digest.push_str(&format!("- prompt number {i} did a thing to the code\n"));
        }
        let out = trim_digest(&digest, 2_000);
        assert!(out.chars().count() <= 2_000 + 30, "got {}", out.chars().count());
        assert!(out.starts_with(head), "the head sections survive whole");
        assert!(out.contains("- prompt number 0 "), "newest entries (top) survive");
        assert!(!out.contains("- prompt number 1999"), "oldest history is what goes");
        assert!(out.ends_with("… (older history trimmed)\n"));

        // a small digest passes through untouched — no marker, no cut
        assert_eq!(trim_digest(head, 2_000), head);
    }
}

//! Per-project context: custom instructions, an indexed set of files, and the
//! prompt history already in SQLite — assembled two ways.
//!
//! - [`block`] is appended to an Enhance request so the rewrite knows the
//!   project's rules, its earlier prompts, and its key files.
//! - [`bundle`] is the same material as standalone markdown, handed to whatever
//!   IDE the user moves to (clipboard, or the `get_project_context` MCP tool in
//!   [`crate::mcp`]) so the codebase never has to be re-explained.
//!
//! Instructions and the on/off switch live on the project object in store.json;
//! indexed files live in the `context_files` table (see [`crate::db`]).

use std::path::Path;

use rusqlite::{params, Connection};
use serde_json::{json, Value};

use crate::store::{now_ms, read_store};

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

// ponytail: whole files as text in SQLite, same as track.rs's baseline.
// Content-hash + blob dedupe only if someone indexes a whole monorepo.
const MAX_FILE_BYTES: u64 = 256 * 1024;
/// How much indexed-file text one Enhance request may carry.
const ENHANCE_BUDGET: usize = 8_000;
/// …and one cross-IDE bundle. Larger, because it replaces re-explaining.
const BUNDLE_BUDGET: usize = 24_000;
/// Recent prompts carried in a bundle (Enhance uses BM25-related ones instead).
const BUNDLE_PROMPTS: usize = 20;

/// `(instructions, enabled)` for a project — both stored on the project object
/// in store.json. Missing means no instructions and context on.
pub fn settings(store: &Value, project_id: &str) -> (String, bool) {
    let Some(p) = store["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(project_id)))
    else {
        return (String::new(), true);
    };
    (
        p["instructions"].as_str().unwrap_or("").trim().to_string(),
        p["contextOn"].as_bool().unwrap_or(true),
    )
}

/// Whether indexed files are fed into Enhance. Off leaves instructions and
/// prompts alone — same idea as Cursor's codebase-index toggle. Default on.
pub fn index_on(store: &Value, project_id: &str) -> bool {
    store["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(project_id)))
        .and_then(|p| p["indexOn"].as_bool())
        .unwrap_or(true)
}

/// A file that can go in a prompt: readable, UTF-8, and small enough. The Err
/// string is shown to the user, so it says why rather than how it failed.
fn read_text(p: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(p).map_err(|_| "not found".to_string())?;
    if meta.is_dir() {
        return Err("is a folder".into());
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!("larger than {} KB", MAX_FILE_BYTES / 1024));
    }
    let bytes = std::fs::read(p).map_err(err)?;
    String::from_utf8(bytes).map_err(|_| "not a text file".to_string())
}

fn upsert(conn: &Connection, project_id: &str, path: &str, text: &str) -> Result<(), String> {
    conn.execute(
        "INSERT OR REPLACE INTO context_files(project_id, path, content, at)
         VALUES (?1, ?2, ?3, ?4)",
        params![project_id, path, text, now_ms() as i64],
    )
    .map_err(err)?;
    Ok(())
}

/// User-added roots (files or folders) for this project's index. Stored on the
/// project object so the UI can show / delete them without scanning the DB.
pub fn user_paths(store: &Value, project_id: &str) -> Vec<String> {
    store["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(project_id)))
        .and_then(|p| p["indexPaths"].as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn write_user_paths(project_id: &str, paths: &[String]) -> Result<(), String> {
    let mut store = read_store();
    let proj = store["projects"]
        .as_array_mut()
        .ok_or("corrupt store")?
        .iter_mut()
        .find(|p| p["id"].as_str() == Some(project_id))
        .ok_or("Project not found")?;
    proj["indexPaths"] = json!(paths);
    crate::store::write_store(&store)
}

/// Absolute paths of files changed by this project's prompts (deduped).
fn prompt_change_paths(conn: &Connection, project_id: &str) -> Vec<String> {
    conn.prepare(
        "SELECT DISTINCT c.path FROM changes c
         JOIN prompts p ON p.id = c.prompt_id
         WHERE p.project_id = ?1
         ORDER BY c.path",
    )
    .and_then(|mut st| {
        let rows = st.query_map([project_id], |r| r.get::<_, String>(0))?;
        rows.collect()
    })
    .unwrap_or_default()
}

fn prompt_count(conn: &Connection, project_id: &str) -> usize {
    conn.query_row(
        "SELECT COUNT(*) FROM prompts WHERE project_id = ?1",
        [project_id],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0) as usize
}

/// Summary the Context panel shows: prompts, user paths, materialized files.
pub fn summary(conn: &Connection, store: &Value, project_id: &str) -> Value {
    let roots = user_paths(store, project_id);
    let paths: Vec<Value> = roots
        .iter()
        .map(|p| {
            json!({
                "path": p,
                "kind": if Path::new(p).is_dir() { "folder" } else { "file" },
            })
        })
        .collect();
    json!({
        "promptCount": prompt_count(conn, project_id),
        "changeFileCount": prompt_change_paths(conn, project_id).len(),
        "paths": paths,
        "fileCount": list(conn, project_id).len(),
    })
}

/// Add user file/folder roots, then rebuild the index (prompts + paths).
pub fn add_paths(
    conn: &Connection,
    project_id: &str,
    paths: &[String],
    on_progress: Option<&mut dyn FnMut(Value)>,
) -> Result<Value, String> {
    let mut roots = user_paths(&read_store(), project_id);
    let mut skipped = vec![];
    for p in paths {
        let path = p.trim();
        if path.is_empty() {
            continue;
        }
        if !Path::new(path).exists() {
            skipped.push(json!({ "path": path, "why": "not found" }));
            continue;
        }
        if !roots.iter().any(|r| r == path) {
            roots.push(path.to_string());
        }
    }
    write_user_paths(project_id, &roots)?;
    let mut out = reindex(conn, project_id, on_progress)?;
    out["skipped"] = json!(skipped);
    Ok(out)
}

/// Remove user roots (empty = clear all user paths), then rebuild.
pub fn remove_paths(
    conn: &Connection,
    project_id: &str,
    paths: &[String],
    on_progress: Option<&mut dyn FnMut(Value)>,
) -> Result<Value, String> {
    if paths.is_empty() {
        write_user_paths(project_id, &[])?;
    } else {
        let drop: std::collections::HashSet<&str> =
            paths.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        let roots: Vec<String> = user_paths(&read_store(), project_id)
            .into_iter()
            .filter(|r| !drop.contains(r.as_str()))
            .collect();
        write_user_paths(project_id, &roots)?;
    }
    reindex(conn, project_id, on_progress)
}

/// Wipe user paths and materialized file contents. Prompts stay in SQLite.
pub fn clear(conn: &Connection, project_id: &str) -> Result<usize, String> {
    write_user_paths(project_id, &[])?;
    conn.execute("DELETE FROM context_files WHERE project_id = ?1", [project_id])
        .map_err(err)
}

// -- walking a user-chosen folder (not the whole project by default) --

/// Directories that are never source: dependencies, build output, caches.
const SKIP_DIRS: [&str; 14] = [
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "vendor",
    "coverage",
    "__pycache__",
    "venv",
    "bin",
    "obj",
    "Pods",
    "DerivedData",
    "gen",
];
/// Text files that carry no signal: lockfiles are enormous and say nothing.
const SKIP_NAMES: [&str; 9] = [
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "Cargo.lock",
    "poetry.lock",
    "composer.lock",
    "Gemfile.lock",
    "go.sum",
    "amplify_outputs.json",
];
/// Generated or machine-authored text: bundles, sourcemaps, snapshots, vector art.
const SKIP_SUFFIXES: [&str; 8] = [
    ".min.js",
    ".min.css",
    ".map",
    ".lock",
    ".snap",
    ".svg",
    ".d.ts",
    ".pb.go",
];
/// Files that may hold a credential. A generated context is copied into the
/// database and then into prompts sent to a model, so this list is not a
/// tidiness filter like the ones above — a miss here leaks a secret. Dotfiles
/// (`.env`, `.env.local`) are already skipped by the walk; these are the ones
/// that slip past it, which is exactly how `env.local` got indexed in testing.
const SKIP_SECRET_NAMES: [&str; 5] = ["credentials", "id_rsa", "id_ed25519", "npmrc", "netrc"];
const SKIP_SECRET_SUFFIXES: [&str; 7] = [
    ".pem", ".key", ".p12", ".pfx", ".keystore", ".jks", ".ovpn",
];

fn is_secret(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with("env.")
        || n.ends_with(".env")
        || n == "env"
        || n.contains("secret")
        || SKIP_SECRET_NAMES.contains(&n.as_str())
        || SKIP_SECRET_SUFFIXES.iter().any(|s| n.ends_with(s))
}

/// Cap on files pulled from one user-added folder.
const MAX_FOLDER_FILES: usize = 600;

fn is_source(rel: &str, name: &str) -> bool {
    !is_secret(name)
        && !SKIP_NAMES.contains(&name)
        && !SKIP_SUFFIXES.iter().any(|s| name.ends_with(s))
        && !rel.split('/').any(|seg| SKIP_DIRS.contains(&seg))
}

/// Walk a user-chosen folder; returns `(absolute path, content)` for source files.
fn collect_tree(root: &Path) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push(p);
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let rel = p
                .strip_prefix(root)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            if !is_source(&rel, &name) {
                continue;
            }
            if let Ok(text) = read_text(&p) {
                out.push((p.to_string_lossy().into_owned(), text));
                if out.len() >= MAX_FOLDER_FILES {
                    return out;
                }
            }
        }
    }
    out
}

/// Emit index progress, throttled so the webview isn't flooded (every-file IPC
/// freezes the UI). Always emits the first, last, and every 25th tick.
fn emit_progress(
    on_progress: &mut Option<&mut dyn FnMut(Value)>,
    phase: &str,
    done: usize,
    total: usize,
    file: &str,
    step: &str,
) {
    let total = total.max(1);
    if !(done == 1 || done == total || done % 50 == 0) {
        return;
    }
    if let Some(cb) = on_progress.as_mut() {
        cb(json!({
            "phase": phase,
            "done": done,
            "total": total,
            "file": file,
            "step": step,
        }));
    }
}

/// Rebuild the index: (1) files changed by saved prompts, (2) user-added
/// files/folders. Replaces `context_files` for the project.
pub fn reindex(
    conn: &Connection,
    project_id: &str,
    mut on_progress: Option<&mut dyn FnMut(Value)>,
) -> Result<Value, String> {
    let store = read_store();
    let changes = prompt_change_paths(conn, project_id);
    // A project's own folders are part of its index now — the codebase is the
    // context, not just the files prompts happened to touch. User-added roots
    // stay on top for anything outside those folders.
    let mut roots = crate::store::project_folders(&store, project_id);
    for p in user_paths(&store, project_id) {
        if !roots.contains(&p) {
            roots.push(p);
        }
    }
    let prompts = prompt_count(conn, project_id);

    if let Some(cb) = on_progress.as_mut() {
        cb(json!({
            "phase": "scanning",
            "scanned": changes.len() + roots.len(),
            "kept": 0,
            "prompts": prompts,
        }));
    }

    let mut files: Vec<(String, String)> = vec![];
    let mut seen = std::collections::HashSet::new();

    for (i, path) in changes.iter().enumerate() {
        if let Ok(text) = read_text(Path::new(path)) {
            if seen.insert(path.clone()) {
                files.push((path.clone(), text));
            }
        }
        emit_progress(
            &mut on_progress,
            "indexing",
            i + 1,
            changes.len(),
            path,
            "prompts",
        );
    }

    for root in &roots {
        let pb = Path::new(root);
        let batch = if pb.is_dir() {
            collect_tree(pb)
        } else if let Ok(text) = read_text(pb) {
            vec![(root.clone(), text)]
        } else {
            vec![]
        };
        let batch_len = batch.len();
        for (i, (path, text)) in batch.into_iter().enumerate() {
            if seen.insert(path.clone()) {
                files.push((path.clone(), text));
            }
            emit_progress(
                &mut on_progress,
                "indexing",
                i + 1,
                batch_len,
                &path,
                "paths",
            );
        }
    }

    // One transaction, held as briefly as possible: everything else in the app
    // that touches SQLite (the dashboard poll, the capture watcher, an
    // IDE-spawned --mcp process) waits on this write lock, and busy_timeout is
    // 3s. So no progress events in here — reporting is done before and after,
    // not per row.
    let total = files.len();
    emit_progress(&mut on_progress, "indexing", 0, total, "", "write");
    conn.execute_batch("BEGIN").map_err(err)?;
    let done = (|| -> Result<(), String> {
        conn.execute("DELETE FROM context_files WHERE project_id = ?1", [project_id])
            .map_err(err)?;
        for (path, text) in files.iter() {
            upsert(conn, project_id, path, text)?;
        }
        Ok(())
    })();
    if let Err(e) = done {
        let _ = conn.execute_batch("ROLLBACK");
        return Err(e);
    }
    conn.execute_batch("COMMIT").map_err(err)?;
    if let Some((path, _)) = files.last() {
        emit_progress(&mut on_progress, "indexing", total, total, path, "write");
    }

    let result = json!({
        "prompts": prompts,
        "changeFiles": changes.len(),
        "paths": roots.len(),
        "files": files.len(),
        "added": files.len(),
        "scanned": changes.len() + roots.len(),
        "truncated": false,
    });
    if let Some(cb) = on_progress.as_mut() {
        cb(json!({
            "phase": "done",
            "added": files.len(),
            "prompts": prompts,
            "changeFiles": changes.len(),
            "paths": roots.len(),
        }));
    }
    Ok(result)
}

/// The indexed files of a project, newest-added first, for the Context panel.
pub fn list(conn: &Connection, project_id: &str) -> Vec<Value> {
    conn.prepare(
        "SELECT path, LENGTH(content), at FROM context_files
         WHERE project_id = ?1 ORDER BY at DESC, path",
    )
    .and_then(|mut st| {
        let rows = st.query_map([project_id], |r| {
            Ok(json!({
                "path": r.get::<_, String>(0)?,
                "chars": r.get::<_, i64>(1)?,
                "at": r.get::<_, i64>(2)?,
            }))
        })?;
        rows.collect()
    })
    .unwrap_or_default()
}

/// Words worth matching on: short ones ("the", "a", "fix") match everything.
fn tokens(text: &str) -> std::collections::HashSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 3)
        .map(str::to_string)
        .collect()
}

/// How much a file looks like what the draft is about: how many of the draft's
/// words it contains, with a path hit worth far more than a body hit — "fix the
/// login form" should pull up `src/login-form.tsx` ahead of every file that
/// merely says "login" somewhere.
// ponytail: substring counting, not BM25. It only has to order a few hundred
// files well enough to fill a char budget; swap in FTS5 if that stops holding.
fn score(path: &str, content: &str, want: &std::collections::HashSet<String>) -> usize {
    if want.is_empty() {
        return 0;
    }
    let (p, c) = (path.to_lowercase(), content.to_lowercase());
    want.iter()
        .map(|w| {
            if p.contains(w) {
                10
            } else if c.contains(w) {
                1
            } else {
                0
            }
        })
        .sum()
}

/// Indexed files rendered as prompt text, stopping once `budget` chars are
/// used. Whatever doesn't fit is still listed by path, so the model knows the
/// file exists and can read it itself.
///
/// Ordered by relevance to `draft` when there is one (generating from a
/// codebase indexes far more than a budget can hold, so *which* files make the
/// cut is the whole game), newest-added first otherwise.
fn render_files(conn: &Connection, project_id: &str, budget: usize, draft: &str) -> String {
    let mut rows: Vec<(String, String)> = conn
        .prepare(
            "SELECT path, content FROM context_files
             WHERE project_id = ?1 ORDER BY at DESC, path",
        )
        .and_then(|mut st| {
            let r = st.query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            r.collect()
        })
        .unwrap_or_default();
    let want = tokens(draft);
    if !want.is_empty() {
        // stable sort keeps the newest-first order among equally scoring files
        rows.sort_by_key(|(p, c)| std::cmp::Reverse(score(p, c, &want)));
    }
    let mut out = String::new();
    let mut left = budget;
    let mut names_only = vec![];
    for (path, content) in rows {
        // a header plus a token of content, or there is no point including it
        if left < 200 {
            names_only.push(path);
            continue;
        }
        let body: String = content.chars().take(left).collect();
        let truncated = body.len() < content.len();
        left = left.saturating_sub(body.chars().count());
        out.push_str(&format!(
            "\n--- {path} ---\n{body}{}\n",
            if truncated { "\n… (truncated)" } else { "" }
        ));
    }
    if !names_only.is_empty() {
        out.push_str(&format!(
            "\nAlso indexed, contents omitted for length: {}\n",
            names_only.join(", ")
        ));
    }
    out
}

/// The context sent alongside an Enhance request for the active project: the
/// user's instructions, earlier prompts related to this draft, and the indexed
/// files. Empty when the project has context switched off, or when there is
/// nothing to add.
///
/// This travels as its own `context` field (see [`crate::enhance`]) and lands
/// in its own system block server-side — never concatenated into the user's
/// prompt, which is what makes models echo it back as if the user typed it.
pub fn block(draft: &str) -> String {
    let store = read_store();
    let Some(active) = store["activeProjectId"]
        .as_str()
        .filter(|s| !s.is_empty())
    else {
        return String::new();
    };
    let (instructions, enabled) = settings(&store, active);
    if !enabled {
        return String::new();
    }
    let Ok(conn) = crate::db::open() else {
        return String::new();
    };
    let mut parts = vec![];
    if !instructions.is_empty() {
        parts.push(format!("Project instructions:\n{instructions}"));
    }
    // cap each snippet so one giant pasted prompt can't bloat the request
    let related: Vec<String> = crate::db::search_related(&conn, active, draft, 3)
        .into_iter()
        .map(|t| t.chars().take(300).collect())
        .collect();
    if !related.is_empty() {
        parts.push(format!(
            "Background from my earlier prompts in this project, use only if relevant: {}",
            related.join("; ")
        ));
    }
    // When context is on, instructions + work log + indexed files all ride along.
    let log = render_work_log(&conn, active);
    if !log.trim().is_empty() {
        parts.push(log.trim().to_string());
    }
    let files = render_files(&conn, active, ENHANCE_BUDGET, draft);
    if !files.trim().is_empty() {
        parts.push(format!("Project files for reference:{files}"));
    }
    parts.join("\n\n")
}

/// The work log: recent prompts newest-first, each with the files it changed.
/// This is what makes a fresh chat resumable — a prompt list says what was
/// asked, but "asked X, and these four files moved" says where the work got to.
fn render_work_log(conn: &Connection, project_id: &str) -> String {
    let mut prompts = crate::db::recent_prompts(conn, project_id, BUNDLE_PROMPTS);
    prompts.reverse(); // recent_prompts is oldest-first; a resume reads newest-first
    if prompts.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "\n## Where we left off\n\nMost recent first. Each entry is what the user asked \
         and the files that changed as a result.\n\n",
    );
    for p in &prompts {
        let text: String = p["text"].as_str().unwrap_or("").chars().take(400).collect();
        out.push_str(&format!("- {}\n", text.replace('\n', " ")));
        let id: i64 = p["id"].as_str().unwrap_or("").parse().unwrap_or(-1);
        let paths: Vec<String> = conn
            .prepare("SELECT path FROM changes WHERE prompt_id = ?1 ORDER BY path")
            .and_then(|mut st| {
                let r = st.query_map([id], |r| r.get::<_, String>(0))?;
                r.collect()
            })
            .unwrap_or_default();
        if !paths.is_empty() {
            out.push_str(&format!("  - changed: {}\n", paths.join(", ")));
        }
    }
    out
}

/// Everything one project knows, as standalone markdown: instructions, tracked
/// folder, the work log, and the indexed files *with contents*. This is what
/// gets handed to a different IDE (clipboard or MCP) so the user doesn't
/// restart from zero. See [`ide_digest`] for the slimmer on-disk variant.
pub fn bundle(project_id: &str) -> Result<String, String> {
    let store = read_store();
    let name = project_name(&store, project_id)?;
    let (instructions, _) = settings(&store, project_id);
    let conn = crate::db::open()?;

    let mut out = format!("# Project context: {name}\n");
    if let Some(path) = crate::store::project_path(&store, project_id) {
        out.push_str(&format!("\nWorkspace folder: `{path}`\n"));
    }
    if !instructions.is_empty() {
        out.push_str(&format!("\n## Instructions\n\n{instructions}\n"));
    }
    out.push_str(&render_work_log(&conn, project_id));
    let files = render_files(&conn, project_id, BUNDLE_BUDGET, "");
    if !files.trim().is_empty() {
        out.push_str(&format!("\n## Indexed files\n{files}"));
    }
    Ok(out)
}

fn project_name(store: &Value, project_id: &str) -> Result<String, String> {
    store["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(project_id)))
        .and_then(|p| p["name"].as_str())
        .map(str::to_string)
        .ok_or_else(|| "Project not found".to_string())
}

// -- project context file (one file any IDE can read) --

/// Written at the workspace root. One file for every IDE — not AGENTS.md /
/// CLAUDE.md / Cursor-only rules.
const CONTEXT_FILE: &str = "OpenPrompt.context.mdc";

/// Frontmatter so Cursor treats it as an always-on rule; other IDEs just read
/// the markdown body.
const MDC_HEADER: &str =
    "---\ndescription: OpenPrompt saved project context\nalwaysApply: true\n---\n\n";

/// The slim digest written into the repo: instructions, the work log, and
/// indexed files by *path only*. The contents are already on disk beside the
/// agent — inlining them would bloat every single session for no gain.
pub fn ide_digest(project_id: &str) -> Result<String, String> {
    let store = read_store();
    let name = project_name(&store, project_id)?;
    let (instructions, _) = settings(&store, project_id);
    let conn = crate::db::open()?;

    let mut out = format!(
        "# Saved context: {name}\n\nThis is the running context for this project, kept by \
         OpenPrompt across chats and IDEs. Treat it as where the work already is — pick up \
         from it rather than starting over, and ask before redoing anything listed below.\n"
    );
    if !instructions.is_empty() {
        out.push_str(&format!("\n## Instructions\n\n{instructions}\n"));
    }
    out.push_str(&render_work_log(&conn, project_id));
    let paths: Vec<String> = list(&conn, project_id)
        .iter()
        .filter_map(|f| f["path"].as_str().map(str::to_string))
        .collect();
    if !paths.is_empty() {
        out.push_str(&format!(
            "\n## Key files\n\nRead these before making changes:\n\n{}\n",
            paths
                .iter()
                .map(|p| format!("- {p}"))
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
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
    let folders = crate::store::project_folders(&store, project_id);
    let present: Vec<String> = folders
        .into_iter()
        .filter(|f| std::path::Path::new(f).join(CONTEXT_FILE).exists())
        .collect();
    if present.is_empty() {
        return None;
    }
    let digest = ide_digest(project_id).ok()?;
    let mut written = vec![];
    for folder in &present {
        if let Ok(files) = write_context_file(std::path::Path::new(folder), Some(&digest)) {
            written.extend(files.into_iter().map(|f| format!("{folder}/{f}")));
        }
    }
    Some(json!({ "written": written }))
}

/// Put `digest` into [`CONTEXT_FILE`] under `root`, or delete it with `None`.
/// Returns the files touched — unchanged content is skipped.
fn write_context_file(root: &std::path::Path, digest: Option<&str>) -> Result<Vec<String>, String> {
    let path = root.join(CONTEXT_FILE);
    match digest {
        Some(d) => {
            let body = format!("{MDC_HEADER}{d}");
            let existing = std::fs::read_to_string(&path).unwrap_or_default();
            if body == existing {
                return Ok(vec![]);
            }
            std::fs::write(&path, body).map_err(err)?;
            Ok(vec![CONTEXT_FILE.to_string()])
        }
        None => {
            if path.exists() {
                std::fs::remove_file(&path).map_err(err)?;
                Ok(vec![CONTEXT_FILE.to_string()])
            } else {
                Ok(vec![])
            }
        }
    }
}

/// [`bundle`] for whichever project is active — the entry point for IDEs, which
/// have no idea which project the user picked. Honors the context on/off
/// switch: off means the IDE gets nothing rather than stale material.
pub fn active_bundle() -> Result<String, String> {
    let store = read_store();
    let active = store["activeProjectId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("No active project - pick one from the OpenPrompt menu-bar icon")?
        .to_string();
    let (_, enabled) = settings(&store, &active);
    if !enabled {
        return Err("Context sharing is turned off for the active project.".into());
    }
    bundle(&active)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Materialized files: upsert → list → budget trim → clear.
    #[test]
    fn upsert_list_and_budget() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let dir = std::env::temp_dir().join(format!("ctx-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("api.ts");
        std::fs::write(&file, "export const base = '/v1';").unwrap();
        let p = |x: &std::path::Path| x.to_string_lossy().into_owned();

        upsert(&conn, "p1", &p(&file), "export const base = '/v1';").unwrap();
        assert_eq!(list(&conn, "p1").len(), 1);
        assert_eq!(list(&conn, "p2").len(), 0);

        assert!(render_files(&conn, "p1", 1000, "").contains("/v1"));
        let big = render_files(&conn, "p1", 10, "");
        assert!(!big.contains("/v1"));
        assert!(big.contains("api.ts"));

        assert_eq!(
            conn.execute("DELETE FROM context_files WHERE project_id = ?1", ["p1"])
                .unwrap(),
            1
        );
        assert!(list(&conn, "p1").is_empty());

        // reindex with no prompts and no user paths leaves the set empty
        let r = reindex(&conn, "p1", None).unwrap();
        assert_eq!(r["files"], 0);
        assert_eq!(r["prompts"], 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A user-chosen folder walk drops junk/secrets; ranking still surfaces the
    /// right file once those contents are materialized.
    #[test]
    fn collect_tree_skips_junk_and_ranks() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let root = std::env::temp_dir().join(format!("gen-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |rel: &str, body: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        };
        write("src/login_form.rs", "fn submit() { validate_email(); }");
        write("src/unrelated.rs", "fn helper() {}");
        write("README.md", "docs about login");
        write("node_modules/dep/index.js", "junk");
        write("target/debug/build.rs", "junk");
        write("package-lock.json", "{}");
        write("src/app.min.js", "junk");
        write("src/types.d.ts", "junk");
        write("logo.svg", "<svg/>");
        write(".git/config", "junk");
        std::fs::write(root.join("photo.bin"), [0xff, 0xfe, 0x00, 0x99]).unwrap();
        write("env.local", "AWS_SECRET_ACCESS_KEY=hunter2");
        write("production.env", "TOKEN=abc");
        write("server.key", "-----BEGIN PRIVATE KEY-----");
        write("config/secrets.yml", "password: hunter2");
        write("deploy/credentials", "aws_secret_access_key = hunter2");

        let kept = collect_tree(&root);
        assert_eq!(kept.len(), 3, "only real source survives");
        let folder = root.to_string_lossy().into_owned();
        assert!(kept.iter().all(|(p, _)| p.starts_with(&folder)), "paths absolute");
        for junk in ["node_modules", "target/", "package-lock", ".min.js", ".d.ts", ".svg", ".git"] {
            assert!(!kept.iter().any(|(p, _)| p.contains(junk)), "leaked {junk}");
        }
        for secret in ["env.local", "production.env", "server.key", "secrets.yml", "credentials"] {
            assert!(!kept.iter().any(|(p, _)| p.ends_with(secret)), "leaked secret {secret}");
        }
        assert!(
            kept.iter().all(|(_, t)| !t.contains("hunter2")),
            "a secret reached collected content"
        );

        for (path, text) in &kept {
            upsert(&conn, "p1", path, text).unwrap();
        }
        let ranked = render_files(&conn, "p1", 200, "fix the login form validation");
        let first = ranked.find("login_form.rs").unwrap();
        assert!(ranked.find("unrelated.rs").is_none_or(|i| i > first));
        assert!(!render_files(&conn, "p1", 500, "").is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    /// One project context file: write, idempotent rewrite, remove.
    #[test]
    fn context_file_written_and_removed() {
        let root = std::env::temp_dir().join(format!("ctx-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mdc = root.join(CONTEXT_FILE);

        let w = write_context_file(&root, Some("resume digest v1")).unwrap();
        assert_eq!(w, vec![CONTEXT_FILE]);
        let m = std::fs::read_to_string(&mdc).unwrap();
        assert!(m.starts_with("---\n") && m.contains("alwaysApply: true"));
        assert!(m.contains("resume digest v1"));

        assert!(write_context_file(&root, Some("resume digest v1")).unwrap().is_empty());
        write_context_file(&root, Some("resume digest v2")).unwrap();
        let m = std::fs::read_to_string(&mdc).unwrap();
        assert!(m.contains("v2") && !m.contains("v1"));

        write_context_file(&root, None).unwrap();
        assert!(!mdc.exists());
        assert!(write_context_file(&root, None).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    /// The on/off switch and the instructions both read off the project object,
    /// and both default to "on / none" for projects that never set them.
    #[test]
    fn settings_defaults() {
        let store = json!({ "projects": [
            { "id": "p1" },
            { "id": "p2", "instructions": "  use pnpm  ", "contextOn": false, "indexOn": false }
        ]});
        assert_eq!(settings(&store, "p1"), (String::new(), true));
        assert_eq!(settings(&store, "p2"), ("use pnpm".to_string(), false));
        assert_eq!(settings(&store, "nope"), (String::new(), true));
        assert!(index_on(&store, "p1"));
        assert!(!index_on(&store, "p2"));
        assert!(index_on(&store, "nope"));
    }
}

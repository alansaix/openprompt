//! Discover indexable files under a folder (skip lists + reindex).

use rusqlite::Connection;
use serde_json::{json, Value};
use std::path::Path;

use crate::store::read_store;

use super::err;
use super::index::{prompt_change_paths, prompt_count, read_text, upsert, user_paths};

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
    ".min.js", ".min.css", ".map", ".lock", ".snap", ".svg", ".d.ts", ".pb.go",
];

/// Files that may hold a credential.
const SKIP_SECRET_NAMES: [&str; 5] = ["credentials", "id_rsa", "id_ed25519", "npmrc", "netrc"];

const SKIP_SECRET_SUFFIXES: [&str; 7] =
    [".pem", ".key", ".p12", ".pfx", ".keystore", ".jks", ".ovpn"];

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
pub(super) fn collect_tree(root: &Path) -> Vec<(String, String)> {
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

fn push_virtual(
    files: &mut Vec<(String, String)>,
    seen: &mut std::collections::HashSet<String>,
    on_progress: &mut Option<&mut dyn FnMut(Value)>,
    batch: Vec<(String, String)>,
    step: &str,
) {
    let n = batch.len();
    for (i, (path, text)) in batch.into_iter().enumerate() {
        if seen.insert(path.clone()) {
            files.push((path.clone(), text));
        }
        emit_progress(on_progress, "indexing", i + 1, n, &path, step);
    }
}

/// Emit index progress, throttled (first, last, every 25th tick).
fn emit_progress(
    on_progress: &mut Option<&mut dyn FnMut(Value)>,
    phase: &str,
    done: usize,
    total: usize,
    file: &str,
    step: &str,
) {
    let total = total.max(1);
    if !(done == 1 || done == total || done.is_multiple_of(50)) {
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

/// Rebuild the project index from prompts, folders, and user roots.
pub fn reindex(
    conn: &Connection,
    project_id: &str,
    mut on_progress: Option<&mut dyn FnMut(Value)>,
) -> Result<Value, String> {
    let store = read_store();
    let _ = crate::track::reconcile_project_changes(conn, project_id);
    let changes = prompt_change_paths(conn, project_id);
    // Project folders (source code) plus any extra paths the user added.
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

    let chats = super::index::chat_files(conn, project_id);
    let viking = crate::agents::viking_task_files(project_id);
    let agent_count = chats.len() + viking.len();
    push_virtual(
        &mut files,
        &mut seen,
        &mut on_progress,
        super::index::prompt_files(conn, project_id),
        "saved",
    );
    push_virtual(
        &mut files,
        &mut seen,
        &mut on_progress,
        super::index::note_files(conn, project_id),
        "notes",
    );
    push_virtual(&mut files, &mut seen, &mut on_progress, chats, "chats");
    push_virtual(&mut files, &mut seen, &mut on_progress, viking, "agent");

    // One short transaction for the write.
    let total = files.len();
    emit_progress(&mut on_progress, "indexing", 0, total, "", "write");
    conn.execute_batch("BEGIN").map_err(err)?;
    let done = (|| -> Result<(), String> {
        conn.execute(
            "DELETE FROM context_files WHERE project_id = ?1",
            [project_id],
        )
        .map_err(err)?;
        conn.execute(
            "DELETE FROM context_chunks WHERE project_id = ?1",
            [project_id],
        )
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
        "agentTasks": agent_count,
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
            "agentTasks": agent_count,
        }));
    }
    Ok(result)
}

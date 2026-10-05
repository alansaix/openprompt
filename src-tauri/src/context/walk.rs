//! Discover indexable files under a folder (skip lists + reindex).

use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;

use crate::store::read_store;

use super::index::{prompt_change_paths, prompt_count, read_text, upsert, user_paths};
use super::{err, MAX_FILE_BYTES};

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

/// Media, archives, fonts and build objects: never text, so never indexed.
/// Known by name, so they are left out before they count against the cap.
const BINARY_SUFFIXES: [&str; 40] = [
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".ico", ".icns", ".bmp", ".tif", ".tiff", ".avif",
    ".heic", ".psd", ".pdf", ".zip", ".gz", ".tgz", ".tar", ".7z", ".rar", ".woff", ".woff2",
    ".ttf", ".otf", ".eot", ".mp3", ".mp4", ".mov", ".wav", ".ogg", ".webm", ".exe", ".dll", ".so",
    ".dylib", ".bin", ".db", ".sqlite", ".wasm", ".class",
];

fn is_binary(name: &str) -> bool {
    let n = name.to_lowercase();
    BINARY_SUFFIXES.iter().any(|s| n.ends_with(s))
}

/// Cap on files pulled from one folder.
pub(super) const MAX_FOLDER_FILES: usize = 600;

fn is_generated(name: &str) -> bool {
    SKIP_NAMES.contains(&name) || SKIP_SUFFIXES.iter().any(|s| name.ends_with(s))
}

fn is_source(rel: &str, name: &str) -> bool {
    !is_secret(name)
        && !is_generated(name)
        && !is_binary(name)
        && !rel.split('/').any(|seg| SKIP_DIRS.contains(&seg))
}

/// Source files under `root`, absolute paths only. `f` returns false to stop.
fn for_each_source(root: &Path, mut f: impl FnMut(&Path) -> bool) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(crate::paths::readable(&dir)) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let p = crate::paths::logical_path(&e.path());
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
            // too big to index: left out here, not after it took a place
            // under the cap (the listing already has the size)
            let large = e.metadata().is_ok_and(|m| m.len() > MAX_FILE_BYTES);
            if large || !is_source(&rel, &name) {
                continue;
            }
            if !f(&p) {
                return;
            }
        }
    }
}

/// What a walk of `root` finds, without reading a file: the source files the
/// index would take - at most [`MAX_FOLDER_FILES`] of them - and what it
/// leaves out, and why. For the Index page's per-repository view.
#[derive(Debug, Default, PartialEq)]
pub struct Survey {
    pub source: usize,
    pub large: usize,
    pub binary: usize,
    pub secret: usize,
    pub generated: usize,
    /// Folders never walked (dependencies, build output), by name.
    pub skipped_dirs: Vec<String>,
    /// Stopped counting at [`SURVEY_LIMIT`] entries.
    pub truncated: bool,
}

/// Entries a survey looks at before it stops counting.
const SURVEY_LIMIT: usize = 50_000;

/// Walk `root` as the index does - hidden entries and [`SKIP_DIRS`] are not
/// entered - and sort every file by what the index makes of it.
pub fn survey(root: &Path) -> Survey {
    let mut out = Survey::default();
    let mut seen = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(crate::paths::readable(&dir)) else {
            continue;
        };
        for e in rd.flatten() {
            seen += 1;
            if seen > SURVEY_LIMIT {
                out.truncated = true;
                return out;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push(e.path());
                } else if !out.skipped_dirs.contains(&name) {
                    out.skipped_dirs.push(name);
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let bucket = if is_secret(&name) {
                &mut out.secret
            } else if is_generated(&name) {
                &mut out.generated
            } else if is_binary(&name) {
                &mut out.binary
            } else if e.metadata().is_ok_and(|m| m.len() > MAX_FILE_BYTES) {
                &mut out.large
            } else {
                &mut out.source
            };
            *bucket += 1;
        }
    }
    out.skipped_dirs.sort();
    out
}

/// Walk a user-chosen folder; returns `(absolute path, content)` for source files.
#[cfg(test)]
pub(super) fn collect_tree(root: &Path) -> Vec<(String, String)> {
    let mut out = vec![];
    for_each_source(root, |p| {
        if let Ok(text) = read_text(p) {
            out.push((p.to_string_lossy().into_owned(), text));
            if out.len() >= MAX_FOLDER_FILES {
                return false;
            }
        }
        true
    });
    out
}

fn remember(
    conn: &Connection,
    project_id: &str,
    seen: &mut std::collections::HashSet<String>,
    added: &mut usize,
    last: &mut String,
    path: &str,
    text: &str,
) -> Result<(), String> {
    if seen.insert(path.to_string()) {
        // Same bytes already indexed: skip the replace. A replace rewrites the
        // file, its chunks and both text indexes, and doing that for every
        // file on every tick is what grew the database into gigabytes.
        let unchanged = conn
            .query_row(
                "SELECT 1 FROM context_files
                 WHERE project_id = ?1 AND path = ?2 AND content = ?3",
                rusqlite::params![project_id, path, text],
                |_| Ok(1i64),
            )
            .optional()
            .map_err(err)?
            .is_some();
        if !unchanged {
            upsert(conn, project_id, path, text)?;
        }
        *added += 1;
        *last = path.to_string();
    }
    Ok(())
}

fn index_batch(
    conn: &Connection,
    project_id: &str,
    seen: &mut std::collections::HashSet<String>,
    added: &mut usize,
    last: &mut String,
    on_progress: &mut Option<&mut dyn FnMut(Value)>,
    batch: Vec<(String, String)>,
    step: &str,
    agent_count: &mut usize,
) -> Result<(), String> {
    if step == "chats" || step == "agent" {
        *agent_count += batch.len();
    }
    let n = batch.len();
    for (i, (path, text)) in batch.iter().enumerate() {
        remember(conn, project_id, seen, added, last, path, text)?;
        emit_progress(on_progress, "indexing", i + 1, n, path, step);
    }
    Ok(())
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

    // Paths only. File bodies are read one at a time inside the write, so a
    // project index does not hold the whole tree in memory.
    let mut disk: Vec<String> = changes.clone();
    let change_n = disk.len();
    for root in &roots {
        let pb = Path::new(root);
        if pb.is_dir() {
            let mut n = 0usize;
            for_each_source(pb, |p| {
                disk.push(p.to_string_lossy().into_owned());
                n += 1;
                n < MAX_FOLDER_FILES
            });
        } else if pb.is_file() {
            disk.push(root.clone());
        }
    }

    let mut seen = std::collections::HashSet::new();
    let mut added = 0usize;
    let mut last = String::new();
    let mut agent_count = 0usize;

    conn.execute_batch("BEGIN").map_err(err)?;
    let done = (|| -> Result<(), String> {
        for (i, path) in disk.iter().enumerate() {
            if let Ok(text) = read_text(Path::new(path)) {
                remember(
                    conn, project_id, &mut seen, &mut added, &mut last, path, &text,
                )?;
            }
            let (done_n, total, step) = if i < change_n {
                (i + 1, change_n, "prompts")
            } else {
                (i + 1 - change_n, disk.len() - change_n, "paths")
            };
            emit_progress(&mut on_progress, "indexing", done_n, total, path, step);
        }
        index_batch(
            conn,
            project_id,
            &mut seen,
            &mut added,
            &mut last,
            &mut on_progress,
            super::index::prompt_files(conn, project_id),
            "saved",
            &mut agent_count,
        )?;
        index_batch(
            conn,
            project_id,
            &mut seen,
            &mut added,
            &mut last,
            &mut on_progress,
            super::index::note_files(conn, project_id),
            "notes",
            &mut agent_count,
        )?;
        index_batch(
            conn,
            project_id,
            &mut seen,
            &mut added,
            &mut last,
            &mut on_progress,
            super::index::chat_files(conn, project_id),
            "chats",
            &mut agent_count,
        )?;
        index_batch(
            conn,
            project_id,
            &mut seen,
            &mut added,
            &mut last,
            &mut on_progress,
            crate::agents::viking_task_files(project_id),
            "agent",
            &mut agent_count,
        )?;
        // Files that left the tree (or were never part of this index) go.
        // Unchanged rows were left in place above, so this is the only delete.
        let existing: Vec<String> = conn
            .prepare("SELECT path FROM context_files WHERE project_id = ?1")
            .map_err(err)?
            .query_map([project_id], |r| r.get::<_, String>(0))
            .map_err(err)?
            .filter_map(Result::ok)
            .filter(|path| !seen.contains(path))
            .collect();
        for path in existing {
            conn.execute(
                "DELETE FROM context_chunks WHERE project_id = ?1 AND path = ?2",
                rusqlite::params![project_id, path],
            )
            .map_err(err)?;
            conn.execute(
                "DELETE FROM context_files WHERE project_id = ?1 AND path = ?2",
                rusqlite::params![project_id, path],
            )
            .map_err(err)?;
        }
        Ok(())
    })();
    if let Err(e) = done {
        let _ = conn.execute_batch("ROLLBACK");
        return Err(e);
    }
    conn.execute_batch("COMMIT").map_err(err)?;
    crate::db::release_memory(conn);
    if !last.is_empty() {
        emit_progress(&mut on_progress, "indexing", added, added, &last, "write");
    }

    let result = json!({
        "prompts": prompts,
        "changeFiles": changes.len(),
        "paths": roots.len(),
        "agentTasks": agent_count,
        "files": added,
        "added": added,
        "scanned": changes.len() + roots.len(),
        "truncated": false,
    });
    if let Some(cb) = on_progress.as_mut() {
        cb(json!({
            "phase": "done",
            "added": added,
            "prompts": prompts,
            "changeFiles": changes.len(),
            "paths": roots.len(),
            "agentTasks": agent_count,
        }));
    }
    Ok(result)
}

//! Per-project context: custom instructions, an indexed set of files, and the
//! prompt history already in SQLite — surfaced three ways.
//!
//! - [`ide_digest`] is written to `OpenPrompt.context.mdc` in each project
//!   folder, where every IDE picks it up at the start of a chat.
//! - [`context_file_for`] reads that same file back for Enhance, so what
//!   steers a rewrite is exactly the file sitting in the user's repo.
//! - [`bundle`] is the fuller version (file contents included) handed over the
//!   `get_project_context` MCP tool in [`crate::mcp`].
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
/// …and one cross-IDE bundle. Larger, because it replaces re-explaining.
const BUNDLE_BUDGET: usize = 24_000;
/// Recent prompts carried in a bundle and in the context file.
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
    // the retrieval copy: ~50-line chunks, so ranking can point at the part
    // of a big file that matches instead of its head
    crate::db::replace_chunks(conn, project_id, path, text)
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
    let _ = conn.execute("DELETE FROM context_chunks WHERE project_id = ?1", [project_id]);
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
        conn.execute("DELETE FROM context_chunks WHERE project_id = ?1", [project_id])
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


/// Show a path relative to the project's folders — the IDE knows its own
/// workspace; absolute prefixes are noise.
fn rel<'a>(folders: &[String], path: &'a str) -> &'a str {
    for f in folders {
        if let Some(r) = path.strip_prefix(f.as_str()) {
            return r.trim_start_matches('/');
        }
    }
    path
}

/// Detected stack, from the indexed paths and manifests. Heuristic on purpose
/// — the agent can open the manifests itself; this is orientation, not truth.
fn tech_stack(conn: &Connection, project_id: &str) -> String {
    let paths: Vec<String> = conn
        .prepare("SELECT path FROM context_files WHERE project_id = ?1")
        .and_then(|mut st| {
            let r = st.query_map([project_id], |r| r.get(0))?;
            r.collect()
        })
        .unwrap_or_default();
    let mut langs: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for p in &paths {
        let ext = Path::new(p).extension().and_then(|e| e.to_str()).unwrap_or("");
        let lang = match ext {
            "rs" => "Rust",
            "ts" | "tsx" => "TypeScript",
            "js" | "jsx" | "mjs" => "JavaScript",
            "py" => "Python",
            "go" => "Go",
            "java" => "Java",
            "kt" => "Kotlin",
            "swift" => "Swift",
            "rb" => "Ruby",
            "php" => "PHP",
            "cs" => "C#",
            "c" | "h" => "C",
            "cpp" | "cc" | "hpp" => "C++",
            "vue" => "Vue",
            "svelte" => "Svelte",
            _ => continue,
        };
        *langs.entry(lang).or_default() += 1;
    }
    let mut ranked: Vec<(&str, usize)> = langs.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    ranked.truncate(5);

    // needles are quoted/spaced to fit how each manifest writes dep names
    // (plain "react" would also match preact); misses are fine — orientation
    const FRAMEWORKS: [(&str, &str); 16] = [
        ("\"react\"", "React"),
        ("\"next\"", "Next.js"),
        ("\"vue\"", "Vue"),
        ("\"svelte\"", "Svelte"),
        ("\"express\"", "Express"),
        ("@angular", "Angular"),
        ("@nestjs", "NestJS"),
        ("@tauri-apps", "Tauri"),
        ("\"electron\"", "Electron"),
        ("\"vite\"", "Vite"),
        ("tailwindcss", "Tailwind"),
        ("tauri =", "Tauri"),
        ("tokio", "Tokio"),
        ("axum", "Axum"),
        ("django", "Django"),
        ("fastapi", "FastAPI"),
    ];
    let manifests: Vec<String> = conn
        .prepare(
            "SELECT content FROM context_files WHERE project_id = ?1
             AND (path LIKE '%/package.json' OR path LIKE '%/Cargo.toml'
                  OR path LIKE '%/pyproject.toml' OR path LIKE '%/go.mod'
                  OR path LIKE '%/requirements.txt')",
        )
        .and_then(|mut st| {
            let r = st.query_map([project_id], |r| r.get(0))?;
            r.collect()
        })
        .unwrap_or_default();
    let found: std::collections::BTreeSet<&str> = FRAMEWORKS
        .iter()
        .filter(|(needle, _)| manifests.iter().any(|m| m.contains(needle)))
        .map(|(_, name)| *name)
        .collect();

    if ranked.is_empty() && found.is_empty() {
        return String::new();
    }
    let mut out = String::from("\n## Tech stack\n\n");
    if !ranked.is_empty() {
        let list: Vec<String> = ranked
            .iter()
            .map(|(l, n)| format!("{l} ({n} files)"))
            .collect();
        out.push_str(&format!("- Languages: {}\n", list.join(", ")));
    }
    if !found.is_empty() {
        let list: Vec<&str> = found.into_iter().collect();
        out.push_str(&format!("- Frameworks / key libs: {}\n", list.join(", ")));
    }
    out
}

/// The story so far, from captured history: how long, how much, and the files
/// the work keeps returning to.
fn evolution(conn: &Connection, project_id: &str, folders: &[String]) -> String {
    let (n, first, last): (i64, i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), COALESCE(MIN(at),0), COALESCE(MAX(at),0)
             FROM prompts WHERE project_id = ?1",
            [project_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap_or((0, 0, 0));
    if n == 0 {
        return String::new();
    }
    let sources: Vec<String> = conn
        .prepare("SELECT DISTINCT source FROM prompts WHERE project_id = ?1 ORDER BY source")
        .and_then(|mut st| {
            let r = st.query_map([project_id], |r| r.get(0))?;
            r.collect()
        })
        .unwrap_or_default();
    let now = now_ms() as i64;
    let age = |ms: i64| match ((now - ms) / 86_400_000).max(0) {
        0 => "today".to_string(),
        1 => "1 day ago".to_string(),
        d => format!("{d} days ago"),
    };
    let mut out = format!(
        "\n## How this project has evolved\n\n{n} prompts captured — the first {}, \
         the latest {} — via {}.\n",
        age(first),
        age(last),
        sources.join(", ")
    );
    let hot: Vec<(String, i64)> = conn
        .prepare(
            "SELECT path, COUNT(*) c FROM changes WHERE project_id = ?1
             GROUP BY path ORDER BY c DESC, path LIMIT 8",
        )
        .and_then(|mut st| {
            let r = st.query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            r.collect::<Result<Vec<_>, _>>()
        })
        .unwrap_or_default();
    if !hot.is_empty() {
        out.push_str("\nFiles the work keeps coming back to (most-changed first):\n\n");
        for (p, c) in &hot {
            out.push_str(&format!("- {} ({c} changes)\n", rel(folders, p)));
        }
    }
    out
}

/// The work log: recent prompts newest-first, each with the files it changed.
/// This is what makes a fresh chat resumable — a prompt list says what was
/// asked, but "asked X, and these four files moved" says where the work got to.
fn render_work_log(conn: &Connection, project_id: &str, folders: &[String]) -> String {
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
            let rels: Vec<&str> = paths.iter().map(|p| rel(folders, p)).collect();
            out.push_str(&format!("  - changed: {}\n", rels.join(", ")));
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

    let folders = crate::store::project_folders(&store, project_id);
    let mut out = format!("# Project context: {name}\n");
    if let Some(path) = crate::store::project_path(&store, project_id) {
        out.push_str(&format!("\nWorkspace folder: `{path}`\n"));
    }
    if !instructions.is_empty() {
        out.push_str(&format!("\n## Goal & instructions\n\n{instructions}\n"));
    }
    out.push_str(&tech_stack(&conn, project_id));
    out.push_str(&evolution(&conn, project_id, &folders));
    out.push_str(&render_work_log(&conn, project_id, &folders));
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

/// One file for every IDE — not AGENTS.md / CLAUDE.md / Cursor-only rules.
///
/// It lives in a dot-directory for a reason beyond tidiness: both tree walks
/// (here and in [`crate::track`]) skip hidden entries, so rewriting the context
/// can never register as a file change — which would re-index, which would
/// rewrite the context, forever. At the workspace root it was inside its own
/// input.
const CONTEXT_DIR: &str = ".openprompt";
const CONTEXT_FILE: &str = ".openprompt/OpenPrompt.context.mdc";
/// Where it used to sit; cleaned up whenever the new one is written.
const LEGACY_CONTEXT_FILE: &str = "OpenPrompt.context.mdc";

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
    let mut out = digest;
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
const CURSOR_RULE: &str = ".cursor/rules/openprompt.mdc";
const POINTER_HOSTS: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];
const POINTER_START: &str = "<!-- openprompt:start -->";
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

fn write_context_file(root: &std::path::Path, digest: Option<&str>) -> Result<Vec<String>, String> {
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

/// [`bundle`] for whichever project is active — the entry point for IDEs, which
/// have no idea which project the user picked. Honors the context on/off
/// switch: off means the IDE gets nothing rather than stale material.
pub fn active_bundle(cwd: Option<&str>) -> Result<String, String> {
    let store = read_store();
    let conn = crate::db::open()?;
    // An IDE that names its workspace gets that exact project; otherwise fall
    // back to whichever active project saw the newest prompt.
    let project = match cwd.and_then(|c| crate::store::project_for_folder(&store, c)) {
        Some(id) => id,
        None => crate::store::current_project(&store, &conn)
            .ok_or("No active project — create one, or un-pause an existing one.")?,
    };
    if !crate::store::is_active(&store, &project) {
        return Err("That project is paused in OpenPrompt.".into());
    }
    if !settings(&store, &project).1 {
        return Err("Context sharing is turned off for this project.".into());
    }
    bundle(&project)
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

    /// One project context file: write, idempotent rewrite, remove — plus the
    /// pointer files every IDE auto-reads.
    #[test]
    fn context_file_written_and_removed() {
        let root = std::env::temp_dir().join(format!("ctx-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mdc = root.join(CONTEXT_FILE);

        let w = write_context_file(&root, Some("resume digest v1")).unwrap();
        for f in [CONTEXT_FILE, CURSOR_RULE, "AGENTS.md", "CLAUDE.md"] {
            assert!(w.iter().any(|x| x == f), "missing {f} in {w:?}");
        }
        let m = std::fs::read_to_string(&mdc).unwrap();
        assert!(m.starts_with("---\n") && m.contains("alwaysApply: true"));
        assert!(m.contains("resume digest v1"));
        // every pointer names the real context file
        for f in [CURSOR_RULE, "AGENTS.md", "CLAUDE.md"] {
            let body = std::fs::read_to_string(root.join(f)).unwrap();
            assert!(body.contains(CONTEXT_FILE), "{f} must point at the digest");
        }

        assert!(write_context_file(&root, Some("resume digest v1")).unwrap().is_empty());
        assert_eq!(
            write_context_file(&root, Some("resume digest v2")).unwrap(),
            vec![CONTEXT_FILE],
            "a digest change rewrites only the digest"
        );
        let m = std::fs::read_to_string(&mdc).unwrap();
        assert!(m.contains("v2") && !m.contains("v1"));

        write_context_file(&root, None).unwrap();
        assert!(!mdc.exists());
        assert!(!root.join(".cursor").exists());
        assert!(!root.join("AGENTS.md").exists(), "our own file goes with us");
        assert!(!root.join("CLAUDE.md").exists());
        assert!(write_context_file(&root, None).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A user's own AGENTS.md gets a fenced block appended, never rewritten —
    /// and removal restores it byte-for-byte.
    #[test]
    fn pointer_respects_user_content() {
        let root = std::env::temp_dir().join(format!("ctx-ptr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let agents = root.join("AGENTS.md");
        let theirs = "# My rules\n\nuse pnpm\n";
        std::fs::write(&agents, theirs).unwrap();

        write_context_file(&root, Some("digest")).unwrap();
        let body = std::fs::read_to_string(&agents).unwrap();
        assert!(body.starts_with(theirs), "user text stays first and intact");
        assert!(body.contains(POINTER_START) && body.contains(CONTEXT_FILE));
        // idempotent: a second sync adds nothing
        write_context_file(&root, Some("digest2")).unwrap();
        assert_eq!(std::fs::read_to_string(&agents).unwrap(), body);

        write_context_file(&root, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(&agents).unwrap(),
            theirs,
            "removal restores the user's file exactly"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// The digest's generated sections: detected stack, evolution narrative,
    /// and workspace-relative paths.
    #[test]
    fn digest_stack_and_evolution() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let put = |path: &str, content: &str| {
            conn.execute(
                "INSERT INTO context_files(project_id, path, content, at) VALUES ('p1', ?1, ?2, 1)",
                params![path, content],
            )
            .unwrap();
        };
        put("/w/src/App.tsx", "export {}");
        put("/w/src/store.ts", "export {}");
        put("/w/core/lib.rs", "fn main() {}");
        put("/w/package.json", r#"{"dependencies":{"react":"18","vite":"5"}}"#);

        let stack = tech_stack(&conn, "p1");
        assert!(stack.contains("TypeScript (2 files)"), "{stack}");
        assert!(stack.contains("Rust (1 files)"));
        assert!(stack.contains("React") && stack.contains("Vite"));
        assert!(!stack.contains("Django"), "no phantom frameworks");
        assert_eq!(tech_stack(&conn, "empty"), "", "no files, no section");

        let day = 86_400_000u64;
        let now = crate::store::now_ms();
        crate::db::insert(&conn, "p1", "build the login page", "cursor", now - 3 * day, None, None)
            .unwrap();
        crate::db::insert(&conn, "p1", "fix validation", "claude", now, None, None).unwrap();
        for _ in 0..2 {
            conn.execute(
                "INSERT INTO changes(prompt_id, project_id, path, before, after)
                 VALUES (1, 'p1', '/w/src/App.tsx', 'a', 'b')",
                [],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO changes(prompt_id, project_id, path, before, after)
             VALUES (2, 'p1', '/w/core/lib.rs', 'a', 'b')",
            [],
        )
        .unwrap();

        let evo = evolution(&conn, "p1", &["/w".to_string()]);
        assert!(evo.contains("2 prompts captured"), "{evo}");
        assert!(evo.contains("first 3 days ago") && evo.contains("latest today"));
        assert!(evo.contains("claude, cursor"));
        let hot = evo.find("src/App.tsx (2 changes)").expect("hotspot listed");
        let cooler = evo.find("core/lib.rs (1 changes)").expect("second hotspot");
        assert!(hot < cooler, "most-changed first");
        assert!(!evo.contains("/w/src"), "paths are workspace-relative");
        assert_eq!(evolution(&conn, "empty", &[]), "", "no prompts, no section");
    }

    /// The on/off switch and the instructions both read off the project object,
    /// and both default to "on / none" for projects that never set them.
    /// Which workspace Enhance reads its context file from: the IDE the draft
    /// sits in decides, so two editors open on two projects stay apart.
    #[test]
    fn workspace_follows_the_ide() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let store = json!({ "projects": [
            { "id": "web", "folders": ["/code/site"] },
            { "id": "api", "folders": ["/code/api"] },
            { "id": "off", "folders": ["/code/off"], "active": false }
        ]});
        let add = |project: &str, source: &str, folder: &str, at: u64| {
            crate::db::insert(&conn, project, &format!("p{at}"), source, at, None, Some(folder))
                .unwrap();
        };
        add("web", "cursor", "/code/site", 1);
        add("api", "claude", "/code/api", 2); // newest overall

        // the IDE holding the draft wins, not simply the newest prompt
        assert_eq!(
            current_workspace(&store, &conn, "cursor").as_deref(),
            Some("/code/site")
        );
        assert_eq!(
            current_workspace(&store, &conn, "claude").as_deref(),
            Some("/code/api")
        );
        // an IDE with no history of its own falls back to the newest anywhere
        assert_eq!(
            current_workspace(&store, &conn, "antigravity").as_deref(),
            Some("/code/api")
        );

        // a paused project is never "where we are working now" — it falls
        // through to the newest folder that is still monitored
        add("off", "antigravity", "/code/off", 3);
        assert_eq!(
            current_workspace(&store, &conn, "antigravity").as_deref(),
            Some("/code/api")
        );
    }

    /// The context file lives in a dot-directory so the auto-index can't chase
    /// its own tail: writing it must never look like a file change. Also covers
    /// the move off the old top-level location.
    #[test]
    fn context_file_is_invisible_to_the_scanners() {
        let root = std::env::temp_dir().join(format!("ctx-loop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("main.rs"), "fn main() {}").unwrap();
        // a project that had the old top-level file
        std::fs::write(root.join(LEGACY_CONTEXT_FILE), "old").unwrap();

        let w = write_context_file(&root, Some("digest v1")).unwrap();
        assert!(w.iter().any(|f| f == CONTEXT_FILE));
        let path = root.join(CONTEXT_FILE);
        assert!(path.exists(), "written under .openprompt/");
        assert!(!root.join(LEGACY_CONTEXT_FILE).exists(), "legacy copy removed");
        // self-ignoring, so it never lands in the user's commits
        assert_eq!(
            std::fs::read_to_string(root.join(CONTEXT_DIR).join(".gitignore"))
                .unwrap()
                .lines()
                .last(),
            Some("*")
        );

        // neither walker sees it — this is what breaks the write→rescan→write loop
        let indexed = collect_tree(&root);
        assert!(
            indexed.iter().all(|(p, _)| !p.contains("openprompt")),
            "context file must not be indexed into itself: {indexed:?}"
        );
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let folder = root.to_string_lossy().into_owned();
        crate::track::scan(&conn, &folder).unwrap(); // seed
        write_context_file(&root, Some("digest v2")).unwrap();
        assert_eq!(
            crate::track::scan(&conn, &folder).unwrap(),
            0,
            "rewriting the context file must not register as a change"
        );

        // unchanged content is not rewritten, and removal takes the folder too
        assert!(write_context_file(&root, Some("digest v2")).unwrap().is_empty());
        assert!(write_context_file(&root, None)
            .unwrap()
            .iter()
            .any(|f| f == CONTEXT_FILE));
        assert!(!root.join(CONTEXT_DIR).exists());

        let _ = std::fs::remove_dir_all(&root);
    }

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

//! Assembling the context a model actually reads: rank the indexed files
//! against the draft, then render the budgeted bundle.
//!
//! Ranking is deliberately cheap (token overlap, path weighting) — this runs on
//! every Enhance, and a slow ranker would be felt before a better one was.

use rusqlite::{Connection};
use serde_json::Value;
use std::path::Path;

use crate::store::{now_ms, read_store};

use super::index::{settings};

/// …and one cross-IDE bundle. Larger, because it replaces re-explaining.
const BUNDLE_BUDGET: usize = 24_000;

/// Recent prompts carried in a bundle and in the context file.
const BUNDLE_PROMPTS: usize = 20;

/// Files listed per prompt in the work log, largest change first.
///
/// This is the axis that has no natural bound: a project can be edited a
/// million times, and one prompt can touch three hundred files. Twenty prompts
/// were already the cap; without this, a single refactor turns the work log —
/// and therefore every Enhance request — into a file listing.
const WORK_LOG_FILES: usize = 5;
/// Ceiling for the whole "Where we left off" section. Past this the older
/// entries are dropped, because they are the least useful part of a resume.
pub(super) const WORK_LOG_BUDGET: usize = 4_000;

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
pub(super) fn render_files(conn: &Connection, project_id: &str, budget: usize, draft: &str) -> String {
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
pub(super) fn tech_stack(conn: &Connection, project_id: &str) -> String {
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
pub(super) fn evolution(conn: &Connection, project_id: &str, folders: &[String]) -> String {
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
/// Tidy a captured prompt for display without changing what it says.
///
/// Whitespace only: newlines and runs of spaces collapse to one space, the
/// first letter is capitalised, and a sentence-ending period is added. That is
/// the whole of "fix the grammar" that can be done without a model — and a
/// model is the wrong tool here, because this runs on every autosync and
/// because anything that can rephrase will eventually rephrase away the detail
/// that made the prompt worth keeping. Typos survive on purpose: "applicatio"
/// is the user's word, and guessing at it is rewriting.
pub(super) fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.trim().chars() {
        if c.is_whitespace() {
            space = true;
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        out.push(c);
    }
    let mut chars = out.chars();
    let mut fixed: String = match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => return out,
    };
    if fixed.ends_with(|c: char| c.is_alphanumeric()) {
        fixed.push('.');
    }
    fixed
}

/// How one file changed, from the before/after snapshots tracking kept.
///
/// ponytail: a multiset difference over lines, not a real diff — the counts
/// agree with a diff for edits, and treat a pure move as no change, which for a
/// one-line summary is the more useful answer anyway.
pub(super) fn describe_change(before: Option<&str>, after: Option<&str>) -> String {
    match (before, after) {
        (None, Some(a)) => format!("added, {} lines", a.lines().count()),
        (Some(_), None) => "deleted".to_string(),
        (Some(b), Some(a)) => {
            let mut counts: std::collections::HashMap<&str, i64> = std::collections::HashMap::new();
            for l in b.lines() {
                *counts.entry(l).or_default() += 1;
            }
            for l in a.lines() {
                *counts.entry(l).or_default() -= 1;
            }
            let removed: i64 = counts.values().filter(|v| **v > 0).sum();
            let added: i64 = -counts.values().filter(|v| **v < 0).sum::<i64>();
            if added == 0 && removed == 0 {
                "touched, no line changes".to_string()
            } else {
                format!("+{added} -{removed} lines")
            }
        }
        (None, None) => "changed".to_string(),
    }
}

pub(super) fn render_work_log(conn: &Connection, project_id: &str, folders: &[String]) -> String {
    let mut prompts = crate::db::recent_prompts(conn, project_id, BUNDLE_PROMPTS);
    prompts.reverse(); // recent_prompts is oldest-first; a resume reads newest-first
    if prompts.is_empty() {
        return String::new();
    }
    let head = "\n## Where we left off\n\nMost recent first. Each entry is what the user asked, \
                then how each file changed as a result.\n\n";
    let mut out = String::from(head);
    for p in &prompts {
        // Newest first, so the budget spends itself on what matters and simply
        // stops. Truncating the *oldest* entries is the whole point: a resume
        // needs where you are, not where you started.
        if out.chars().count() >= WORK_LOG_BUDGET {
            out.push_str("  … earlier prompts omitted\n");
            break;
        }
        let text: String = p["text"].as_str().unwrap_or("").chars().take(400).collect();
        out.push_str(&format!("- {}\n", tidy(&text)));
        let id: i64 = p["id"].as_str().unwrap_or("").parse().unwrap_or(-1);
        let rows: Vec<(String, Option<String>, Option<String>, bool)> = conn
            .prepare(
                "SELECT path, before, after, reverted FROM changes
                 WHERE prompt_id = ?1 ORDER BY path",
            )
            .and_then(|mut st| {
                let r = st.query_map([id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)? != 0))
                })?;
                r.collect()
            })
            .unwrap_or_default();
        // biggest change first, so the five that survive are the informative ones
        let mut described: Vec<(usize, String)> = rows
            .into_iter()
            .map(|(path, before, after, reverted)| {
                let size = before.as_deref().map_or(0, |b| b.lines().count())
                    + after.as_deref().map_or(0, |a| a.lines().count());
                let note = if reverted { " (reverted)" } else { "" };
                let line = format!(
                    "  - {}: {}{note}\n",
                    rel(folders, &path),
                    describe_change(before.as_deref(), after.as_deref()),
                );
                (size, line)
            })
            .collect();
        described.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
        let extra = described.len().saturating_sub(WORK_LOG_FILES);
        for (_, line) in described.iter().take(WORK_LOG_FILES) {
            out.push_str(line);
        }
        if extra > 0 {
            out.push_str(&format!("  - … and {extra} more files\n"));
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

pub(super) fn project_name(store: &Value, project_id: &str) -> Result<String, String> {
    store["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(project_id)))
        .and_then(|p| p["name"].as_str())
        .map(str::to_string)
        .ok_or_else(|| "Project not found".to_string())
}

// -- project context file (one file any IDE can read) --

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

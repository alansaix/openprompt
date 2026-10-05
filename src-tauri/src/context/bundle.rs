//! Rank indexed files and render the context bundle for Enhance.

use rusqlite::Connection;
use serde_json::Value;
use std::path::Path;

use crate::store::{now_ms, read_store};

use super::index::settings;

/// …and one cross-IDE bundle. Larger, because it replaces re-explaining.
const BUNDLE_BUDGET: usize = 24_000;

/// Recent prompts carried in a bundle and in the context file.
const BUNDLE_PROMPTS: usize = 20;

/// Files listed per prompt in the work log, largest change first.
const WORK_LOG_FILES: usize = 5;
/// Ceiling for "Where we left off"; older entries drop first.
pub(super) const WORK_LOG_BUDGET: usize = 4_000;

/// Words worth matching on: short ones ("the", "a", "fix") match everything.
fn tokens(text: &str) -> std::collections::HashSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 3)
        .map(str::to_string)
        .collect()
}

/// How much a file looks like the draft.
// ponytail: substring counting, not BM25. Swap in FTS5 if ranking stops holding.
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

/// Indexed files rendered as prompt text, stopping at `budget` chars.
pub(super) fn render_files(
    conn: &Connection,
    project_id: &str,
    budget: usize,
    draft: &str,
) -> String {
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

/// Path relative to the project's folders; drop absolute prefixes. Only at a
/// separator - `/code/src` is not a prefix of `/code/src-tauri/x` - and in
/// either slash, so Windows paths come out as `src\db.rs`, not `\db.rs`.
pub(super) fn rel<'a>(folders: &[String], path: &'a str) -> &'a str {
    let sep = |c: char| c == '/' || c == '\\';
    folders
        .iter()
        .filter_map(|f| {
            let f = f.trim_end_matches(sep);
            let rest = path.strip_prefix(f)?;
            (rest.is_empty() || rest.starts_with(sep))
                .then(|| (f.len(), rest.trim_start_matches(sep)))
        })
        // nested folders: the deepest one says the most
        .max_by_key(|(n, _)| *n)
        .map_or(path, |(_, rest)| rest)
}

/// The language a source file is written in, by its extension.
pub(super) fn language_of(path: &str) -> Option<&'static str> {
    let ext = Path::new(path).extension().and_then(|e| e.to_str())?;
    Some(match ext {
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
        _ => return None,
    })
}

/// Files that name a project's dependencies.
const MANIFESTS: [&str; 5] = [
    "package.json",
    "Cargo.toml",
    "pyproject.toml",
    "go.mod",
    "requirements.txt",
];

/// `path` is a manifest - by file name, in either slash.
pub(super) fn is_manifest(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    MANIFESTS.contains(&name)
}

/// The project's manifests: `(path, content)`. Filtered by name here, not in
/// SQL - `LIKE '%/package.json'` never matched a Windows path.
pub(super) fn manifests(conn: &Connection, project_id: &str) -> Vec<(String, String)> {
    conn.prepare(
        "SELECT path, content FROM context_files WHERE project_id = ?1
         AND (path LIKE '%package.json' OR path LIKE '%Cargo.toml'
              OR path LIKE '%pyproject.toml' OR path LIKE '%go.mod'
              OR path LIKE '%requirements.txt')",
    )
    .and_then(|mut st| {
        let r = st.query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        r.collect::<Result<Vec<(String, String)>, _>>()
    })
    .unwrap_or_default()
    .into_iter()
    .filter(|(path, _)| is_manifest(path))
    .collect()
}

/// Frameworks and key libraries the manifests name.
pub(super) fn frameworks_in<'a>(
    manifests: impl IntoIterator<Item = &'a str>,
) -> std::collections::BTreeSet<&'static str> {
    // Quote needles so "react" does not also match preact.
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
    let manifests: Vec<&str> = manifests.into_iter().collect();
    FRAMEWORKS
        .iter()
        .filter(|(needle, _)| manifests.iter().any(|m| m.contains(needle)))
        .map(|(_, name)| *name)
        .collect()
}

/// Detected stack from indexed paths and manifests (orientation, not truth).
pub(super) fn tech_stack(conn: &Connection, project_id: &str) -> String {
    let paths: Vec<String> = conn
        .prepare("SELECT path FROM context_files WHERE project_id = ?1")
        .and_then(|mut st| {
            let r = st.query_map([project_id], |r| r.get(0))?;
            r.collect()
        })
        .unwrap_or_default();
    let mut langs: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for lang in paths.iter().filter_map(|p| language_of(p)) {
        *langs.entry(lang).or_default() += 1;
    }
    let mut ranked: Vec<(&str, usize)> = langs.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    ranked.truncate(5);

    let manifests = manifests(conn, project_id);
    let found = frameworks_in(manifests.iter().map(|(_, m)| m.as_str()));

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

/// Evolution narrative from captured history.
pub(super) fn evolution(conn: &Connection, project_id: &str, folders: &[String]) -> String {
    evolution_for(conn, project_id, folders, &[])
}

/// Hotspots listed when a request names none of them.
const FOCUS_HOTSPOTS: usize = 3;

/// [`evolution`], with only the hotspots `focus` names when it has terms (the
/// top few when it names none).
pub(super) fn evolution_for(
    conn: &Connection,
    project_id: &str,
    folders: &[String],
    focus: &[crate::db::Term],
) -> String {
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
        "\n## How this project has evolved\n\n{n} prompts captured - the first {}, \
         the latest {} - via {}.\n",
        age(first),
        age(last),
        sources.join(", ")
    );
    // a request picks among more of them than the overview lists
    let pool = if focus.is_empty() { 8 } else { 40 };
    let mut hot: Vec<(String, i64)> = conn
        .prepare(
            "SELECT path, COUNT(*) c FROM changes WHERE project_id = ?1
             GROUP BY path ORDER BY c DESC, path LIMIT ?2",
        )
        .and_then(|mut st| {
            let r = st.query_map(rusqlite::params![project_id, pool], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
            r.collect::<Result<Vec<_>, _>>()
        })
        .unwrap_or_default();
    if !focus.is_empty() {
        let named: Vec<(String, i64)> = hot
            .iter()
            .filter(|(p, _)| crate::db::covered_terms(rel(folders, p), focus) > 0)
            .take(8)
            .cloned()
            .collect();
        hot = if named.is_empty() {
            hot.into_iter().take(FOCUS_HOTSPOTS).collect()
        } else {
            named
        };
    }
    if !hot.is_empty() {
        out.push_str("\nFiles the work keeps coming back to (most-changed first):\n\n");
        for (p, c) in &hot {
            out.push_str(&format!("- {} ({c} changes)\n", rel(folders, p)));
        }
    }
    out
}

/// The work log: recent prompts newest-first, each with the files it changed.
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

/// Heading of the work log, in the full digest and a focused one alike.
pub(super) const WORK_LOG_HEAD: &str = "\n## Where we left off\n\nMost recent first. Each entry \
     is what the user asked, then how each file changed as a result.\n\n";

pub(super) fn render_work_log(conn: &Connection, project_id: &str, folders: &[String]) -> String {
    let mut prompts = crate::db::recent_prompts(conn, project_id, BUNDLE_PROMPTS);
    prompts.reverse(); // recent_prompts is oldest-first; a resume reads newest-first
    if prompts.is_empty() {
        return String::new();
    }
    // lazily, so the entries past the budget never read their changes
    let entries = prompts.iter().map(|p| {
        let id: i64 = p["id"].as_str().unwrap_or("").parse().unwrap_or(-1);
        work_log_entry(conn, id, p["text"].as_str().unwrap_or(""), folders)
    });
    render_entries(WORK_LOG_HEAD, entries, WORK_LOG_BUDGET)
}

/// `head`, then entries until `budget` is spent; says so when it stops early.
pub(super) fn render_entries(
    head: &str,
    entries: impl IntoIterator<Item = String>,
    budget: usize,
) -> String {
    let mut out = String::from(head);
    for entry in entries {
        // Newest first; drop the oldest when the budget runs out.
        if out.chars().count() >= budget {
            out.push_str("  … earlier prompts omitted\n");
            break;
        }
        out.push_str(&entry);
    }
    out
}

/// One work-log entry: what the user asked, then how each file changed.
pub(super) fn work_log_entry(
    conn: &Connection,
    prompt_id: i64,
    text: &str,
    folders: &[String],
) -> String {
    let text: String = text.chars().take(400).collect();
    let mut out = format!("- {}\n", tidy(&text));
    let rows: Vec<(String, Option<String>, Option<String>, bool)> = conn
        .prepare(
            "SELECT path, before, after, reverted FROM changes
             WHERE prompt_id = ?1 ORDER BY path",
        )
        .and_then(|mut st| {
            let r = st.query_map([prompt_id], |r| {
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
    out
}

/// A project's notes with a body, newest first: `(id, heading, text)`.
pub(super) fn note_rows(conn: &Connection, project_id: &str) -> Vec<(i64, String, String)> {
    conn.prepare(
        "SELECT id, title, text FROM notes
         WHERE project_id = ?1 ORDER BY updated_at DESC, id DESC",
    )
    .and_then(|mut st| {
        let r = st.query_map([project_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        r.collect::<Result<Vec<_>, _>>()
    })
    .unwrap_or_default()
    .into_iter()
    .filter(|(_, _, text)| !text.trim().is_empty())
    .map(|(id, title, text)| {
        let heading = if title.trim().is_empty() {
            "Untitled".to_string()
        } else {
            title.trim().to_string()
        };
        (id, heading, text.trim().to_string())
    })
    .collect()
}

/// User notes as markdown. Empty bodies are omitted so they don't add noise.
pub(super) fn render_notes(conn: &Connection, project_id: &str) -> String {
    let body: String = note_rows(conn, project_id)
        .into_iter()
        .map(|(_, heading, text)| format!("\n### {heading}\n{text}\n"))
        .collect();
    if body.is_empty() {
        String::new()
    } else {
        format!("\n## Notes{body}")
    }
}

/// Everything one project knows, as standalone markdown.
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
    out.push_str(&render_notes(&conn, project_id));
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

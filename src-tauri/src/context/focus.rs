//! Focused context: the part of a project's saved context and index that one
//! request needs. The whole digest costs an agent a few thousand tokens every
//! time it reads it, and a task rarely needs more than a slice of it - so what
//! goes out is chosen against the request instead of cut at a length.
//!
//! - [`focused_digest`]: goal, instructions and stack always; then the notes,
//!   hotspots and work-log entries the request names, plus the latest work.
//! - [`focused_files`]: the lines of the matching files around the request's
//!   words, with their line numbers, instead of whole 50-line chunks.
//! - [`read_indexed`]: one indexed file, prompt, note or chat, by lines - what
//!   an agent opens once a search told it where to look.

use std::path::Path;

use rusqlite::Connection;

use crate::db::{covered_terms, fts_query, query_terms, Hit, Term};
use crate::store::read_store;

use super::bundle::{
    evolution_for, note_rows, project_name, render_entries, tech_stack, work_log_entry,
    WORK_LOG_BUDGET, WORK_LOG_HEAD,
};
use super::file::trim_digest;
use super::index::{note_path, prompt_count, read_text, settings};

/// Work-log entries a focused digest always keeps: where the work is now.
const LATEST_ENTRIES: usize = 3;
/// …and the earlier prompts it adds because they match the request.
const MATCHED_ENTRIES: usize = 6;
/// Entries the overview - no request - shows.
const OVERVIEW_ENTRIES: usize = 5;
/// Room the notes get; the rest are listed by title.
const NOTES_BUDGET: usize = 3_000;
/// Lines kept either side of a line that matches.
const AROUND: usize = 3;
/// Lines one file contributes to a search answer at most.
const FILE_LINES: usize = 30;
/// A path-only match shows the head of its chunk, this many lines.
const HEAD_LINES: usize = 12;
/// A minified line says nothing past this.
const LINE_CHARS: usize = 300;
/// `read_project`: lines returned when the caller names no end…
const READ_LINES: usize = 200;
/// …the most one call returns…
const READ_MAX_LINES: usize = 400;
/// …and its ceiling in chars, for files of very long lines.
const READ_MAX_CHARS: usize = 16_000;

/// The project's saved context trimmed to what `request` needs: goal,
/// instructions and stack whole; the notes, hotspots and earlier prompts it
/// names; the latest few prompts. An empty request is the overview. `tools`
/// says the reader can call the MCP tools, so what is left out is named with
/// the call that fetches it.
pub fn focused_digest(
    project_id: &str,
    request: &str,
    budget: usize,
    tools: bool,
) -> Result<String, String> {
    let store = read_store();
    let name = project_name(&store, project_id)?;
    let (instructions, _) = settings(&store, project_id);
    let folders = crate::store::project_folders(&store, project_id);
    let conn = crate::db::open()?;
    Ok(digest_for(
        &conn,
        &DigestOf {
            project_id,
            name: &name,
            instructions: &instructions,
            folders: &folders,
        },
        request,
        budget,
        tools,
    ))
}

/// Which project a digest describes.
pub(super) struct DigestOf<'a> {
    pub project_id: &'a str,
    pub name: &'a str,
    pub instructions: &'a str,
    pub folders: &'a [String],
}

pub(super) fn digest_for(
    conn: &Connection,
    of: &DigestOf,
    request: &str,
    budget: usize,
    tools: bool,
) -> String {
    let terms = query_terms(request);
    let mut out = format!(
        "# Saved context: {}\n\nThe running context of this project, kept by OpenPrompt across \
         chats and IDEs. Pick up from where the work already is rather than starting over.{}\n",
        of.name,
        if terms.is_empty() {
            ""
        } else {
            " Trimmed to what this request needs."
        }
    );
    if !of.instructions.is_empty() {
        out.push_str(&format!(
            "\n## Goal & instructions\n\n{}\n",
            of.instructions
        ));
    }
    out.push_str(&focused_notes(conn, of.project_id, &terms, tools));
    out.push_str(&tech_stack(conn, of.project_id));
    out.push_str(&evolution_for(conn, of.project_id, of.folders, &terms));
    out.push_str(&focused_work_log(
        conn,
        of.project_id,
        of.folders,
        &terms,
        tools,
    ));
    trim_digest(&out, budget)
}

/// Notes the request names, whole; the others by title. No request: every
/// note, while they fit.
fn focused_notes(conn: &Connection, project_id: &str, terms: &[Term], tools: bool) -> String {
    let notes = note_rows(conn, project_id);
    if notes.is_empty() {
        return String::new();
    }
    let mut body = String::new();
    let mut listed: Vec<String> = vec![];
    for (id, heading, text) in notes {
        let wanted = terms.is_empty() || covered_terms(&format!("{heading}\n{text}"), terms) > 0;
        let block = format!("\n### {heading}\n{text}\n");
        let fits = body.chars().count() + block.chars().count() <= NOTES_BUDGET;
        if wanted && fits {
            body.push_str(&block);
        } else if wanted && body.is_empty() {
            // one long note the request is about: its start, not just its title
            let head: String = block.chars().take(NOTES_BUDGET).collect();
            body.push_str(head.trim_end());
            body.push_str(&format!(
                "\n… (truncated{})\n",
                if tools {
                    format!("; `read_project` with {} opens all of it", note_path(id))
                } else {
                    String::new()
                }
            ));
        } else if tools {
            listed.push(format!("{heading} ({})", note_path(id)));
        } else {
            listed.push(heading);
        }
    }
    if !listed.is_empty() {
        body.push_str(&format!(
            "\n{}: {}.{}\n",
            if body.is_empty() {
                "Notes"
            } else {
                "Other notes"
            },
            listed.join(", "),
            if tools {
                " `read_project` opens one."
            } else {
                ""
            }
        ));
    }
    format!("\n## Notes\n{body}")
}

/// The latest prompts, then the earlier ones the request is about.
fn focused_work_log(
    conn: &Connection,
    project_id: &str,
    folders: &[String],
    terms: &[Term],
    tools: bool,
) -> String {
    let latest_n = if terms.is_empty() {
        OVERVIEW_ENTRIES
    } else {
        LATEST_ENTRIES
    };
    let latest: Vec<(i64, String)> = crate::db::recent_prompts(conn, project_id, latest_n)
        .iter()
        .rev() // oldest-first → newest-first
        .map(|p| {
            (
                p["id"].as_str().unwrap_or("").parse().unwrap_or(-1),
                p["text"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    if latest.is_empty() {
        return String::new();
    }
    let mut earlier: Vec<(i64, String)> = matching_prompts(conn, project_id, terms)
        .into_iter()
        .filter(|(id, _)| !latest.iter().any(|(l, _)| l == id))
        .take(MATCHED_ENTRIES)
        .collect();
    earlier.sort_by_key(|(id, _)| std::cmp::Reverse(*id));
    let shown = latest.len() + earlier.len();

    let latest_entries = latest
        .iter()
        .map(|(id, text)| work_log_entry(conn, *id, text, folders));
    let earlier_entries = earlier.iter().enumerate().map(|(i, (id, text))| {
        let entry = work_log_entry(conn, *id, text, folders);
        if i == 0 {
            format!("\nEarlier prompts about this:\n\n{entry}")
        } else {
            entry
        }
    });
    let mut out = render_entries(
        WORK_LOG_HEAD,
        latest_entries.chain(earlier_entries),
        WORK_LOG_BUDGET,
    );
    let more = prompt_count(conn, project_id).saturating_sub(shown);
    if tools && more > 0 {
        out.push_str(&format!(
            "\n{more} other prompts are in the project index; `search_project` finds them.\n"
        ));
    }
    out
}

/// The project's prompts that are about `terms`, best first: BM25 over the
/// prompt text, then only those holding two of the request's words (one, for
/// a one-word request) and at least half as many as the best one does. One
/// shared word is not the same subject, and a digest adds these unasked.
fn matching_prompts(conn: &Connection, project_id: &str, terms: &[Term]) -> Vec<(i64, String)> {
    if terms.is_empty() {
        return vec![];
    }
    let query = fts_query(terms);
    let found: Vec<(i64, String)> = conn
        .prepare(
            "SELECT p.id, p.text FROM prompts_fts
             JOIN prompts p ON p.id = prompts_fts.rowid
             WHERE prompts_fts MATCH ?1 AND p.project_id = ?2
             ORDER BY bm25(prompts_fts) LIMIT 40",
        )
        .and_then(|mut st| {
            let rows = st.query_map(rusqlite::params![query, project_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
            rows.collect()
        })
        .unwrap_or_default();
    let scored: Vec<(usize, (i64, String))> = found
        .into_iter()
        .map(|p| (covered_terms(&p.1, terms), p))
        .collect();
    let best = scored.iter().map(|(c, _)| *c).max().unwrap_or(0);
    let floor = best.div_ceil(2).max(terms.len().min(2));
    let mut kept: Vec<(usize, (i64, String))> =
        scored.into_iter().filter(|(c, _)| *c >= floor).collect();
    // more of the request's words first; BM25 order within the same count
    kept.sort_by_key(|(c, _)| std::cmp::Reverse(*c));
    kept.into_iter().map(|(_, p)| p).collect()
}

/// The indexed files that match `request`, as the lines around its words with
/// their line numbers. At most `limit` files and `budget` chars.
pub fn focused_files(
    conn: &Connection,
    project_id: &str,
    request: &str,
    limit: usize,
    budget: usize,
) -> String {
    let hits = crate::db::rank_context_hits(conn, project_id, request, limit);
    render_snippets(&hits, &query_terms(request), budget)
}

/// One window of a file: `(first line, last line, text)`.
type Window = (usize, usize, String);

/// The lines of `hit` worth showing for `terms`: the lines holding the most of
/// them first, each with `around` lines either side (never across a chunk
/// edge), until `max_lines`; then in file order, runs merged. A file that
/// matched on its path alone shows its head.
pub(super) fn snippet_windows(
    hit: &Hit,
    terms: &[Term],
    around: usize,
    max_lines: usize,
) -> Vec<Window> {
    // (line number, text, chunk index) across the file's chunks
    let mut lines: Vec<(usize, &str, usize)> = vec![];
    for (c, (start, content)) in hit.chunks.iter().enumerate() {
        for (i, l) in content.lines().enumerate() {
            lines.push((start + i, l, c));
        }
    }
    if lines.is_empty() {
        return vec![];
    }
    let scored: Vec<(usize, usize)> = lines
        .iter()
        .enumerate()
        .map(|(i, (_, l, _))| (i, covered_terms(l, terms)))
        .filter(|(_, n)| *n > 0)
        .collect();
    // A line with one common word of a four-word request is not where the
    // match is: only lines with half the words the best line has - and two,
    // when the best has two - lead.
    let best = scored.iter().map(|(_, n)| *n).max().unwrap_or(0);
    let floor = best.div_ceil(2).max(best.min(2));
    let mut scored: Vec<(usize, usize)> = scored.into_iter().filter(|(_, n)| *n >= floor).collect();
    let mut keep = std::collections::BTreeSet::new();
    if scored.is_empty() {
        keep.extend(0..lines.len().min(HEAD_LINES.min(max_lines)));
    }
    scored.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    for (i, _) in scored {
        let chunk = lines[i].2;
        let from = (i.saturating_sub(around)..=i)
            .find(|j| lines[*j].2 == chunk)
            .unwrap_or(i);
        let to = (i..=(i + around).min(lines.len() - 1))
            .rev()
            .find(|j| lines[*j].2 == chunk)
            .unwrap_or(i);
        let new = (from..=to).filter(|j| !keep.contains(j)).count();
        if keep.len() + new > max_lines {
            if keep.is_empty() {
                keep.insert(i); // at least the line itself
            }
            continue;
        }
        keep.extend(from..=to);
    }
    let mut windows: Vec<Window> = vec![];
    for i in keep {
        let (n, text, _) = lines[i];
        let text = clip_line(text);
        match windows.last_mut() {
            Some((_, last, body)) if *last + 1 == n => {
                *last = n;
                body.push_str(&text);
                body.push('\n');
            }
            _ => windows.push((n, n, format!("{text}\n"))),
        }
    }
    windows
}

/// [`snippet_windows`] as a search answer shows them.
pub(super) fn search_windows(hit: &Hit, terms: &[Term]) -> Vec<Window> {
    snippet_windows(hit, terms, AROUND, FILE_LINES)
}

fn clip_line(line: &str) -> String {
    if line.chars().count() <= LINE_CHARS {
        return line.to_string();
    }
    let head: String = line.chars().take(LINE_CHARS).collect();
    format!("{head} …")
}

/// Search hits as line-numbered excerpts, best file first, within `budget`.
pub(super) fn render_snippets(hits: &[Hit], terms: &[Term], budget: usize) -> String {
    let mut out = String::new();
    let mut left_out: Vec<&str> = vec![];
    for hit in hits {
        let mut block = format!("\n--- {} ---\n", hit.path);
        for (i, (from, to, text)) in snippet_windows(hit, terms, AROUND, FILE_LINES)
            .iter()
            .enumerate()
        {
            if i > 0 {
                block.push_str("…\n");
            }
            block.push_str(&format!("[lines {from}-{to}]\n{text}"));
        }
        let used = out.chars().count();
        if used + block.chars().count() <= budget {
            out.push_str(&block);
        } else if used == 0 {
            // the best file alone is over: its top, not nothing
            let head: String = block.chars().take(budget).collect();
            let head = head.rsplit_once('\n').map_or(head.as_str(), |(h, _)| h);
            out.push_str(head);
            out.push_str("\n… (truncated)\n");
        } else {
            left_out.push(&hit.path);
        }
    }
    if !left_out.is_empty() {
        out.push_str(&format!(
            "\nAlso matching, left out for length: {}\n",
            left_out.join(", ")
        ));
    }
    out
}

/// Search hits as one line each: where the best match is and what it says.
/// The cheapest look at where something lives.
pub(super) fn render_paths(hits: &[Hit], terms: &[Term]) -> String {
    let mut out = String::new();
    for hit in hits {
        let best = hit
            .chunks
            .iter()
            .flat_map(|(start, content)| {
                content
                    .lines()
                    .enumerate()
                    .map(move |(i, l)| (start + i, l))
            })
            .map(|(n, l)| (covered_terms(l, terms), n, l))
            // most terms, then the earliest line
            .max_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        match best {
            Some((c, n, line)) if c > 0 => {
                let line: String = line.trim().chars().take(120).collect();
                out.push_str(&format!("- {}:{n} - {line}\n", hit.path));
            }
            _ => out.push_str(&format!("- {}\n", hit.path)),
        }
    }
    out
}

/// One indexed file - or prompt, note or chat - from line `start` (1-based)
/// to `end`, at most [`READ_MAX_LINES`]. Only what is in the project's index
/// can be read; a real file comes fresh from disk, the rest from the index.
pub fn read_indexed(
    conn: &Connection,
    project_id: &str,
    path: &str,
    start: Option<usize>,
    end: Option<usize>,
) -> Result<String, String> {
    // A note or prompt reads from its own table: the index only has it after
    // the next re-index, and a digest may already have named it.
    let (found, body) = match live_record(conn, project_id, path.trim()) {
        Some(body) => (path.trim().to_string(), body),
        None => {
            let (found, indexed) = resolve_indexed(conn, project_id, path)?;
            let virtual_path = found.contains("://");
            let body = (!virtual_path)
                .then(|| read_text(Path::new(&found)).ok())
                .flatten()
                .unwrap_or(indexed);
            (found, body)
        }
    };
    let lines: Vec<&str> = body.lines().collect();
    let n = lines.len();
    let from = start.unwrap_or(1).max(1);
    if from > n.max(1) {
        return Err(format!("{found} has {n} lines."));
    }
    let to = end
        .unwrap_or(from + READ_LINES - 1)
        .max(from)
        .min(from + READ_MAX_LINES - 1)
        .min(n);
    let mut text = String::new();
    let mut last = from - 1;
    for (i, line) in lines.iter().enumerate().take(to).skip(from - 1) {
        if text.chars().count() + line.chars().count() > READ_MAX_CHARS && last >= from {
            break;
        }
        text.push_str(line);
        text.push('\n');
        last = i + 1;
    }
    let mut out = format!("--- {found} (lines {from}-{last} of {n}) ---\n{text}");
    if last < n {
        out.push_str(&format!(
            "… {} more lines: call again with start_line = {}.\n",
            n - last,
            last + 1
        ));
    }
    Ok(out)
}

/// `openprompt://note/<id>` or `openprompt://prompt/<id>` of this project, as
/// its table holds it now.
fn live_record(conn: &Connection, project_id: &str, path: &str) -> Option<String> {
    if let Some(id) = path.strip_prefix("openprompt://note/") {
        let id: i64 = id.parse().ok()?;
        let (title, text): (String, String) = conn
            .query_row(
                "SELECT title, text FROM notes WHERE id = ?1 AND project_id = ?2",
                rusqlite::params![id, project_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()?;
        let title = if title.trim().is_empty() {
            "Untitled"
        } else {
            title.trim()
        };
        return Some(format!("# {title}\n{}\n", text.trim()));
    }
    let id: i64 = path.strip_prefix("openprompt://prompt/")?.parse().ok()?;
    conn.query_row(
        "SELECT text FROM prompts WHERE id = ?1 AND project_id = ?2",
        rusqlite::params![id, project_id],
        |r| r.get(0),
    )
    .ok()
}

/// The indexed path `want` names and its indexed body: the path as written,
/// in another spelling (`\` or `/`, any case on Windows), or relative to a
/// project folder when exactly one indexed file ends with it.
fn resolve_indexed(
    conn: &Connection,
    project_id: &str,
    want: &str,
) -> Result<(String, String), String> {
    let want = want.trim();
    let body = |path: &str| -> Option<String> {
        conn.query_row(
            "SELECT content FROM context_files WHERE project_id = ?1 AND path = ?2",
            rusqlite::params![project_id, path],
            |r| r.get(0),
        )
        .ok()
    };
    if let Some(b) = body(want) {
        return Ok((want.to_string(), b));
    }
    let norm = |p: &str| crate::paths::path_key(p);
    let w = norm(want);
    let w = w.trim_start_matches("./");
    let paths: Vec<String> = conn
        .prepare("SELECT path FROM context_files WHERE project_id = ?1")
        .and_then(|mut st| {
            let rows = st.query_map([project_id], |r| r.get(0))?;
            rows.collect()
        })
        .unwrap_or_default();
    let mut matches: Vec<&String> = paths.iter().filter(|p| norm(p) == w).collect();
    if matches.is_empty() && !w.is_empty() {
        let tail = format!("/{w}");
        matches = paths.iter().filter(|p| norm(p).ends_with(&tail)).collect();
    }
    match matches.as_slice() {
        [one] => {
            let b = body(one).unwrap_or_default();
            Ok(((*one).clone(), b))
        }
        [] => Err(format!(
            "{want} is not in the project index. `search_project` finds what is."
        )),
        many => Err(format!(
            "{want} matches several indexed files - pass the full path of one:\n{}",
            many.iter()
                .take(10)
                .map(|p| format!("- {p}"))
                .collect::<Vec<_>>()
                .join("\n")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        conn
    }

    fn prompt(conn: &Connection, text: &str, at: u64) -> i64 {
        crate::db::insert(conn, "p1", text, "cursor", at, None, Some("/w")).unwrap();
        conn.last_insert_rowid()
    }

    fn of<'a>(folders: &'a [String]) -> DigestOf<'a> {
        DigestOf {
            project_id: "p1",
            name: "Shop",
            instructions: "Use pnpm.",
            folders,
        }
    }

    fn stems(text: &str) -> Vec<String> {
        query_terms(text).into_iter().map(|t| t.stem).collect()
    }

    #[test]
    fn identifiers_split_into_their_words() {
        assert_eq!(
            stems("fix deleteProjectData in the HTTPServer"),
            [
                "deleteprojectdata",
                "delet",
                "project",
                "data",
                "httpserver",
                "http",
                "server"
            ]
        );
        // filler and short words are not the request; nothing repeats
        assert_eq!(stems("please make the login login work"), ["login", "work"]);
        assert!(query_terms("do it").is_empty());
    }

    /// Endings come off, so a request in plain English finds the code.
    #[test]
    fn words_match_across_their_endings() {
        assert_eq!(
            stems("deleting deleted delete prompts indexes processes class files"),
            ["delet", "prompt", "index", "process", "class", "file"]
        );
        let terms = query_terms("deleting a project should clear the prompts database");
        let code = "fn delete_project_data(conn) { /* every prompt */ } // databases";
        assert_eq!(covered_terms(code, &terms), 4, "all but `clear`");
        // a short word the stemmer left alone matches whole…
        assert_eq!(
            covered_terms("let fmt = format!()", &query_terms("form")),
            0
        );
        assert_eq!(covered_terms("<form>", &query_terms("form")), 1);
        // …and an identifier's parts count
        assert_eq!(
            covered_terms("deleteProject()", &query_terms("projects")),
            1
        );
    }

    /// A request gets the notes and earlier prompts it is about, the latest
    /// work always, and the rest only by name.
    #[test]
    fn a_request_gets_its_slice_of_the_digest() {
        let conn = db();
        let folders = vec!["/w".to_string()];
        let auth = prompt(&conn, "add oauth login with github", 1_000);
        conn.execute(
            "INSERT INTO changes(prompt_id, project_id, folder, path, before, after)
             VALUES (?1, 'p1', '/w', '/w/src/auth.rs', 'a\n', 'a\nb\n')",
            [auth],
        )
        .unwrap();
        prompt(&conn, "tune the invoice pdf margins", 2_000);
        prompt(&conn, "restyle the login button", 2_500);
        for i in 0..6 {
            prompt(&conn, &format!("style tweak number {i}"), 3_000 + i);
        }
        let n = crate::db::create_note(&conn, "p1").unwrap();
        let login_note: i64 = n["id"].as_str().unwrap().parse().unwrap();
        crate::db::save_note(&conn, login_note, "Login plan", "{}", "github oauth first").unwrap();
        let n = crate::db::create_note(&conn, "p1").unwrap();
        let other: i64 = n["id"].as_str().unwrap().parse().unwrap();
        crate::db::save_note(&conn, other, "Pricing", "{}", "three tiers").unwrap();

        let out = digest_for(&conn, &of(&folders), "fix the github login", 6_000, true);
        assert!(out.contains("Use pnpm."), "instructions always: {out}");
        assert!(
            out.contains("github oauth first"),
            "the note it names, whole"
        );
        assert!(!out.contains("three tiers"), "not the other note's body");
        assert!(
            out.contains(&format!("Pricing ({})", note_path(other))),
            "{out}"
        );
        assert!(
            out.contains("Style tweak number 5"),
            "the latest work stays"
        );
        assert!(
            !out.contains("Style tweak number 1."),
            "older unrelated work goes"
        );
        let earlier = out.find("Earlier prompts about this").expect(&out);
        assert!(out[earlier..].contains("Add oauth login with github"));
        assert!(
            out[earlier..].contains("src/auth.rs"),
            "with the files it changed"
        );
        assert!(!out.contains("invoice"), "an unrelated prompt stays out");
        assert!(
            !out.contains("Restyle the login"),
            "one shared word is not the subject"
        );
        assert!(out.contains("other prompts are in the project index"));

        // no request: the overview - every note, the latest five prompts
        let overview = digest_for(&conn, &of(&folders), "", 6_000, false);
        assert!(overview.contains("three tiers") && overview.contains("github oauth"));
        assert!(overview.contains("Style tweak number 1."));
        assert!(!overview.contains("Earlier prompts about this"));
        assert!(
            !overview.contains("read_project"),
            "no tools, no tool hints"
        );
    }

    fn hit(chunks: &[(usize, &str)]) -> Hit {
        Hit {
            path: "/w/src/db.rs".into(),
            chunks: chunks.iter().map(|(l, c)| (*l, c.to_string())).collect(),
        }
    }

    /// The lines around a match, numbered as in the file, runs merged.
    #[test]
    fn snippets_are_the_lines_around_the_match() {
        let mut body = String::new();
        for i in 0..50 {
            body.push_str(&format!("let filler_{i} = {i};\n"));
        }
        body = body.replace("let filler_20 = 20;", "fn delete_project() {");
        body = body.replace("let filler_23 = 23;", "    delete_project_rows();");
        let terms = query_terms("delete project");
        let w = snippet_windows(&hit(&[(101, &body)]), &terms, 2, 40);
        assert_eq!(w.len(), 1, "two near matches merge into one window: {w:?}");
        let (from, to, text) = &w[0];
        assert_eq!(
            (*from, *to),
            (119, 126),
            "line 121 - 2 through line 124 + 2"
        );
        assert!(text.starts_with("let filler_18"));
        assert!(text.contains("fn delete_project()"));

        // a cap keeps the lines holding the most terms
        let w = snippet_windows(&hit(&[(1, &body)]), &terms, 3, 1);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].2, "fn delete_project() {\n");

        // a window never runs across a gap between chunks
        let w = snippet_windows(
            &hit(&[
                (1, "a\nb\ndelete project\n"),
                (200, "delete project x\ny\n"),
            ]),
            &terms,
            5,
            40,
        );
        assert_eq!(
            w.iter().map(|w| (w.0, w.1)).collect::<Vec<_>>(),
            [(1, 3), (200, 201)]
        );

        // a path-only match shows the file's head
        let w = snippet_windows(&hit(&[(1, "x\ny\n")]), &terms, 3, 40);
        assert_eq!((w[0].0, w[0].1), (1, 2));
    }

    #[test]
    fn rendered_hits_carry_their_lines() {
        let terms = query_terms("delete project");
        let h = hit(&[(40, "fn other() {}\nfn delete_project() {}\n")]);
        let snippets = render_snippets(std::slice::from_ref(&h), &terms, 2_000);
        assert!(
            snippets.contains("--- /w/src/db.rs ---\n[lines 40-41]"),
            "{snippets}"
        );
        let paths = render_paths(&[h], &terms);
        assert_eq!(paths, "- /w/src/db.rs:41 - fn delete_project() {}\n");
    }

    /// A budget too small for every file names the ones it left out.
    #[test]
    fn snippets_stay_in_budget() {
        let terms = query_terms("login");
        let hits: Vec<Hit> = (0..5)
            .map(|i| Hit {
                path: format!("/w/login_{i}.rs"),
                chunks: vec![(1, "fn login() {}\n".repeat(30))],
            })
            .collect();
        let out = render_snippets(&hits, &terms, 900);
        assert!(out.chars().count() < 1_100, "{}", out.chars().count());
        assert!(
            out.contains("Also matching, left out for length: "),
            "{out}"
        );
    }

    /// Reading by lines: exact path, another spelling, a relative tail, and a
    /// note - but nothing outside the index.
    #[test]
    fn read_opens_indexed_files_by_line() {
        let conn = db();
        let body: String = (1..=500).map(|i| format!("line {i}\n")).collect();
        let path = if cfg!(windows) {
            "C:\\code\\shop\\src\\db.rs"
        } else {
            "/code/shop/src/db.rs"
        };
        crate::context::upsert(&conn, "p1", path, &body).unwrap();
        crate::context::upsert(&conn, "p1", "openprompt://note/7", "# Plan\nship it\n").unwrap();
        crate::context::upsert(&conn, "p2", "/code/other/secret.rs", "nope").unwrap();

        let out = read_indexed(&conn, "p1", path, Some(10), Some(12)).unwrap();
        assert!(out.contains("(lines 10-12 of 500)"), "{out}");
        assert!(out.contains("line 10\nline 11\nline 12\n"));
        assert!(out.contains("call again with start_line = 13"));

        // the default stops at READ_LINES, and a range past the cap is cut
        let out = read_indexed(&conn, "p1", path, None, None).unwrap();
        assert!(
            out.contains(&format!("(lines 1-{READ_LINES} of 500)")),
            "{out}"
        );
        let out = read_indexed(&conn, "p1", path, Some(1), Some(10_000)).unwrap();
        assert!(out.contains(&format!("(lines 1-{READ_MAX_LINES} of 500)")));

        // relative to a project folder, in either slash
        let out = read_indexed(&conn, "p1", "src/db.rs", Some(500), None).unwrap();
        assert!(
            out.contains("line 500\n") && !out.contains("more lines"),
            "{out}"
        );

        let note = read_indexed(&conn, "p1", "openprompt://note/7", None, None).unwrap();
        assert!(note.contains("ship it"));

        // a note or prompt the index has not caught up with yet reads live -
        // its own project's only
        let n = crate::db::create_note(&conn, "p1").unwrap();
        let fresh: i64 = n["id"].as_str().unwrap().parse().unwrap();
        crate::db::save_note(&conn, fresh, "Todo", "{}", "ship the focus tool").unwrap();
        let note = read_indexed(&conn, "p1", &note_path(fresh), None, None).unwrap();
        assert!(note.contains("# Todo\nship the focus tool"), "{note}");
        assert!(read_indexed(&conn, "p2", &note_path(fresh), None, None).is_err());
        let id = prompt(&conn, "wire up the read tool", 5);
        let p = read_indexed(
            &conn,
            "p1",
            &super::super::index::prompt_path(id),
            None,
            None,
        );
        assert!(p.unwrap().contains("wire up the read tool"));

        // another project's file is not this project's to read
        assert!(read_indexed(&conn, "p1", "/code/other/secret.rs", None, None).is_err());
        assert!(read_indexed(&conn, "p1", "secret.rs", None, None).is_err());
        assert!(read_indexed(&conn, "p1", path, Some(501), None).is_err());
    }

    /// Paths in the digest are relative at a separator, in either slash; a
    /// sibling folder sharing a name prefix is not inside the other.
    #[test]
    fn digest_paths_are_relative_at_a_separator() {
        use super::super::bundle::rel;
        let folders = ["C:\\code\\app\\src".to_string(), "/srv/web".to_string()];
        assert_eq!(rel(&folders, "C:\\code\\app\\src\\db.rs"), "db.rs");
        assert_eq!(rel(&folders, "C:\\code\\app\\src\\ui\\a.tsx"), "ui\\a.tsx");
        assert_eq!(
            rel(&folders, "C:\\code\\app\\src-tauri\\x.rs"),
            "C:\\code\\app\\src-tauri\\x.rs",
            "src is not a parent of src-tauri"
        );
        assert_eq!(rel(&folders, "/srv/web/pages/index.ts"), "pages/index.ts");
        // the deeper of two nested folders wins
        let nested = ["/srv".to_string(), "/srv/web".to_string()];
        assert_eq!(rel(&nested, "/srv/web/a.ts"), "a.ts");
    }

    /// Near-misses - a file sharing one word of a three-word request with
    /// nothing else - stay out of the hits.
    #[test]
    fn near_misses_are_cut() {
        let conn = db();
        let put = |path: &str, body: &str| crate::context::upsert(&conn, "p1", path, body).unwrap();
        put(
            "/w/src/invoice_pdf.rs",
            "fn render_invoice_pdf(margins: Margins) {}",
        );
        put("/w/src/readme.md", "we render things");
        put("/w/src/pdf_fonts.rs", "fn load_pdf_fonts() {}");
        let hits = crate::db::rank_context_hits(&conn, "p1", "render invoice pdf margins", 5);
        let paths: Vec<&str> = hits.iter().map(|h| h.path.as_str()).collect();
        assert_eq!(paths[0], "/w/src/invoice_pdf.rs");
        assert!(
            !paths.contains(&"/w/src/readme.md"),
            "one generic word: {paths:?}"
        );
        assert!(hits[0].chunks[0].0 == 1, "line numbers start at 1");
        let _ = conn.execute(
            "DELETE FROM context_files WHERE project_id = ?1",
            params!["p1"],
        );
    }
}

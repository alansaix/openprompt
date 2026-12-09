//! Pit: a project's prompts, kept in batches. Git works on one repository and
//! its code; pit works on one project and what was asked in it: each prompt,
//! the files and lines it changed, and the tokens it used. The two are kept
//! apart. No pit command reads or runs git, and nothing of git's - a git
//! commit, a branch - is in a batch or goes to Pithub with one.
//!
//! A project's batches work as branches do. Every project has `main`: each of
//! its prompts in no other batch, with no row of its own. A batch the person
//! makes is a row in `batches`. One of them, or main, is the current one, and
//! a prompt captured from then on joins it (`db::insert`).
//!
//! A batch has commits as a branch does, and they are pit's own (`pit_commits`):
//! a commit is a message over the batch's prompts that were in no commit yet.
//! A batch can have any number, one after another. A prompt in a commit stays
//! in it: it is not moved until the commit is undone.
//!
//! | Command                 | Here                                |
//! | ----------------------- | ----------------------------------- |
//! | `pit status`, `pit log` | [`status`]                          |
//! | `pit batch <name>`      | [`create`], [`delete`]              |
//! | `pit checkout <batch>`  | [`checkout`]                        |
//! | `pit commit -m <text>`  | [`commit`], [`undo_commit`]         |
//! | `pit move`              | [`move_to_batch`], [`move_prompts`] |
//! | `pit show <batch>`      | [`show`]                            |
//! | `pit push`              | [`push`]                            |
//! | `pit fetch`             | [`fetch`]                           |
//!
//! What a push sends of a batch and a commit is in `docs/api-contract.md`.

use std::collections::HashMap;

use rusqlite::{params, Connection, ToSql};
use serde_json::{json, Value};

use crate::pithub_sync::{IMPORTED, OWN};

/// The batch every project starts with. It has no row: a prompt is in it
/// while its `batch_id` is NULL.
const MAIN: &str = "main";
/// SQL on `p` for main's prompts; `?1` is the project.
const IN_MAIN: &str = "p.project_id = ?1 AND p.batch_id IS NULL";
/// SQL on `p` for a made batch's prompts; `?1` is the batch.
const IN_BATCH: &str = "p.batch_id = ?1";
/// SQL on `p` for a commit's prompts; `?1` is the commit.
const IN_COMMIT: &str = "p.pit_commit = ?1";
/// Prompts listed when a batch is opened. Its totals count all of them.
const LISTED: usize = 300;

fn id_list(ids: &[i64]) -> String {
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

fn sql(e: rusqlite::Error) -> String {
    e.to_string()
}

/// Run `f`'s statements together or not at all. A batch and a commit are each
/// two tables: half of one, left by a busy database or a quit between the
/// statements, is a prompt naming a commit that is not there.
fn together<T>(
    conn: &Connection,
    f: impl FnOnce(&Connection) -> Result<T, String>,
) -> Result<T, String> {
    let tx = conn.unchecked_transaction().map_err(sql)?;
    let out = f(&tx)?;
    tx.commit().map_err(sql)?;
    Ok(out)
}

/// The project's name, or an error where it is not on this device.
fn project_name(project: &str) -> Result<String, String> {
    let store = crate::store::read_store();
    Ok(store["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["id"].as_str() == Some(project))
        .ok_or("That project is not on this device.")?["name"]
        .as_str()
        .unwrap_or(project)
        .to_string())
}

/// The newest [`LISTED`] prompts of a batch, newest first. `filter` is SQL on `p`.
fn prompt_rows(conn: &Connection, filter: &str, args: &[&dyn ToSql]) -> Vec<Value> {
    conn.prepare(&format!(
        "SELECT p.id, substr(p.text, 1, 240), p.source, p.at, u.model,
                COALESCE(u.input, 0) + COALESCE(u.output, 0)
                    + COALESCE(u.cache_read, 0) + COALESCE(u.cache_write, 0),
                (SELECT COUNT(*) FROM changes c WHERE c.prompt_id = p.id AND c.reverted = 0),
                {OWN}, p.pit_commit
         FROM prompts p LEFT JOIN prompt_usage u ON u.prompt_id = p.id
         WHERE {filter} ORDER BY p.at DESC, p.id DESC LIMIT {LISTED}"
    ))
    .and_then(|mut st| {
        let rows = st.query_map(args, |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?.to_string(),
                "text": r.get::<_, String>(1)?,
                "source": r.get::<_, String>(2)?,
                "at": r.get::<_, i64>(3)?,
                "model": r.get::<_, Option<String>>(4)?,
                "tokens": r.get::<_, i64>(5)?,
                "files": r.get::<_, i64>(6)?,
                // false for one another device captured, copied here by a fetch
                "own": r.get::<_, bool>(7)?,
                // the pit commit it is in; null while it is in none
                "commit": r.get::<_, Option<String>>(8)?,
            }))
        })?;
        rows.collect()
    })
    .unwrap_or_default()
}

/// The files a batch's prompts changed, each once: the repository's folder
/// name, the path inside it, its lines, and how many prompts changed it.
fn file_rows(conn: &Connection, filter: &str, args: &[&dyn ToSql]) -> Vec<Value> {
    conn.prepare(&format!(
        "SELECT COALESCE(c.folder, ''), c.path, COALESCE(SUM(c.added), 0),
                COALESCE(SUM(c.removed), 0), COUNT(DISTINCT c.prompt_id)
         FROM changes c JOIN prompts p ON p.id = c.prompt_id
         WHERE {filter} AND c.reverted = 0
         GROUP BY 1, 2 ORDER BY 1, 2 LIMIT 500"
    ))
    .and_then(|mut st| {
        let rows = st.query_map(args, |r| {
            let (folder, path): (String, String) = (r.get(0)?, r.get(1)?);
            Ok(json!({
                "repo": crate::identity::folder_name(&folder),
                // never a path of this machine: inside the repository, or the name alone
                "path": crate::paths::relative_to(&folder, &path)
                    .unwrap_or_else(|| crate::identity::folder_name(&path)),
                "added": r.get::<_, i64>(2)?,
                "removed": r.get::<_, i64>(3)?,
                "prompts": r.get::<_, i64>(4)?,
            }))
        })?;
        rows.collect()
    })
    .unwrap_or_default()
}

/// What a set of prompts adds up to: how many, their files and lines, and
/// their tokens per model. `filter` is SQL on `p`.
fn totals(conn: &Connection, filter: &str, args: &[&dyn ToSql]) -> Value {
    let (prompts, files, added, removed) = conn
        .query_row(
            &format!(
                "SELECT (SELECT COUNT(*) FROM prompts p WHERE {filter}),
                        -- a change with no folder (its repository is not on
                        -- this device) is a file too: NULL || x is NULL
                        COUNT(DISTINCT COALESCE(c.folder, '') || '/' || c.path),
                        COALESCE(SUM(c.added), 0), COALESCE(SUM(c.removed), 0)
                 FROM changes c JOIN prompts p ON p.id = c.prompt_id
                 WHERE {filter} AND c.reverted = 0"
            ),
            args,
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .unwrap_or_default();
    let usage: Vec<Value> = conn
        .prepare(&format!(
            "SELECT COALESCE(u.model, ''), SUM(u.input), SUM(u.output),
                    SUM(u.cache_read + u.cache_write), SUM(u.requests), COUNT(*)
             FROM prompt_usage u JOIN prompts p ON p.id = u.prompt_id
             WHERE {filter} GROUP BY 1 ORDER BY SUM(u.input + u.output) DESC"
        ))
        .and_then(|mut st| {
            let rows = st.query_map(args, |r| {
                Ok(json!({
                    "model": r.get::<_, String>(0)?,
                    "input": r.get::<_, i64>(1)?,
                    "output": r.get::<_, i64>(2)?,
                    "cached": r.get::<_, i64>(3)?,
                    "requests": r.get::<_, i64>(4)?,
                    "prompts": r.get::<_, i64>(5)?,
                }))
            })?;
            rows.collect()
        })
        .unwrap_or_default();
    let tokens: i64 = usage
        .iter()
        .map(|u| {
            ["input", "output", "cached"]
                .iter()
                .filter_map(|k| u[k].as_i64())
                .sum::<i64>()
        })
        .sum();
    json!({
        "prompts": prompts, "files": files, "added": added, "removed": removed,
        "tokens": tokens, "usage": usage,
    })
}

/// How many commits a batch has, and how many of its prompts are in none.
/// None is main.
fn commit_counts(conn: &Connection, project: &str, batch: Option<&str>) -> (i64, i64) {
    conn.query_row(
        "SELECT (SELECT COUNT(*) FROM pit_commits WHERE project_id = ?1 AND batch_id IS ?2),
                (SELECT COUNT(*) FROM prompts
                     WHERE project_id = ?1 AND batch_id IS ?2 AND pit_commit IS NULL)",
        params![project, batch],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap_or_default()
}

/// A batch's commits, newest first, each with what its prompts add up to.
fn commit_rows(conn: &Connection, project: &str, batch: Option<&str>) -> Vec<Value> {
    let rows: Vec<(String, String, i64)> = conn
        .prepare(
            "SELECT id, message, created_at FROM pit_commits
             WHERE project_id = ?1 AND batch_id IS ?2
             -- two made in one millisecond: the one made last is the newer
             ORDER BY created_at DESC, rowid DESC",
        )
        .and_then(|mut st| {
            let rows = st.query_map(params![project, batch], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
            rows.collect()
        })
        .unwrap_or_default();
    rows.into_iter()
        .map(|(id, message, at)| {
            let mut v = totals(conn, IN_COMMIT, &[&id]);
            v["id"] = json!(id);
            v["message"] = json!(message);
            v["at"] = json!(at);
            v
        })
        .collect()
}

/// Main as the pane shows it: `id` is null, and it is current while no made
/// batch is.
fn main_value(conn: &Connection, project: &str) -> Value {
    let mut v = totals(conn, IN_MAIN, &[&project]);
    let (commits, uncommitted) = commit_counts(conn, project, None);
    v["commits"] = json!(commits);
    v["uncommitted"] = json!(uncommitted);
    let other: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM batches WHERE project_id = ?1 AND current = 1)",
            [project],
            |r| r.get(0),
        )
        .unwrap_or(false);
    v["id"] = Value::Null;
    v["title"] = json!(MAIN);
    v["current"] = json!(!other);
    v
}

/// A made batch's row with what its prompts add up to.
fn batch_value(conn: &Connection, id: &str) -> Option<Value> {
    let (title, created, pushed, current, project): (String, i64, Option<i64>, bool, String) = conn
        .query_row(
            "SELECT title, created_at, pushed_at, current, project_id FROM batches WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .ok()?;
    let mut v = totals(conn, IN_BATCH, &[&id]);
    let (commits, uncommitted) = commit_counts(conn, &project, Some(id));
    v["commits"] = json!(commits);
    v["uncommitted"] = json!(uncommitted);
    v["id"] = json!(id);
    v["title"] = json!(title);
    v["createdAt"] = json!(created);
    v["pushedAt"] = json!(pushed);
    v["current"] = json!(current);
    Some(v)
}

fn batch_ids(conn: &Connection, project: &str) -> Vec<String> {
    conn.prepare("SELECT id FROM batches WHERE project_id = ?1 ORDER BY created_at DESC, id")
        .and_then(|mut st| {
            let rows = st.query_map([project], |r| r.get(0))?;
            rows.collect()
        })
        .unwrap_or_default()
}

/// `pit status` and `pit log`: main, every made batch newest first, which one
/// is current, and how much has not been pushed to Pithub.
pub fn status(project: &str) -> Result<Value, String> {
    let name = project_name(project)?;
    let conn = crate::db::open()?;
    let pushed = crate::pithub_sync::pushed_at(project);
    let mut v = status_in(&conn, project, pushed);
    v["project"] = json!(name);
    v["pithub"] = json!(crate::pithub_sync::connected());
    Ok(v)
}

fn status_in(conn: &Connection, project: &str, pushed: Option<i64>) -> Value {
    crate::usage::fill_line_counts(conn, project);
    let batches: Vec<Value> = batch_ids(conn, project)
        .iter()
        .filter_map(|id| batch_value(conn, id))
        .collect();
    // this device's prompts captured since the last push: what a push would add
    let waiting: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM prompts WHERE project_id = ?1 AND at > ?2 AND {OWN}"),
            params![project, pushed.unwrap_or(-1)],
            |r| r.get(0),
        )
        .unwrap_or(0);
    json!({
        "main": main_value(conn, project),
        "batches": batches,
        "pushedAt": pushed,
        "waiting": waiting,
    })
}

/// What the notch shows of a project's batches: the current one, and every
/// one to switch to, main first - without the totals [`status`] adds up.
pub fn brief(project: &str) -> Option<Value> {
    let name = project_name(project).ok()?;
    let conn = crate::db::open().ok()?;
    let made: Vec<(String, String, bool)> = conn
        .prepare(
            "SELECT id, title, current FROM batches WHERE project_id = ?1
             ORDER BY created_at DESC, id",
        )
        .and_then(|mut st| {
            let rows = st.query_map([project], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<rusqlite::Result<Vec<(String, String, bool)>>>()
        })
        .unwrap_or_default();
    let checked_out = made.iter().find(|(_, _, current)| *current);
    let current = checked_out.map_or(MAIN, |(_, title, _)| title.as_str());
    let main = json!({ "id": null, "title": MAIN, "current": checked_out.is_none() });
    let batches: Vec<Value> =
        std::iter::once(main)
            .chain(made.iter().map(
                |(id, title, current)| json!({ "id": id, "title": title, "current": current }),
            ))
            .collect();
    Some(json!({
        "projectId": project,
        "project": name,
        "current": current,
        "batches": batches,
    }))
}

/// Every project on this device, for the notch's project list: its name, the
/// batch new prompts join there, and how many batches it has, main included.
/// The one a prompt was last captured in comes first; a project with none
/// keeps its place in the store, after them.
pub fn projects_brief() -> Vec<Value> {
    let store = crate::store::read_store();
    let Ok(conn) = crate::db::open() else {
        return Vec::new();
    };
    // Batches are few: read them all at once. (count, current title)
    let mut made: HashMap<String, (i64, Option<String>)> = HashMap::new();
    if let Ok(mut st) = conn.prepare(
        "SELECT project_id, COUNT(*), MAX(CASE WHEN current THEN title END)
         FROM batches GROUP BY project_id",
    ) {
        if let Ok(rows) = st.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get(2)?))
        }) {
            for (project, count, current) in rows.flatten() {
                made.insert(project, (count, current));
            }
        }
    }
    let mut out: Vec<(i64, usize, Value)> = store["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, p)| {
            let id = p["id"].as_str()?;
            let name = p["name"]
                .as_str()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or(id);
            let last: i64 = conn
                .query_row(
                    "SELECT COALESCE(MAX(at), 0) FROM prompts WHERE project_id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let (count, current) = made.get(id).cloned().unwrap_or((0, None));
            let item = json!({
                "id": id,
                "name": name,
                "current": current.as_deref().unwrap_or(MAIN),
                "batches": count + 1,
            });
            Some((last, i, item))
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    out.into_iter().map(|(_, _, item)| item).collect()
}

/// The project a prompt was last captured in, of those on this device.
pub fn newest_project() -> Option<String> {
    let store = crate::store::read_store();
    let conn = crate::db::open().ok()?;
    store["projects"]
        .as_array()?
        .iter()
        .filter_map(|p| p["id"].as_str())
        .filter_map(|id| {
            let at: Option<i64> = conn
                .query_row(
                    "SELECT MAX(at) FROM prompts WHERE project_id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .ok()?;
            Some((at?, id.to_string()))
        })
        .max()
        .map(|(_, id)| id)
}

/// Whether `batch` is a made batch of `project`.
fn in_project(conn: &Connection, project: &str, batch: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM batches WHERE id = ?1 AND project_id = ?2)",
        [batch, project],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

/// `pit batch <name>`: make a batch in the project, move `ids` into it, and
/// make it the current one if `current`. Returns its id.
pub fn create(project: &str, title: &str, ids: &[i64], current: bool) -> Result<Value, String> {
    project_name(project)?;
    let conn = crate::db::open()?;
    create_in(&conn, project, title, ids, current)
}

fn create_in(
    conn: &Connection,
    project: &str,
    title: &str,
    ids: &[i64],
    current: bool,
) -> Result<Value, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("A batch needs a name.".into());
    }
    // a name is how a person tells two batches apart
    let taken: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM batches
                 WHERE project_id = ?1 AND title = ?2 COLLATE NOCASE)",
            [project, title],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if taken || title.eq_ignore_ascii_case(MAIN) {
        return Err(format!(
            "This project already has a batch named \"{title}\"."
        ));
    }
    let id = crate::identity::new_uid();
    together(conn, |conn| {
        conn.execute(
            "INSERT INTO batches(id, project_id, title, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![id, project, title, crate::store::now_ms() as i64],
        )
        .map_err(sql)?;
        let prompts = move_in(conn, project, ids, Some(&id))?;
        if current {
            checkout_in(conn, project, Some(&id))?;
        }
        Ok(json!({ "batch": id, "prompts": prompts }))
    })
}

/// `pit checkout <batch>`: the batch new prompts join from now on. None is main.
pub fn checkout(project: &str, batch: Option<&str>) -> Result<(), String> {
    project_name(project)?;
    checkout_in(&crate::db::open()?, project, batch)
}

fn checkout_in(conn: &Connection, project: &str, batch: Option<&str>) -> Result<(), String> {
    if batch.is_some_and(|id| !in_project(conn, project, id)) {
        return Err("That batch is not in this project.".into());
    }
    conn.execute(
        "UPDATE batches SET current = (id IS ?2) WHERE project_id = ?1",
        params![project, batch],
    )
    .map_err(sql)?;
    Ok(())
}

/// `pit commit`: put every prompt of the batch that is in no commit yet under
/// one message, as `git commit` does with a branch's changes. None is main.
/// It is pit's own commit: nothing is committed in git.
pub fn commit(project: &str, batch: Option<&str>, message: &str) -> Result<Value, String> {
    project_name(project)?;
    commit_in(&crate::db::open()?, project, batch, message)
}

fn commit_in(
    conn: &Connection,
    project: &str,
    batch: Option<&str>,
    message: &str,
) -> Result<Value, String> {
    let message = message.trim();
    if message.is_empty() {
        return Err("A commit needs a message.".into());
    }
    if batch.is_some_and(|id| !in_project(conn, project, id)) {
        return Err("That batch is not in this project.".into());
    }
    let id = crate::identity::new_uid();
    together(conn, |conn| {
        // the row first: a prompt never names a commit that is not there
        conn.execute(
            "INSERT INTO pit_commits(id, project_id, batch_id, message, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, project, batch, message, crate::store::now_ms() as i64],
        )
        .map_err(sql)?;
        let prompts = conn
            .execute(
                "UPDATE prompts SET pit_commit = ?1
                 WHERE project_id = ?2 AND batch_id IS ?3 AND pit_commit IS NULL",
                params![id, project, batch],
            )
            .map_err(sql)?;
        if prompts == 0 {
            // returning the error leaves the row out with the rest
            return Err("Nothing to commit: every prompt of this batch is in a commit.".into());
        }
        Ok(json!({ "commit": id, "prompts": prompts }))
    })
}

/// What `pit commit` would take, for a model to write its message: the
/// batch's prompts in no commit yet, oldest first, and a diff of what they
/// changed, each file from before the first of them to after the last. None
/// is main. No prompts means there is nothing to commit. Of a long batch it
/// is the oldest prompts and the files they changed first.
pub fn commit_brief(project: &str, batch: Option<&str>) -> Result<(Vec<String>, String), String> {
    project_name(project)?;
    commit_brief_in(&crate::db::open()?, project, batch)
}

fn commit_brief_in(
    conn: &Connection,
    project: &str,
    batch: Option<&str>,
) -> Result<(Vec<String>, String), String> {
    const WAITING: &str = "p.project_id = ?1 AND p.batch_id IS ?2 AND p.pit_commit IS NULL";
    // Main holds every prompt never committed, which can be a project's whole
    // history, and the model is sent a few thousand characters of it. Read
    // that much: the oldest prompts, the start of each, the first files.
    const PROMPTS: usize = 500;
    const PROMPT_CHARS: usize = 4_000;
    const FILES: usize = 100;
    const DIFF_BYTES: usize = 80_000;
    let prompts: Vec<String> = conn
        .prepare(&format!(
            "SELECT substr(p.text, 1, {PROMPT_CHARS}) FROM prompts p
             WHERE {WAITING} ORDER BY p.at, p.id LIMIT {PROMPTS}"
        ))
        .and_then(|mut st| {
            st.query_map(params![project, batch], |r| r.get(0))?
                .collect()
        })
        .map_err(sql)?;

    // one entry per file, in the order first changed: its first before, its last after
    let mut files: Vec<(String, Option<String>, Option<String>)> = vec![];
    // by where the file is, not by the name shown: two repositories of a
    // project can end in the same folder name
    let mut at: HashMap<(String, String), usize> = HashMap::new();
    // Only what this device captured: a change copied from another device
    // has no text, and beside one made here would read as the whole file.
    let mut st = conn
        .prepare(&format!(
            "SELECT COALESCE(c.folder, ''), c.path, c.before, c.after
             FROM changes c JOIN prompts p ON p.id = c.prompt_id
             WHERE {WAITING} AND {OWN} AND c.reverted = 0 ORDER BY p.at, p.id, c.id"
        ))
        .map_err(sql)?;
    let rows = st
        .query_map(params![project, batch], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(sql)?;
    for (folder, path, before, after) in rows.flatten() {
        // never the text of a file that may hold a credential
        if crate::context::is_secret_path(&path) {
            continue;
        }
        let key = (folder, path);
        match at.get(&key) {
            Some(&i) => files[i].2 = after,
            None if files.len() < FILES => {
                // never a path of this machine: inside the repository, or the name alone
                let (folder, path) = &key;
                let name = crate::paths::relative_to(folder, path)
                    .unwrap_or_else(|| crate::identity::folder_name(path));
                let name = match crate::identity::folder_name(folder) {
                    repo if repo.is_empty() => name,
                    repo => format!("{repo}/{name}"),
                };
                at.insert(key, files.len());
                files.push((name, before, after));
            }
            None => {}
        }
    }
    let mut diff = String::new();
    for (name, before, after) in files.iter().filter(|(_, b, a)| b != a) {
        if diff.len() > DIFF_BYTES {
            break;
        }
        let lines = crate::pithub_sync::patch(before.as_deref(), after.as_deref());
        // only its line endings or last newline changed: nothing to show
        if lines.is_empty() {
            continue;
        }
        let old = match before {
            Some(_) => format!("a/{name}"),
            None => "/dev/null".into(),
        };
        let new = match after {
            Some(_) => format!("b/{name}"),
            None => "/dev/null".into(),
        };
        if !diff.is_empty() {
            diff.push('\n');
        }
        diff.push_str(&format!("--- {old}\n+++ {new}\n{lines}"));
    }
    Ok((prompts, diff))
}

/// Undo a commit: its prompts are in no commit again, in the batch they were
/// in, and can be moved or committed anew. Returns how many.
pub fn undo_commit(commit: &str) -> Result<usize, String> {
    undo_commit_in(&crate::db::open()?, commit)
}

fn undo_commit_in(conn: &Connection, commit: &str) -> Result<usize, String> {
    together(conn, |conn| {
        let gone = conn
            .execute("DELETE FROM pit_commits WHERE id = ?1", [commit])
            .map_err(sql)?;
        if gone == 0 {
            return Err("That commit is not on this device.".into());
        }
        conn.execute(
            "UPDATE prompts SET pit_commit = NULL WHERE pit_commit = ?1",
            [commit],
        )
        .map_err(sql)
    })
}

/// Move prompts of the project into one of its batches, or into main with
/// None. A prompt in a commit stays where it is. Returns how many moved.
pub fn move_to_batch(project: &str, ids: &[i64], batch: Option<&str>) -> Result<usize, String> {
    project_name(project)?;
    move_in(&crate::db::open()?, project, ids, batch)
}

fn move_in(
    conn: &Connection,
    project: &str,
    ids: &[i64],
    batch: Option<&str>,
) -> Result<usize, String> {
    if batch.is_some_and(|id| !in_project(conn, project, id)) {
        return Err("That batch is not in this project.".into());
    }
    if ids.is_empty() {
        return Ok(0);
    }
    conn.execute(
        &format!(
            "UPDATE prompts SET batch_id = ?1
             WHERE project_id = ?2 AND batch_id IS NOT ?1 AND pit_commit IS NULL
               AND id IN ({})",
            id_list(ids)
        ),
        params![batch, project],
    )
    .map_err(sql)
}

/// Delete a made batch. Its prompts go back to main with the commits they
/// are in, as a merged branch leaves its commits; nothing of them is lost.
/// Returns how many prompts went back.
pub fn delete(batch: &str) -> Result<usize, String> {
    delete_in(&crate::db::open()?, batch)
}

fn delete_in(conn: &Connection, batch: &str) -> Result<usize, String> {
    together(conn, |conn| {
        let back = conn
            .execute(
                "UPDATE prompts SET batch_id = NULL WHERE batch_id = ?1",
                [batch],
            )
            .map_err(sql)?;
        conn.execute(
            "UPDATE pit_commits SET batch_id = NULL WHERE batch_id = ?1",
            [batch],
        )
        .map_err(sql)?;
        let gone = conn
            .execute("DELETE FROM batches WHERE id = ?1", [batch])
            .map_err(sql)?;
        if gone == 0 {
            return Err("That batch is not on this device.".into());
        }
        Ok(back)
    })
}

/// `pit show`: one batch - main with None - with its commits, its newest
/// prompts, the files they changed and its usage per model.
pub fn show(project: &str, batch: Option<&str>) -> Result<Value, String> {
    let conn = crate::db::open()?;
    show_in(&conn, project, batch).ok_or("That batch is not on this device.".into())
}

fn show_in(conn: &Connection, project: &str, batch: Option<&str>) -> Option<Value> {
    let (mut v, filter, key) = match batch {
        Some(id) => (batch_value(conn, id)?, IN_BATCH, id),
        None => (main_value(conn, project), IN_MAIN, project),
    };
    v["commitList"] = json!(commit_rows(conn, project, batch));
    v["promptList"] = json!(prompt_rows(conn, filter, &[&key]));
    v["fileList"] = json!(file_rows(conn, filter, &[&key]));
    Some(v)
}

/// `pit push`: send the project to Pithub as it is now - its batches, its
/// prompts with the files and lines each one changed, and their usage. This
/// is the only thing that sends a project there. It sends the lines a prompt
/// changed, not the repository: that is `git push`, in each repository.
pub fn push(project: &str) -> Result<Value, String> {
    project_name(project)?;
    if !crate::pithub_sync::connected() {
        return Err("Connect OpenPrompt web in Settings → Connections, then push.".into());
    }
    let sent = crate::pithub_sync::sync(project)?;
    // A team project: its members get its GitHub repositories, as the team is now.
    if crate::pithub_sync::team_of(&crate::store::read_store(), project).is_some() {
        let _ = crate::pithub::teams();
    }
    let now = crate::store::now_ms() as i64;
    if let Ok(conn) = crate::db::open() {
        let _ = conn.execute(
            "UPDATE batches SET pushed_at = ?1 WHERE project_id = ?2",
            params![now, project],
        );
    }
    Ok(json!({ "sent": sent, "pushedAt": now }))
}

/// `pit pull`: copy the prompts the account's other devices pushed for the
/// project, with the files each changed and its usage, and make the batches
/// and commits OpenPrompt web holds, with their prompts, this device's too
/// (see `adopt`). Returns how many prompts were new.
pub fn fetch(project: &str) -> Result<Value, String> {
    project_name(project)?;
    let prompts = crate::pithub_sync::bring(project)?;
    Ok(json!({ "prompts": prompts }))
}

/// Move prompts this device captured to another project, with the files they
/// changed and the tokens they used. They land in its main. One in a commit
/// stays. Returns how many moved.
pub fn move_prompts(ids: &[i64], to: &str) -> Result<usize, String> {
    project_name(to)?;
    Ok(move_project_in(&crate::db::open()?, ids, to))
}

fn move_project_in(conn: &Connection, ids: &[i64], to: &str) -> usize {
    let mut moved = 0;
    for id in ids {
        // a prompt another device captured belongs to the project it came with
        let did = conn
            .execute(
                &format!(
                    "UPDATE prompts SET project_id = ?1, batch_id = NULL
                     WHERE id = ?2 AND project_id != ?1 AND pit_commit IS NULL AND {OWN}"
                ),
                params![to, id],
            )
            .unwrap_or(0);
        if did > 0 {
            let _ = conn.execute(
                "UPDATE changes SET project_id = ?1 WHERE prompt_id = ?2",
                params![to, id],
            );
            moved += 1;
        }
    }
    moved
}

/// The ids Pithub knows some prompts by, oldest first: `own(row)` for one
/// captured here, and the id it came with for one copied from another device.
/// `filter` is SQL on `p` with `?1`.
fn pithub_ids(
    conn: &Connection,
    filter: &str,
    key: &str,
    own: &dyn Fn(i64) -> String,
) -> Vec<String> {
    conn.prepare(&format!(
        "SELECT p.id, p.dedupe_id FROM prompts p WHERE {filter} ORDER BY p.at, p.id"
    ))
    .and_then(|mut st| {
        let rows = st.query_map([key], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()
    })
    .unwrap_or_default()
    .into_iter()
    .map(
        |(row, dedupe)| match dedupe.as_deref().and_then(|d| d.strip_prefix(IMPORTED)) {
            Some(theirs) => theirs.to_string(),
            None => own(row),
        },
    )
    .collect()
}

/// The project's made batches as Pithub holds them: (id, body). Main has no
/// part: on Pithub it is every prompt of the project in no batch.
pub fn parts(
    conn: &Connection,
    project: &str,
    uid: &str,
    own: &dyn Fn(i64) -> String,
) -> Vec<(String, Value)> {
    batch_ids(conn, project)
        .into_iter()
        .filter_map(|id| {
            let b = batch_value(conn, &id)?;
            let body = json!({
                "id": id,
                "projectId": uid,
                "title": b["title"],
                "createdAt": b["createdAt"],
                "promptIds": pithub_ids(conn, IN_BATCH, &id, own),
            });
            Some((id, body))
        })
        .collect()
}

/// The project's commits as Pithub holds them: (id, body), main's too -
/// `batchId` is null for those.
pub fn commit_parts(
    conn: &Connection,
    project: &str,
    uid: &str,
    own: &dyn Fn(i64) -> String,
) -> Vec<(String, Value)> {
    let rows: Vec<(String, Option<String>, String, i64)> = conn
        .prepare(
            "SELECT id, batch_id, message, created_at FROM pit_commits
             WHERE project_id = ?1 ORDER BY created_at, id",
        )
        .and_then(|mut st| {
            let rows = st.query_map([project], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
            rows.collect()
        })
        .unwrap_or_default();
    rows.into_iter()
        .map(|(id, batch, message, at)| {
            let body = json!({
                "id": id,
                "projectId": uid,
                "batchId": batch,
                "message": message,
                "at": at,
                "promptIds": pithub_ids(conn, IN_COMMIT, &id, own),
            });
            (id, body)
        })
        .collect()
}

/// Make the batches and commits OpenPrompt web holds for the project (`held`
/// and `commits`: a part's body each) on this device, and put their prompts
/// back in them. A prompt copied from another device is found by the id it
/// came with; one captured here is `<mine><row>` (`mine`: this device's
/// prefix), and it goes back only from main, as when its batch was deleted
/// here and pulled again. A batch already here keeps its name and its own
/// prompts.
pub fn adopt(conn: &Connection, project: &str, mine: &str, held: &[&Value], commits: &[&Value]) {
    // the row of a prompt captured here, from the id OpenPrompt web knows it by
    let own = |theirs: &str| {
        theirs
            .strip_prefix(mine)
            .and_then(|row| row.parse::<i64>().ok())
    };
    for b in held {
        let (Some(id), Some(title)) = (b["id"].as_str(), b["title"].as_str()) else {
            continue;
        };
        let _ = conn.execute(
            "INSERT OR IGNORE INTO batches(id, project_id, title, created_at, pushed_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                id,
                project,
                title,
                b["createdAt"].as_i64().unwrap_or(0),
                b["pushedAt"].as_i64(),
            ],
        );
        // The commits OpenPrompt web holds in this batch. A prompt in one of
        // them comes back with it. One committed in main since - moved there
        // and committed before this pull - stays in main with its commit, as
        // a move leaves a committed prompt where it is.
        let theirs_here = Value::Array(
            commits
                .iter()
                .filter(|c| c["batchId"].as_str() == Some(id))
                .filter_map(|c| c["id"].as_str())
                .map(Value::from)
                .collect(),
        )
        .to_string();
        for prompt in b["promptIds"].as_array().into_iter().flatten() {
            let Some(theirs) = prompt.as_str() else {
                continue;
            };
            let _ = conn.execute(
                &format!(
                    "UPDATE prompts SET batch_id = ?1
                     WHERE project_id = ?3 AND batch_id IS NULL
                       AND (pit_commit IS NULL
                            OR pit_commit IN (SELECT value FROM json_each(?5)))
                       AND (dedupe_id = ?2 OR (id = ?4 AND {OWN}))"
                ),
                params![
                    id,
                    format!("{IMPORTED}{theirs}"),
                    project,
                    own(theirs),
                    theirs_here
                ],
            );
        }
    }
    for c in commits {
        let (Some(id), Some(message)) = (c["id"].as_str(), c["message"].as_str()) else {
            continue;
        };
        // in its batch if that is here; otherwise in main
        let batch = c["batchId"].as_str();
        let _ = conn.execute(
            "INSERT OR IGNORE INTO pit_commits(id, project_id, batch_id, message, created_at)
             VALUES (?1, ?2, (SELECT id FROM batches WHERE id = ?3 AND project_id = ?2), ?4, ?5)",
            params![id, project, batch, message, c["at"].as_i64().unwrap_or(0)],
        );
        // one already here that went to main with its deleted batch goes back
        let _ = conn.execute(
            "UPDATE pit_commits SET batch_id = ?3
             WHERE id = ?1 AND project_id = ?2 AND batch_id IS NULL
               AND EXISTS(SELECT 1 FROM batches WHERE id = ?3 AND project_id = ?2)",
            params![id, project, batch],
        );
        for prompt in c["promptIds"].as_array().into_iter().flatten() {
            let Some(theirs) = prompt.as_str() else {
                continue;
            };
            // one captured here, undone since, only from the commit's batch
            let _ = conn.execute(
                &format!(
                    "UPDATE prompts SET pit_commit = ?1
                     WHERE project_id = ?3 AND pit_commit IS NULL
                       AND (dedupe_id = ?2 OR (id = ?4 AND {OWN}
                         AND batch_id IS (SELECT batch_id FROM pit_commits WHERE id = ?1)))"
                ),
                params![id, format!("{IMPORTED}{theirs}"), project, own(theirs)],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        conn
    }

    /// Capture a prompt as the scanner does, and give it one changed file.
    fn capture(conn: &Connection, project: &str, text: &str, at: u64) -> i64 {
        assert!(crate::db::insert(conn, project, text, "claude", at, None, None).unwrap());
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO changes(prompt_id, project_id, folder, path, before, after, added, removed)
             VALUES (?1, ?2, '/code/app', '/code/app/src/a.ts', 'one\n', 'two\n', 1, 1)",
            params![id, project],
        )
        .unwrap();
        id
    }

    fn counts(conn: &Connection, project: &str) -> Vec<(String, i64, bool)> {
        let v = status_in(conn, project, None);
        std::iter::once(&v["main"])
            .chain(v["batches"].as_array().unwrap())
            .map(|b| {
                (
                    b["title"].as_str().unwrap().to_string(),
                    b["prompts"].as_i64().unwrap(),
                    b["current"].as_bool().unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn a_new_prompt_joins_the_current_batch_and_main_holds_the_rest() {
        let conn = db();
        let first = capture(&conn, "p", "first", 1_000);
        assert_eq!(counts(&conn, "p"), [("main".to_string(), 1, true)]);

        // a batch made current takes what is captured from then on
        let made = create_in(&conn, "p", " Login ", &[], true).unwrap();
        let login = made["batch"].as_str().unwrap().to_string();
        capture(&conn, "p", "second", 10_000);
        assert_eq!(
            counts(&conn, "p"),
            [
                ("main".to_string(), 1, false),
                ("Login".to_string(), 1, true)
            ]
        );
        // and another project's prompt does not
        capture(&conn, "other", "elsewhere", 20_000);
        assert_eq!(counts(&conn, "p")[1].1, 1);

        // back on main; an earlier prompt can still be moved into the batch
        checkout_in(&conn, "p", None).unwrap();
        capture(&conn, "p", "third", 30_000);
        assert_eq!(move_in(&conn, "p", &[first], Some(&login)).unwrap(), 1);
        assert_eq!(
            counts(&conn, "p"),
            [
                ("main".to_string(), 1, true),
                ("Login".to_string(), 2, false)
            ]
        );

        // a name is taken once, main included, and a batch stays in its project
        assert!(create_in(&conn, "p", "login", &[], false).is_err());
        assert!(create_in(&conn, "p", "Main", &[], false).is_err());
        assert!(checkout_in(&conn, "other", Some(&login)).is_err());
        assert!(move_in(&conn, "other", &[first], Some(&login)).is_err());
    }

    #[test]
    fn a_batch_shows_its_prompts_files_and_usage_and_nothing_of_git() {
        let conn = db();
        let one = capture(&conn, "p", "first", 1_000);
        let two = capture(&conn, "p", "second", 10_000);
        conn.execute(
            "INSERT INTO prompt_usage(prompt_id, model, input, output) VALUES (?1, 'opus', 10, 5)",
            [one],
        )
        .unwrap();
        let made = create_in(&conn, "p", "Login", &[one, two], false).unwrap();
        let shown = show_in(&conn, "p", made["batch"].as_str()).unwrap();
        assert_eq!(shown["prompts"], 2);
        assert_eq!(shown["tokens"], 15);
        // both prompts changed the one file: listed once, inside its repository
        assert_eq!(
            shown["fileList"],
            json!([{ "repo": "app", "path": "src/a.ts", "added": 2, "removed": 2, "prompts": 2 }])
        );
        let text = shown.to_string();
        for word in ["branch", "sha", "ahead", "behind"] {
            assert!(!text.contains(word), "{word} in {text}");
        }
    }

    #[test]
    fn a_commit_brief_is_the_waiting_prompts_and_one_diff_per_file() {
        let conn = db();
        capture(&conn, "p", "first", 1_000);
        let second = capture(&conn, "p", "second", 2_000);
        // the second prompt changed the file again: the diff runs from first before to last after
        conn.execute(
            "UPDATE changes SET before = 'two\n', after = 'three\n' WHERE prompt_id = ?1",
            [second],
        )
        .unwrap();
        let (prompts, diff) = commit_brief_in(&conn, "p", None).unwrap();
        assert_eq!(prompts, ["first", "second"]);
        assert_eq!(
            diff.matches("--- a/app/src/a.ts\n+++ b/app/src/a.ts")
                .count(),
            1
        );
        assert!(diff.contains("-one") && diff.contains("+three") && !diff.contains("two"));

        // a committed prompt is not in the next brief
        commit_in(&conn, "p", None, "Both").unwrap();
        capture(&conn, "p", "third", 3_000);
        assert_eq!(commit_brief_in(&conn, "p", None).unwrap().0, ["third"]);
        commit_in(&conn, "p", None, "Third").unwrap();
        assert!(commit_brief_in(&conn, "p", None).unwrap().0.is_empty());
    }

    #[test]
    fn a_commit_brief_leaves_out_secrets_and_copied_changes_and_keeps_repositories_apart() {
        let conn = db();
        let one = capture(&conn, "p", "first", 1_000);
        // the same path in a second repository whose folder ends in the same name
        conn.execute(
            "INSERT INTO changes(prompt_id, project_id, folder, path, before, after)
             VALUES (?1, 'p', '/work/app', '/work/app/src/a.ts', 'red\n', 'blue\n'),
                    (?1, 'p', '/code/app', '/code/app/.env.local', 'KEY=old\n', 'KEY=new\n')",
            [one],
        )
        .unwrap();
        // a prompt another device captured: its change came without its text
        conn.execute(
            "INSERT INTO prompts(project_id, text, source, at, dedupe_id, sealed)
             VALUES ('p', '', 'claude', 500, 'pithub:aaaabbbb-7', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO changes(prompt_id, project_id, folder, path, before, after)
             VALUES (?1, 'p', '/code/app', '/code/app/src/a.ts', '', '')",
            [conn.last_insert_rowid()],
        )
        .unwrap();

        let (prompts, diff) = commit_brief_in(&conn, "p", None).unwrap();
        assert_eq!(prompts, ["", "first"]);
        // both repositories' files, each its own change
        assert_eq!(diff.matches("--- a/app/src/a.ts").count(), 2);
        assert!(diff.contains("-one\n+two") && diff.contains("-red\n+blue"));
        assert!(!diff.contains("KEY") && !diff.contains(".env"));
    }

    #[test]
    fn a_prompt_committed_in_main_since_stays_there_on_a_pull() {
        let conn = db();
        let one = capture(&conn, "p", "first", 1_000);
        let made = create_in(&conn, "p", "Login", &[one], false).unwrap();
        // what a push sent: the prompt in the batch, in no commit
        let held = parts(&conn, "p", "uid", &|row| format!("me-{row}"))[0]
            .1
            .clone();
        assert_eq!(held["id"], made["batch"]);
        // moved to main and committed there before the next pull
        assert_eq!(move_in(&conn, "p", &[one], None).unwrap(), 1);
        commit_in(&conn, "p", None, "In main").unwrap();
        adopt(&conn, "p", "me-", &[&held], &[]);
        assert_eq!(
            counts(&conn, "p"),
            [
                ("main".to_string(), 1, true),
                ("Login".to_string(), 0, false)
            ]
        );
        assert_eq!(show_in(&conn, "p", None).unwrap()["uncommitted"], json!(0));
    }

    #[test]
    fn a_commit_that_takes_nothing_leaves_no_row() {
        let conn = db();
        capture(&conn, "p", "first", 1_000);
        commit_in(&conn, "p", None, "All").unwrap();
        assert!(commit_in(&conn, "p", None, "Again").is_err());
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM pit_commits", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn a_batch_takes_commits_one_after_another_and_a_committed_prompt_stays() {
        let conn = db();
        let one = capture(&conn, "p", "first", 1_000);
        capture(&conn, "p", "second", 2_000);
        // main is a batch too: its two prompts under one message
        assert!(commit_in(&conn, "p", None, "  ").is_err());
        let first = commit_in(&conn, "p", None, " Set up ").unwrap();
        assert_eq!(first["prompts"], 2);
        // nothing new since: no empty commit is made
        assert!(commit_in(&conn, "p", None, "Again").is_err());
        capture(&conn, "p", "third", 3_000);
        assert_eq!(commit_in(&conn, "p", None, "More").unwrap()["prompts"], 1);

        let shown = show_in(&conn, "p", None).unwrap();
        assert_eq!(
            (shown["commits"].clone(), shown["uncommitted"].clone()),
            (json!(2), json!(0))
        );
        let list: Vec<(&str, i64)> = shown["commitList"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["message"].as_str().unwrap(),
                    c["prompts"].as_i64().unwrap(),
                )
            })
            .collect();
        assert_eq!(list, [("More", 1), ("Set up", 2)]);

        // a made batch has its own commits, and a committed prompt is not moved
        let made = create_in(&conn, "p", "Login", &[one], true).unwrap();
        assert_eq!(made["prompts"], 0);
        let login = made["batch"].as_str().unwrap().to_string();
        let four = capture(&conn, "p", "fourth", 4_000);
        commit_in(&conn, "p", Some(&login), "Form").unwrap();
        assert_eq!(move_in(&conn, "p", &[four], None).unwrap(), 0);
        assert_eq!(move_project_in(&conn, &[four], "other"), 0);
        assert!(commit_in(&conn, "other", Some(&login), "Theirs").is_err());

        // deleting the batch leaves its commit, in main
        delete_in(&conn, &login).unwrap();
        assert_eq!(show_in(&conn, "p", None).unwrap()["commits"], 3);

        // undone, its prompts are free again
        let id = first["commit"].as_str().unwrap();
        assert_eq!(undo_commit_in(&conn, id).unwrap(), 2);
        assert!(undo_commit_in(&conn, id).is_err());
        let shown = show_in(&conn, "p", None).unwrap();
        assert_eq!(
            (shown["commits"].clone(), shown["uncommitted"].clone()),
            (json!(2), json!(2))
        );
    }

    #[test]
    fn deleting_a_batch_puts_its_prompts_back_in_main() {
        let conn = db();
        let one = capture(&conn, "p", "first", 1_000);
        let made = create_in(&conn, "p", "Login", &[one], true).unwrap();
        let id = made["batch"].as_str().unwrap();
        assert_eq!(delete_in(&conn, id).unwrap(), 1);
        assert_eq!(counts(&conn, "p"), [("main".to_string(), 1, true)]);
        assert!(delete_in(&conn, id).is_err());
    }

    #[test]
    fn a_fetched_batch_holds_the_prompts_copied_with_it_and_is_pushed_under_their_ids() {
        let conn = db();
        // a prompt another device captured, copied here by a fetch
        conn.execute(
            "INSERT INTO prompts(project_id, text, source, at, dedupe_id, sealed)
             VALUES ('p', 'theirs', 'claude', 1000, 'pithub:aaaabbbb-7', 1)",
            [],
        )
        .unwrap();
        let mine = capture(&conn, "p", "mine", 10_000);
        let held = json!({
            "id": "b1", "title": "Login", "createdAt": 500, "pushedAt": 900,
            "promptIds": ["aaaabbbb-7", "aaaabbbb-8"],
        });
        let commit = json!({
            "id": "c1", "batchId": "b1", "message": "Form", "at": 600,
            "promptIds": ["aaaabbbb-7"],
        });
        adopt(&conn, "p", "me-", &[&held], &[&commit]);
        adopt(&conn, "p", "me-", &[&held], &[&commit]);
        assert_eq!(
            counts(&conn, "p"),
            [
                ("main".to_string(), 1, true),
                ("Login".to_string(), 1, false)
            ]
        );

        // pushed from here, the batch still names their prompt by their id
        move_in(&conn, "p", &[mine], Some("b1")).unwrap();
        let parts = parts(&conn, "p", "uid", &|row| format!("me-{row}"));
        assert_eq!(parts.len(), 1);
        assert_eq!(
            parts[0].1["promptIds"],
            json!(["aaaabbbb-7", format!("me-{mine}")])
        );
        assert!(parts[0].1.get("commits").is_none());

        // their commit came with it, in that batch, and goes back under their id
        let shown = show_in(&conn, "p", Some("b1")).unwrap();
        assert_eq!(
            (shown["commits"].clone(), shown["uncommitted"].clone()),
            (json!(1), json!(1))
        );
        let commits = commit_parts(&conn, "p", "uid", &|row| format!("me-{row}"));
        assert_eq!(commits.len(), 1);
        assert_eq!(
            commits[0].1,
            json!({
                "id": "c1", "projectId": "uid", "batchId": "b1", "message": "Form", "at": 600,
                "promptIds": ["aaaabbbb-7"],
            })
        );
    }

    #[test]
    fn a_batch_deleted_here_comes_back_from_a_pull_with_the_prompts_captured_here() {
        let conn = db();
        let one = capture(&conn, "p", "first", 1_000);
        let two = capture(&conn, "p", "second", 2_000);
        capture(&conn, "p", "third", 3_000); // stays in main
        let made = create_in(&conn, "p", "Phase1", &[one, two], false).unwrap();
        let id = made["batch"].as_str().unwrap().to_string();
        commit_in(&conn, "p", Some(&id), "Form").unwrap();
        // what a push sent
        let own = |row: i64| format!("me-{row}");
        let held = parts(&conn, "p", "uid", &own)[0].1.clone();
        let commit = commit_parts(&conn, "p", "uid", &own)[0].1.clone();

        delete_in(&conn, &id).unwrap();
        assert_eq!(counts(&conn, "p"), [("main".to_string(), 3, true)]);
        // a prompt of another device's id shape, or of no row, moves nothing
        let other = json!({ "id": "b2", "title": "Theirs", "createdAt": 1, "promptIds": ["aaaabbbb-1", "me-99"] });
        adopt(&conn, "p", "me-", &[&held, &other], &[&commit]);
        assert_eq!(
            counts(&conn, "p"),
            [
                ("main".to_string(), 1, true),
                ("Phase1".to_string(), 2, false),
                ("Theirs".to_string(), 0, false)
            ]
        );
        let shown = show_in(&conn, "p", Some(&id)).unwrap();
        assert_eq!(
            (shown["commits"].clone(), shown["uncommitted"].clone()),
            (json!(1), json!(0))
        );

        // a commit undone here is made again, from the batch it was in
        let c = commit["id"].as_str().unwrap();
        assert_eq!(undo_commit_in(&conn, c).unwrap(), 2);
        adopt(&conn, "p", "me-", &[&held], &[&commit]);
        let shown = show_in(&conn, "p", Some(&id)).unwrap();
        assert_eq!(shown["uncommitted"], json!(0));
    }
}

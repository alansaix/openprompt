//! Per-prompt file change tracking, keyed by workspace folder.
//!
//! The folder normally comes straight from the IDE transcript (Claude's `cwd`,
//! Cursor's project dir name — see capture/parse.rs); a project's manually set
//! path is the fallback. A `baseline` table holds the last-attributed content
//! of every text file per folder. [`scan`] diffs the folder against that
//! baseline, records differences in `changes` as the doing of the newest
//! prompt captured for that folder, and rolls the baseline forward.
//! [`revert_prompt`] writes each file's `before` content back — but only when
//! the file on disk still matches the recorded `after`, so later prompts'
//! edits to the same file are never clobbered.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::capture::parse::{Change, Edit};

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

// ponytail: text files under 512 KB only; snapshots live as full text in
// SQLite. Move to content-hash + blob dedupe if projects ever get huge.
const MAX_FILE_BYTES: u64 = 512 * 1024;
const SKIP_DIRS: [&str; 3] = ["node_modules", "target", "dist"];

/// Recursive walk of `root` → (relative path, content). Hidden entries,
/// SKIP_DIRS, binary (non-UTF-8) and oversized files are skipped.
fn list_files(root: &Path) -> Vec<(String, String)> {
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
            } else if ft.is_file() {
                if e.metadata().map(|m| m.len()).unwrap_or(u64::MAX) > MAX_FILE_BYTES {
                    continue;
                }
                let Ok(bytes) = std::fs::read(&p) else {
                    continue;
                };
                let Ok(text) = String::from_utf8(bytes) else {
                    continue; // binary
                };
                let rel = p
                    .strip_prefix(root)
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, text));
            }
        }
    }
    out
}

/// Diff `folder` against its baseline, attribute differences to the newest
/// prompt captured for that folder, and roll the baseline forward. The first
/// scan (empty baseline) only seeds; edits made while no prompt exists yet
/// are absorbed silently. Returns how many file changes were recorded.
pub fn scan(conn: &Connection, folder: &str) -> Result<usize, String> {
    let root = Path::new(folder);
    if !root.is_dir() {
        return Err(format!("Folder not found: {folder}"));
    }
    let current = list_files(root);
    let mut baseline: HashMap<String, String> = conn
        .prepare("SELECT path, content FROM baseline WHERE folder = ?1")
        .map_err(err)?
        .query_map([folder], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(err)?
        .filter_map(Result::ok)
        .collect();
    let latest = latest_prompt(conn, folder)?;
    // ponytail: an empty baseline means "never scanned" — a tracked folder
    // that was genuinely empty at seed time misattributes nothing, it just
    // skips attribution once more.
    let attribute = !baseline.is_empty() && latest.is_some();

    let mut n = 0;
    conn.execute_batch("BEGIN").map_err(err)?;
    let done = (|| -> Result<(), String> {
        for (path, content) in &current {
            let before = baseline.remove(path);
            if before.as_deref() == Some(content.as_str()) {
                continue;
            }
            if attribute {
                record(
                    conn,
                    latest.unwrap(),
                    folder,
                    path,
                    before.as_deref(),
                    Some(content),
                )?;
                n += 1;
            }
            conn.execute(
                "INSERT OR REPLACE INTO baseline(folder, path, content) VALUES (?1, ?2, ?3)",
                params![folder, path, content],
            )
            .map_err(err)?;
        }
        // whatever is left in the baseline no longer exists on disk = deleted
        for (path, before) in baseline {
            // …unless the walk simply never returns it: transcript-reported
            // edits (record_edit) also track dotfiles and skipped dirs, and
            // those must not be reported as deletions here
            if root.join(&path).exists() {
                continue;
            }
            if attribute {
                record(conn, latest.unwrap(), folder, &path, Some(&before), None)?;
                n += 1;
            }
            conn.execute(
                "DELETE FROM baseline WHERE folder = ?1 AND path = ?2",
                params![folder, path],
            )
            .map_err(err)?;
        }
        Ok(())
    })();
    match done {
        Ok(()) => conn.execute_batch("COMMIT").map_err(err)?,
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            return Err(e);
        }
    }
    Ok(n)
}

/// Newest prompt captured for a workspace folder — the one edits are
/// attributed to.
// ponytail: two agents running in the same folder at once both land on the
// newest prompt. Key on the transcript's session id if that ever matters.
fn latest_prompt(conn: &Connection, folder: &str) -> Result<Option<i64>, String> {
    conn.query_row(
        "SELECT id FROM prompts WHERE folder = ?1 ORDER BY at DESC, id DESC LIMIT 1",
        [folder],
        |r| r.get(0),
    )
    .optional()
    .map_err(err)
}

/// Workspace folder containing `abs_path`, chosen from the folders prompts
/// have actually been captured for (longest match wins, for nested projects).
/// Antigravity names the edited file but never its workspace, so this is how
/// its edits find a home.
pub fn folder_for_path(store: &Value, abs_path: &str) -> Option<String> {
    // The watched folders are the projects' own, not whatever a prompt happened
    // to be captured under — an edit in a folder no project watches belongs to
    // nobody, exactly like the prompt that caused it. Takes the store rather
    // than reading it so this stays a pure function of (config, path).
    crate::store::all_watched_folders(store)
        .into_iter()
        .map(|(f, _)| f)
        .filter(|f| Path::new(abs_path).starts_with(f))
        .max_by_key(String::len)
}


/// The prompt an edit belongs to: the folder's newest located prompt, unless a
/// *newer* unlocated prompt of the same IDE is waiting — then that one wins and
/// gets the folder written onto it.
///
/// Antigravity never names its workspace, so **every** one of its prompts is
/// stored unlocated and only an edit can place it. Locating just the first one
/// is not enough: after that the folder has a prompt, and every later edit
/// would pile onto it while prompts 2..n stay unlocated and show no changes.
///
/// Same-source is what makes this safe: an IDE that does report its workspace
/// (Claude's `cwd` moves with `cd`, and lands on folders that have no prompts
/// of their own) must never hand its edits to another IDE's prompt.
// ponytail: ten minutes, and still a guess if two windows of the *same* IDE
// run against different repos at once. Key on the transcript file instead if
// that shows up.
fn prompt_for_edit(
    conn: &Connection,
    folder: &str,
    project_id: &str,
    source: &str,
) -> Result<Option<i64>, String> {
    let located: Option<(i64, i64)> = conn
        .query_row(
            "SELECT id, at FROM prompts WHERE folder = ?1 ORDER BY at DESC, id DESC LIMIT 1",
            [folder],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(err)?;
    let cutoff = crate::store::now_ms().saturating_sub(10 * 60 * 1000);
    let unlocated: Option<(i64, i64)> = conn
        .query_row(
            "SELECT id, at FROM prompts WHERE folder IS NULL AND source = ?1 AND at >= ?2
             ORDER BY at DESC, id DESC LIMIT 1",
            params![source, cutoff],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(err)?;
    // an unlocated prompt only wins if it is strictly newer, so an edit that
    // trails the prompt it belongs to never jumps to an older one
    let take_unlocated = match (&located, &unlocated) {
        (Some((lid, lat)), Some((uid, uat))) => (*uat, *uid) > (*lat, *lid),
        (None, Some(_)) => true,
        _ => false,
    };
    if take_unlocated {
        let id = unlocated.unwrap().0;
        // Locating the folder is also what assigns the project: the prompt was
        // parked unassigned precisely because its workspace was unknown.
        conn.execute(
            "UPDATE prompts SET folder = ?1, project_id = ?2 WHERE id = ?3",
            params![folder, project_id, id],
        )
        .map_err(err)?;
        return Ok(Some(id));
    }
    Ok(located.map(|(id, _)| id))
}

/// Re-home recent unassigned prompts of `source` into `folder` once something
/// proved the workspace — the no-edit analogue of [`prompt_for_edit`]'s
/// adoption, for conversational sessions that never touch a file (Antigravity
/// quoting a workspace path in a tool step is proof enough). Returns how many
/// prompts moved.
pub fn adopt_unassigned(
    conn: &Connection,
    folder: &str,
    project_id: &str,
    source: &str,
) -> Result<usize, String> {
    let cutoff = crate::store::now_ms().saturating_sub(10 * 60 * 1000);
    conn.execute(
        "UPDATE prompts SET folder = ?1, project_id = ?2
         WHERE project_id = ?3 AND source = ?4 AND at >= ?5",
        params![
            folder,
            project_id,
            crate::store::UNASSIGNED,
            source,
            cutoff
        ],
    )
    .map_err(err)
}

/// Record one edit the agent reported in its own transcript (capture/parse.rs
/// `extract_edits`) against the folder's newest prompt, and roll the baseline
/// forward so [`scan`] doesn't attribute the same edit a second time — to a
/// later prompt. This is the reliable path: it fires per tool call, so edits
/// can't be lost by the app being closed or coalesced into the wrong prompt.
pub fn record_edit(
    conn: &Connection,
    folder: &str,
    project_id: &str,
    source: &str,
    edit: &Edit,
) -> Result<(), String> {
    let Ok(rel) = Path::new(&edit.path).strip_prefix(folder) else {
        return Ok(()); // agent touched a file outside the workspace
    };
    let rel = rel.to_string_lossy().replace('\\', "/");
    // The baseline is the last attributed state, and it must be read *before
    // seeding*: seeding snapshots the file as it is now — already edited — so
    // reading after would hide the transcript's own record of the prior
    // content and lose every first edit in a fresh folder.
    let base: Option<String> = conn
        .query_row(
            "SELECT content FROM baseline WHERE folder = ?1 AND path = ?2",
            params![folder, &rel],
            |r| r.get(0),
        )
        .optional()
        .map_err(err)?
        .or_else(|| edit.before.clone());
    // an unseeded folder would make the next scan call every *other* file new
    let seeded: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM baseline WHERE folder = ?1)",
            [folder],
            |r| r.get(0),
        )
        .map_err(err)?;
    if !seeded {
        scan(conn, folder)?;
    }
    let Some(prompt_id) = prompt_for_edit(conn, folder, project_id, source)? else {
        return Ok(()); // no prompt to attribute this to
    };
    let (before, after) = match &edit.change {
        Change::Write(content) => (base, Some(content.clone())),
        Change::Delete => (
            base.or_else(|| std::fs::read_to_string(&edit.path).ok()),
            None,
        ),
        // no record of the prior content: with a baseline this is an ordinary
        // edit, without one we must not guess — a null `before` would read as
        // "created" and revert would delete a file that already existed
        Change::Touch => match (base, std::fs::read_to_string(&edit.path)) {
            (Some(b), Ok(disk)) => (Some(b), Some(disk)),
            _ => return Ok(()),
        },
        Change::Replace { old, new, all } => match base {
            Some(b) => {
                let after = if *all {
                    b.replace(old, new)
                } else {
                    b.replacen(old, new, 1)
                };
                (Some(b), Some(after))
            }
            // Cursor reports only the substitution: recover the pre-edit
            // content by undoing it on what is now on disk
            None => {
                let disk = std::fs::read_to_string(&edit.path).map_err(err)?;
                let before = disk.replacen(new, old, 1);
                (Some(before), Some(disk))
            }
        },
    };
    // Nothing to show: a delete we have no content for, or a file first seen
    // *after* the edit — a fresh folder is seeded from disk, so the very first
    // reported edit in one has no prior content to compare against.
    if before == after {
        return Ok(());
    }
    record(
        conn,
        prompt_id,
        folder,
        &rel,
        before.as_deref(),
        after.as_deref(),
    )?;
    match &after {
        Some(a) => conn.execute(
            "INSERT OR REPLACE INTO baseline(folder, path, content) VALUES (?1, ?2, ?3)",
            params![folder, rel, a],
        ),
        None => conn.execute(
            "DELETE FROM baseline WHERE folder = ?1 AND path = ?2",
            params![folder, rel],
        ),
    }
    .map_err(err)?;
    Ok(())
}

/// One change row per (prompt, file): a file edited again while the same
/// prompt is still newest extends the existing row's `after` instead of
/// stacking rows. If that lands the file back on its original content the
/// row dissolves — no no-op diffs in the UI.
fn record(
    conn: &Connection,
    prompt_id: i64,
    folder: &str,
    path: &str,
    before: Option<&str>,
    after: Option<&str>,
) -> Result<(), String> {
    let existing: Option<i64> = conn
        .query_row(
            "SELECT id FROM changes WHERE prompt_id = ?1 AND path = ?2 AND reverted = 0",
            params![prompt_id, path],
            |r| r.get(0),
        )
        .optional()
        .map_err(err)?;
    match existing {
        Some(id) => {
            conn.execute(
                "UPDATE changes SET after = ?1 WHERE id = ?2",
                params![after, id],
            )
            .map_err(err)?;
            conn.execute(
                "DELETE FROM changes WHERE id = ?1 AND before IS after",
                [id],
            )
            .map_err(err)?;
        }
        None => {
            conn.execute(
                "INSERT INTO changes(prompt_id, project_id, folder, path, before, after)
                 VALUES (?1, (SELECT project_id FROM prompts WHERE id = ?1), ?2, ?3, ?4, ?5)",
                params![prompt_id, folder, path, before, after],
            )
            .map_err(err)?;
        }
    }
    Ok(())
}

/// All change rows of one prompt, for the diff view. `before` null = file
/// created, `after` null = file deleted.
pub fn changes_for_prompt(conn: &Connection, prompt_id: i64) -> Vec<Value> {
    conn.prepare(
        "SELECT id, path, before, after, reverted, folder FROM changes
         WHERE prompt_id = ?1 ORDER BY path",
    )
    .and_then(|mut st| {
        let rows = st.query_map([prompt_id], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?.to_string(),
                "path": r.get::<_, String>(1)?,
                "before": r.get::<_, Option<String>>(2)?,
                "after": r.get::<_, Option<String>>(3)?,
                "reverted": r.get::<_, i64>(4)? != 0,
                "folder": r.get::<_, Option<String>>(5)?,
            }))
        })?;
        rows.collect()
    })
    .unwrap_or_default()
}

type ChangeRow = (i64, String, Option<String>, Option<String>);

/// Undo one prompt's changes in `folder`. A file is restored to its `before`
/// state only when the disk content still equals the recorded `after`; files
/// touched since (e.g. by a later prompt) are reported in `skipped` and left
/// alone.
pub fn revert_prompt(conn: &Connection, folder: &str, prompt_id: i64) -> Result<Value, String> {
    let rows: Vec<ChangeRow> = conn
        .prepare(
            "SELECT id, path, before, after FROM changes
             WHERE prompt_id = ?1 AND reverted = 0",
        )
        .map_err(err)?
        .query_map([prompt_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .map_err(err)?
        .filter_map(Result::ok)
        .collect();
    revert_rows(conn, folder, rows)
}

/// Undo a single recorded file change — the per-file discard in the diff
/// view. Same disk-must-still-match guard as [`revert_prompt`].
pub fn revert_change(conn: &Connection, folder: &str, change_id: i64) -> Result<Value, String> {
    let rows: Vec<ChangeRow> = conn
        .prepare(
            "SELECT id, path, before, after FROM changes
             WHERE id = ?1 AND reverted = 0",
        )
        .map_err(err)?
        .query_map([change_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .map_err(err)?
        .filter_map(Result::ok)
        .collect();
    if rows.is_empty() {
        return Err("Change not found or already reverted".into());
    }
    revert_rows(conn, folder, rows)
}

/// The shared restore loop: write each row's `before` back (or delete a
/// created file), roll the baseline with it, and mark the row reverted.
fn revert_rows(conn: &Connection, folder: &str, rows: Vec<ChangeRow>) -> Result<Value, String> {
    let root = Path::new(folder);
    let mut reverted = vec![];
    let mut skipped = vec![];
    for (id, path, before, after) in rows {
        if path.contains("..") {
            skipped.push(path); // paths come from our own walk; ".." means a tampered DB
            continue;
        }
        let file = root.join(&path);
        if std::fs::read_to_string(&file).ok() != after {
            skipped.push(path); // touched since this prompt — leave it be
            continue;
        }
        match &before {
            Some(text) => {
                if let Some(dir) = file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                std::fs::write(&file, text).map_err(err)?;
                conn.execute(
                    "INSERT OR REPLACE INTO baseline(folder, path, content) VALUES (?1, ?2, ?3)",
                    params![folder, path, text],
                )
                .map_err(err)?;
            }
            None => {
                let _ = std::fs::remove_file(&file);
                conn.execute(
                    "DELETE FROM baseline WHERE folder = ?1 AND path = ?2",
                    params![folder, path],
                )
                .map_err(err)?;
            }
        }
        conn.execute("UPDATE changes SET reverted = 1 WHERE id = ?1", [id])
            .map_err(err)?;
        reverted.push(path);
    }
    Ok(json!({ "reverted": reverted, "skipped": skipped }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `name` keeps concurrently running tests out of each other's tree.
    fn setup(name: &str) -> (Connection, std::path::PathBuf) {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let dir = std::env::temp_dir().join(format!("track-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (conn, dir)
    }

    /// A chat-only session never edits a file, so nothing used to re-home its
    /// unassigned prompts before the purge swept them. Once something proves
    /// the workspace, adoption moves the recent unassigned prompts of that
    /// source — and only that source — into the project.
    #[test]
    fn proven_workspace_adopts_chat_only_prompts() {
        let (conn, dir) = setup("adopt-chat");
        let folder = dir.to_string_lossy().into_owned();
        let now = crate::store::now_ms();
        let ins = |text: &str, source: &str, at: u64| {
            crate::db::insert(&conn, crate::store::UNASSIGNED, text, source, at, None, None)
                .unwrap();
        };
        ins("alive check", "antigravity", now);
        ins("second ask", "antigravity", now - 1000);
        ins("someone else's", "cursor", now); // other source stays put
        ins("stale", "antigravity", now - 20 * 60 * 1000); // outside the window

        let n = adopt_unassigned(&conn, &folder, "p1", "antigravity").unwrap();
        assert_eq!(n, 2, "both recent antigravity prompts move");
        let texts: Vec<String> = crate::db::recent_prompts(&conn, "p1", 10)
            .iter()
            .map(|p| p["text"].as_str().unwrap().to_string())
            .collect();
        assert!(texts.contains(&"alive check".to_string()));
        assert!(texts.contains(&"second ask".to_string()));
        assert!(!texts.contains(&"someone else's".to_string()));
        assert!(!texts.contains(&"stale".to_string()));
        // idempotent: nothing left to adopt on the next mention
        assert_eq!(adopt_unassigned(&conn, &folder, "p1", "antigravity").unwrap(), 0);
    }

    /// Transcript-reported edits attribute per tool call, and the disk scan
    /// must not then blame the same edit on a later prompt.
    #[test]
    fn transcript_edit_attribution() {
        let (conn, dir) = setup("transcript");
        let folder = dir.to_string_lossy().into_owned();
        let ins = |text: &str, at: u64| {
            crate::db::insert(&conn, "p1", text, "claude", at, None, Some(&folder)).unwrap()
        };
        std::fs::write(dir.join("a.md"), "one").unwrap();
        scan(&conn, &folder).unwrap(); // seed

        let at = |p: &std::path::Path| p.to_string_lossy().into_owned();
        let edit = |p: String, before: Option<&str>, change| Edit {
            path: p,
            before: before.map(str::to_string),
            change,
        };

        ins("rewrite a.md", 1);
        std::fs::write(dir.join("a.md"), "two").unwrap();
        let e = edit(
            at(&dir.join("a.md")),
            Some("one"),
            Change::Replace {
                old: "one".into(),
                new: "two".into(),
                all: false,
            },
        );
        record_edit(&conn, &folder, "p1", "claude", &e).unwrap();
        // created file, reported before it is ever scanned
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/b.md"), "new").unwrap();
        let e = edit(at(&dir.join("sub/b.md")), None, Change::Write("new".into()));
        record_edit(&conn, &folder, "p1", "claude", &e).unwrap();
        // Cursor reports no pre-edit content: recovered from disk. The file is
        // a dotfile, which the disk scan never sees at all.
        std::fs::write(dir.join(".env"), "KEY=new").unwrap();
        let e = edit(
            at(&dir.join(".env")),
            None,
            Change::Replace {
                old: "KEY=old".into(),
                new: "KEY=new".into(),
                all: false,
            },
        );
        record_edit(&conn, &folder, "p1", "claude", &e).unwrap();
        // node_modules is a scan blind spot, so only this path tracks it
        std::fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
        std::fs::write(dir.join("node_modules/pkg/x.js"), "patched").unwrap();
        let nm = at(&dir.join("node_modules/pkg/x.js"));
        let e = edit(nm.clone(), Some("orig"), Change::Write("patched".into()));
        record_edit(&conn, &folder, "p1", "claude", &e).unwrap();
        // a Touch with no recorded prior content is dropped, not guessed —
        // this file has a baseline now, an unknown one would be skipped
        std::fs::write(&nm, "patched twice").unwrap();
        record_edit(&conn, &folder, "p1", "claude", &edit(nm, None, Change::Touch)).unwrap();
        let unknown = at(&dir.join("node_modules/pkg/unseen.js"));
        std::fs::write(&unknown, "x").unwrap();
        record_edit(
            &conn,
            &folder,
            "p1",
            "claude",
            &edit(unknown, None, Change::Touch),
        )
        .unwrap();
        // and the folder is found from the file path alone — against the
        // project's watched folders, not against whatever prompts exist
        let store = json!({ "projects": [{ "id": "p1", "folders": [&folder] }] });
        assert_eq!(
            folder_for_path(&store, &at(&dir.join("a.md"))).as_deref(),
            Some(folder.as_str())
        );
        assert_eq!(folder_for_path(&store, "/elsewhere/c.md"), None);

        // a file outside the workspace is ignored
        let e = edit("/elsewhere/c.md".into(), Some("x"), Change::Delete);
        record_edit(&conn, &folder, "p1", "claude", &e).unwrap();

        let id1 = crate::db::recent_prompts(&conn, "p1", 10)[0]["id"]
            .as_str()
            .unwrap()
            .parse::<i64>()
            .unwrap();
        let c = changes_for_prompt(&conn, id1);
        assert_eq!(c.len(), 4);
        assert_eq!(c[0]["path"], ".env");
        assert_eq!(c[0]["before"], "KEY=old");
        assert_eq!(c[0]["after"], "KEY=new");
        assert_eq!(c[1]["path"], "a.md");
        assert_eq!(c[1]["before"], "one");
        assert_eq!(c[1]["after"], "two");
        assert_eq!(c[2]["path"], "node_modules/pkg/x.js");
        assert_eq!(c[2]["before"], "orig");
        assert_eq!(c[2]["after"], "patched twice"); // Touch extended the row
        assert_eq!(c[3]["path"], "sub/b.md");
        assert_eq!(c[3]["before"], Value::Null);

        // baseline was rolled forward → a later prompt inherits nothing
        ins("next prompt", 2);
        assert_eq!(scan(&conn, &folder).unwrap(), 0);
        // and the recorded before/after still reverts
        let r = revert_prompt(&conn, &folder, id1).unwrap();
        assert!(r["skipped"].as_array().unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), "one");
        assert_eq!(
            std::fs::read_to_string(dir.join(".env")).unwrap(),
            "KEY=old"
        );
        assert!(!dir.join("sub/b.md").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Antigravity names neither the workspace nor a `cwd`, so its prompts land
    /// unassigned; the first reported edit reveals the folder, and the folder
    /// decides the project.
    #[test]
    fn unlocated_prompt_adopts_folder() {
        let (conn, dir) = setup("adopt");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("a.md"), "one").unwrap();
        // parked unassigned: neither folder nor project known at capture time
        crate::db::insert(
            &conn,
            crate::store::UNASSIGNED,
            "rename the thing",
            "antigravity",
            crate::store::now_ms(),
            None,
            None,
        )
        .unwrap();

        let abs = dir.join("a.md").to_string_lossy().into_owned();
        let store = json!({ "projects": [{ "id": "p1", "folders": [&folder] }] });
        assert_eq!(
            folder_for_path(&store, &abs).as_deref(),
            Some(folder.as_str())
        );
        // a file under no project's folder resolves to nothing at all
        assert_eq!(folder_for_path(&store, "/elsewhere/x.md"), None);
        let touch = |p: &str| Edit {
            path: p.to_string(),
            before: None,
            change: Change::Touch,
        };

        // First edit in a never-seen folder: seeding reads disk *after* the
        // write, so there is no prior content — no phantom diff is recorded,
        // but the prompt is located.
        std::fs::write(&abs, "two").unwrap();
        record_edit(&conn, &folder, "p1", "antigravity", &touch(&abs)).unwrap();
        let p = &crate::db::recent_prompts(&conn, "p1", 5)[0];
        assert_eq!(p["changes"], 0);
        let id = p["id"].as_str().unwrap().parse::<i64>().unwrap();
        assert_eq!(latest_prompt(&conn, &folder).unwrap(), Some(id));

        // now that the folder is tracked, edits attribute normally
        std::fs::write(&abs, "three").unwrap();
        record_edit(&conn, &folder, "p1", "antigravity", &touch(&abs)).unwrap();
        let c = changes_for_prompt(&conn, id);
        assert_eq!(c[0]["path"], "a.md");
        assert_eq!(c[0]["before"], "two");
        assert_eq!(c[0]["after"], "three");
        assert_eq!(crate::db::recent_prompts(&conn, "p1", 5)[0]["changes"], 1);

        // The folder now has a prompt, but the *next* Antigravity prompt is
        // still unlocated — its edits must go to it, not pile onto the first.
        crate::db::insert(
            &conn,
            "p1",
            "and again",
            "antigravity",
            crate::store::now_ms() + 1,
            None,
            None,
        )
        .unwrap();
        std::fs::write(&abs, "four").unwrap();
        record_edit(&conn, &folder, "p1", "antigravity", &touch(&abs)).unwrap();
        let all = crate::db::recent_prompts(&conn, "p1", 5); // oldest-first
        let p2 = all.last().unwrap();
        assert_eq!(p2["text"], "and again");
        assert_eq!(p2["changes"], 1);
        let id2 = p2["id"].as_str().unwrap().parse::<i64>().unwrap();
        assert_eq!(changes_for_prompt(&conn, id2)[0]["before"], "three");
        assert_eq!(changes_for_prompt(&conn, id).len(), 1); // first prompt untouched

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One IDE's edits must never claim another IDE's unlocated prompt.
    /// Claude's `cwd` moves with `cd`, so it regularly reports edits against
    /// folders that have no prompts of their own — that is how an Antigravity
    /// prompt ended up owning a Claude session's edits.
    #[test]
    fn foreign_source_cannot_adopt_prompt() {
        let (conn, dir) = setup("foreign");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("a.md"), "one").unwrap();
        crate::db::insert(
            &conn,
            "p1",
            "antigravity prompt, no folder",
            "antigravity",
            crate::store::now_ms(),
            None,
            None,
        )
        .unwrap();

        let abs = dir.join("a.md").to_string_lossy().into_owned();
        std::fs::write(&abs, "two").unwrap();
        record_edit(
            &conn,
            &folder,
            "p1",
            "claude",
            &Edit {
                path: abs,
                before: Some("one".into()),
                change: Change::Touch,
            },
        )
        .unwrap();
        assert_eq!(latest_prompt(&conn, &folder).unwrap(), None); // not adopted
        assert_eq!(crate::db::recent_prompts(&conn, "p1", 5)[0]["changes"], 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Per-file discard: one file of a prompt reverts alone, the prompt's
    /// other files stay, and the whole-prompt revert then skips the row that
    /// was already discarded.
    #[test]
    fn single_change_reverts_alone() {
        let (conn, dir) = setup("one-file");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("a.md"), "a1").unwrap();
        std::fs::write(dir.join("b.md"), "b1").unwrap();
        scan(&conn, &folder).unwrap(); // seed
        crate::db::insert(&conn, "p1", "edit both", "cursor", 1, None, Some(&folder)).unwrap();
        std::fs::write(dir.join("a.md"), "a2").unwrap();
        std::fs::write(dir.join("b.md"), "b2").unwrap();
        assert_eq!(scan(&conn, &folder).unwrap(), 2);

        let id = crate::db::recent_prompts(&conn, "p1", 1)[0]["id"]
            .as_str()
            .unwrap()
            .parse::<i64>()
            .unwrap();
        let changes = changes_for_prompt(&conn, id);
        let a_row: i64 = changes[0]["id"].as_str().unwrap().parse().unwrap();
        assert_eq!(changes[0]["path"], "a.md");

        let r = revert_change(&conn, &folder, a_row).unwrap();
        assert_eq!(r["reverted"].as_array().unwrap().len(), 1);
        assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), "a1");
        assert_eq!(std::fs::read_to_string(dir.join("b.md")).unwrap(), "b2");

        // already reverted: a second discard of the same row refuses
        assert!(revert_change(&conn, &folder, a_row).is_err());
        // revert-all only touches what's left (b.md)
        let r = revert_prompt(&conn, &folder, id).unwrap();
        assert_eq!(r["reverted"].as_array().unwrap(), &vec![json!("b.md")]);
        assert_eq!(std::fs::read_to_string(dir.join("b.md")).unwrap(), "b1");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The goal scenario: three prompts each edit one file; every prompt shows
    /// its own diff and any single one reverts without touching the others.
    #[test]
    fn scan_attribute_revert() {
        let (conn, dir) = setup("scan");
        let folder = dir.to_string_lossy().into_owned();
        let ins = |text: &str, at: u64| {
            crate::db::insert(&conn, "p1", text, "cursor", at, None, Some(&folder)).unwrap()
        };
        for i in 1..=3 {
            std::fs::write(dir.join(format!("file0{i}.md")), format!("file 0{i}")).unwrap();
        }
        // seed baseline (no prompts yet → nothing attributed)
        assert_eq!(scan(&conn, &folder).unwrap(), 0);

        // Prompt 1 edits file01, Prompt 2 edits file02 + creates a new file.
        // In the capture path, scan runs before each new prompt is inserted,
        // so pending edits land on the prompt that caused them.
        ins("change file01 to file 04", 1);
        std::fs::write(dir.join("file01.md"), "file 04").unwrap();
        assert_eq!(scan(&conn, &folder).unwrap(), 1);
        ins("change file02 to file 05", 2);
        std::fs::write(dir.join("file02.md"), "file 05").unwrap();
        std::fs::write(dir.join("extra.md"), "new file").unwrap();
        assert_eq!(scan(&conn, &folder).unwrap(), 2);

        let prompts = crate::db::recent_prompts(&conn, "p1", 10);
        let (id1, id2) = (
            prompts[0]["id"].as_str().unwrap().parse::<i64>().unwrap(),
            prompts[1]["id"].as_str().unwrap().parse::<i64>().unwrap(),
        );
        assert_eq!(prompts[0]["changes"], 1);
        assert_eq!(prompts[1]["changes"], 2);
        let c1 = changes_for_prompt(&conn, id1);
        assert_eq!(c1[0]["path"], "file01.md");
        assert_eq!(c1[0]["before"], "file 01");
        assert_eq!(c1[0]["after"], "file 04");
        assert_eq!(c1[0]["folder"], folder.as_str());
        let c2 = changes_for_prompt(&conn, id2);
        assert_eq!(c2[0]["before"], Value::Null); // extra.md was created

        // revert prompt 2 only: file02 + extra restored, file01 untouched
        let r = revert_prompt(&conn, &folder, id2).unwrap();
        assert_eq!(r["reverted"].as_array().unwrap().len(), 2);
        assert!(r["skipped"].as_array().unwrap().is_empty());
        assert_eq!(
            std::fs::read_to_string(dir.join("file02.md")).unwrap(),
            "file 02"
        );
        assert!(!dir.join("extra.md").exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("file01.md")).unwrap(),
            "file 04"
        );
        // reverting rolled the baseline back too → no phantom change next scan
        assert_eq!(scan(&conn, &folder).unwrap(), 0);

        // conflict: file01 edited again after prompt 1 → revert skips it
        std::fs::write(dir.join("file01.md"), "later edit").unwrap();
        let r = revert_prompt(&conn, &folder, id1).unwrap();
        assert_eq!(r["skipped"].as_array().unwrap().len(), 1);
        assert_eq!(
            std::fs::read_to_string(dir.join("file01.md")).unwrap(),
            "later edit"
        );

        // same-prompt coalescing: edit → edit-back dissolves the change row
        // (both edits land on prompt 2, the folder's newest)
        assert_eq!(scan(&conn, &folder).unwrap(), 1); // "later edit" attributed
        std::fs::write(dir.join("file01.md"), "file 04").unwrap();
        scan(&conn, &folder).unwrap();
        let c2 = changes_for_prompt(&conn, id2);
        assert!(c2
            .iter()
            .all(|c| c["reverted"] == true || c["path"] != "file01.md"));

        // file deletion is tracked and revertable
        std::fs::remove_file(dir.join("file03.md")).unwrap();
        assert_eq!(scan(&conn, &folder).unwrap(), 1);
        let c2 = changes_for_prompt(&conn, id2);
        let del = c2.iter().find(|c| c["path"] == "file03.md").unwrap();
        assert_eq!(del["after"], Value::Null);
        revert_prompt(&conn, &folder, id2).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("file03.md")).unwrap(),
            "file 03"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

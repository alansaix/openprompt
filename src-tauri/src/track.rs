//! Per-prompt file-change tracking against a per-folder baseline.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::capture::parse::{Change, Edit};

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

// ponytail: text files <512KB in SQLite; hash+blob if projects get huge.
const MAX_FILE_BYTES: u64 = 512 * 1024;
const SKIP_DIRS: [&str; 3] = ["node_modules", "target", "dist"];

/// Walk `root` → (relative path, content). Skips hidden, SKIP_DIRS, binary, oversized.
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

/// Diff `folder` against its baseline and attribute changes to the newest prompt.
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
    // ponytail: an empty baseline means "never scanned" - a genuinely empty folder
    // just skips attribution once more.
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
            // Transcript edits include dotfiles; don't treat those as deletions.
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

/// Newest open prompt for a workspace folder (edits attribute to it).
// ponytail: two agents in the same folder both land on the newest prompt.
fn latest_prompt(conn: &Connection, folder: &str) -> Result<Option<i64>, String> {
    conn.query_row(
        "SELECT id FROM prompts WHERE folder = ?1 AND COALESCE(sealed, 0) = 0
         ORDER BY at DESC, id DESC LIMIT 1",
        [folder],
        |r| r.get(0),
    )
    .optional()
    .map_err(err)
}

/// Stop attributing later folder scans to this prompt. Agent Mode calls this
/// after the turn's own scan, so the chat's file list stays that turn's edits.
pub fn seal_prompt(conn: &Connection, prompt_id: i64) -> Result<(), String> {
    conn.execute("UPDATE prompts SET sealed = 1 WHERE id = ?1", [prompt_id])
        .map_err(err)?;
    Ok(())
}

/// Watched folder containing `abs_path` (longest prefix).
pub fn folder_for_path(store: &Value, abs_path: &str) -> Option<String> {
    // Use the project's watched folders, not whatever prompts happened to list.
    crate::store::all_watched_folders(store)
        .into_iter()
        .map(|(f, _)| f)
        .filter(|f| Path::new(abs_path).starts_with(f))
        .max_by_key(String::len)
}

/// Prompt for an edit: newest located, else a recent unlocated of that source.
// ponytail: ten minutes, and still a guess if two windows of the same IDE
// run against different repos at once.
fn prompt_for_edit(
    conn: &Connection,
    folder: &str,
    project_id: &str,
    source: &str,
) -> Result<Option<i64>, String> {
    let located: Option<(i64, i64)> = conn
        .query_row(
            "SELECT id, at FROM prompts WHERE folder = ?1 AND COALESCE(sealed, 0) = 0
             ORDER BY at DESC, id DESC LIMIT 1",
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
    // Unlocated prompt only wins if it is strictly newer.
    let take_unlocated = match (&located, &unlocated) {
        (Some((lid, lat)), Some((uid, uat))) => (*uat, *uid) > (*lat, *lid),
        (None, Some(_)) => true,
        _ => false,
    };
    if take_unlocated {
        let id = unlocated.unwrap().0;
        // Locating the folder also assigns the project.
        conn.execute(
            "UPDATE prompts SET folder = ?1, project_id = ?2 WHERE id = ?3",
            params![folder, project_id, id],
        )
        .map_err(err)?;
        return Ok(Some(id));
    }
    Ok(located.map(|(id, _)| id))
}

/// Re-home recent unassigned prompts of `source` into `folder`.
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
        params![folder, project_id, crate::store::UNASSIGNED, source, cutoff],
    )
    .map_err(err)
}

/// Record one transcript-reported edit.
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
    // Read the baseline before applying this edit.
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
        // Touch with no baseline: do not guess; a null before would look like "created".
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
            // Cursor sends the substitution; undo it on disk for pre-edit content.
            None => {
                let disk = std::fs::read_to_string(&edit.path).map_err(err)?;
                let before = disk.replacen(new, old, 1);
                (Some(before), Some(disk))
            }
        },
    };
    // Nothing to show: no prior content, or first edit in a freshly seeded folder.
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

/// One change row per (prompt, file); later edits of the same file coalesce.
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

fn resolve_change_path(folder: Option<&str>, path: &str) -> Option<String> {
    let p = Path::new(path);
    if p.is_absolute() {
        return Some(path.to_string());
    }
    folder.map(|f| Path::new(f).join(path).to_string_lossy().into_owned())
}

/// Whether the file is back at the row's `before`: the edit was undone (git
/// checkout / reset, a manual undo) rather than built on. A later edit by the
/// next prompt or by hand leaves the file matching neither side - that is
/// "superseded", which is not reverted and is left alone.
fn change_undone(folder: &str, path: &str, before: Option<&str>) -> bool {
    if path.contains("..") {
        return false;
    }
    let file = Path::new(folder).join(path);
    match before {
        // a created file, gone again
        None => !file.exists(),
        Some(text) => std::fs::read_to_string(&file).ok().as_deref() == Some(text),
    }
}

/// Mark a change reverted when the working tree is back at its `before` (git
/// reset, checkout, a manual undo outside OpenPrompt). This is the same meaning
/// `reverted` has when the user presses Revert; the Changes pane hides the
/// button on these rows, so a row must not be marked merely because a later
/// edit moved the file on.
pub fn reconcile_project_changes(conn: &Connection, project_id: &str) -> Result<usize, String> {
    // (id, folder, path, before, after)
    type Row = (i64, Option<String>, String, Option<String>, Option<String>);
    let rows: Vec<Row> = conn
        .prepare(
            "SELECT c.id, c.folder, c.path, c.before, c.after FROM changes c
             JOIN prompts p ON p.id = c.prompt_id
             WHERE p.project_id = ?1 AND c.reverted = 0",
        )
        .map_err(err)?
        .query_map([project_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map_err(err)?
        .filter_map(Result::ok)
        .collect();
    let mut n = 0;
    for (id, folder, path, before, after) in rows {
        let Some(folder) = folder else { continue };
        // A no-op row (same text both sides) cannot tell undone from applied.
        if before == after || !change_undone(&folder, &path, before.as_deref()) {
            continue;
        }
        conn.execute("UPDATE changes SET reverted = 1 WHERE id = ?1", [id])
            .map_err(err)?;
        n += 1;
    }
    Ok(n)
}

/// Absolute paths of prompt-attributed files still on disk, newest change
/// first. A file edited again since - by the next prompt or by hand - is still
/// the project's own work and keeps its place; only deleted files and undone
/// rows drop out. One disk check per file, not per row.
pub fn active_change_paths(conn: &Connection, project_id: &str) -> Vec<String> {
    let rows: Vec<(Option<String>, String, Option<String>)> = conn
        .prepare(
            "SELECT c.folder, c.path, c.after FROM changes c
             JOIN prompts p ON p.id = c.prompt_id
             WHERE p.project_id = ?1 AND c.reverted = 0
             ORDER BY c.id DESC",
        )
        .and_then(|mut st| {
            let rows = st.query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect()
        })
        .unwrap_or_default();
    let mut out = vec![];
    let mut seen = std::collections::HashSet::new();
    for (folder, path, after) in rows {
        let Some(folder) = folder else { continue };
        if path.contains("..") {
            continue;
        }
        let Some(abs) = resolve_change_path(Some(&folder), &path) else {
            continue;
        };
        // the newest row per file decides; older rows for it are superseded
        if !seen.insert(abs.clone()) {
            continue;
        }
        // a deletion has nothing to index, and neither does a file gone since
        if after.is_none() || !Path::new(&abs).is_file() {
            continue;
        }
        out.push(abs);
    }
    out.sort();
    out
}

/// One prompt's diffs. `before`/`after` null = created/deleted.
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

/// Undo one prompt's changes in `folder`.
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

/// Undo one file change; same disk-must-match guard as [`revert_prompt`].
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

/// Restore each row's `before`, roll the baseline, mark reverted.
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
            skipped.push(path); // touched since this prompt - leave it be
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

    /// Chat-only sessions never re-home unassigned prompts.
    #[test]
    fn proven_workspace_adopts_chat_only_prompts() {
        let (conn, dir) = setup("adopt-chat");
        let folder = dir.to_string_lossy().into_owned();
        let now = crate::store::now_ms();
        let ins = |text: &str, source: &str, at: u64| {
            crate::db::insert(
                &conn,
                crate::store::UNASSIGNED,
                text,
                source,
                at,
                None,
                None,
            )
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
        assert_eq!(
            adopt_unassigned(&conn, &folder, "p1", "antigravity").unwrap(),
            0
        );
    }

    /// Transcript edits attribute per tool call; the disk scan must not re-blame them.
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
        // Cursor omits pre-edit content; recover from disk (scan skips dotfiles).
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
        // Drop a Touch with no prior content; don't guess a baseline.
        std::fs::write(&nm, "patched twice").unwrap();
        record_edit(
            &conn,
            &folder,
            "p1",
            "claude",
            &edit(nm, None, Change::Touch),
        )
        .unwrap();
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
        // Folder from the file path vs watched folders, not prompts.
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

    /// Antigravity names no workspace; first edit locates the prompt.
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

        // First edit in a new folder: no prior content, but the prompt is located.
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

        // The next Antigravity prompt stays unlocated until its own edit.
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

    /// Per-file discard reverts one file; the rest of the prompt stays.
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

    /// Three prompts, three files; each reverts without touching the others.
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

        // Scan before each insert so pending edits land on the prompt that caused them.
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

        // Same-prompt edit then edit-back drops the change row.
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

    /// Git reset / manual undo: stale change rows drop out of the active index set.
    /// Reconcile marks a change reverted only when the file is back at its
    /// `before` (git reset, manual undo). A later edit on top is superseded, not
    /// reverted: the row keeps its Revert button and the file stays indexed.
    #[test]
    fn reconcile_tells_undone_from_superseded() {
        let (conn, dir) = setup("reconcile");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("a.md"), "v1").unwrap();
        scan(&conn, &folder).unwrap();
        crate::db::insert(&conn, "p1", "edit a", "cursor", 1, None, Some(&folder)).unwrap();
        std::fs::write(dir.join("a.md"), "v2").unwrap();
        assert_eq!(scan(&conn, &folder).unwrap(), 1);
        assert_eq!(active_change_paths(&conn, "p1").len(), 1);

        // edited again by hand: superseded - still the project's file, not reverted
        std::fs::write(dir.join("a.md"), "v3").unwrap();
        assert_eq!(reconcile_project_changes(&conn, "p1").unwrap(), 0);
        assert_eq!(active_change_paths(&conn, "p1").len(), 1);

        // git reset - disk back to v1: undone, so reverted, and out of the index
        std::fs::write(dir.join("a.md"), "v1").unwrap();
        assert_eq!(reconcile_project_changes(&conn, "p1").unwrap(), 1);
        assert!(active_change_paths(&conn, "p1").is_empty());
        // idempotent
        assert_eq!(reconcile_project_changes(&conn, "p1").unwrap(), 0);

        // a created file that was deleted again is undone too; a file that is
        // gone drops out of the index either way
        scan(&conn, &folder).unwrap(); // absorb the hand edits above
        crate::db::insert(&conn, "p1", "add b", "cursor", 2, None, Some(&folder)).unwrap();
        std::fs::write(dir.join("b.md"), "new").unwrap();
        scan(&conn, &folder).unwrap();
        let b = dir.join("b.md").to_string_lossy().into_owned();
        assert!(active_change_paths(&conn, "p1").contains(&b));
        std::fs::remove_file(dir.join("b.md")).unwrap();
        assert!(!active_change_paths(&conn, "p1").contains(&b));
        assert!(reconcile_project_changes(&conn, "p1").unwrap() >= 1);
        assert_eq!(reconcile_project_changes(&conn, "p1").unwrap(), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A finished Agent Mode turn must not keep collecting every later dirty
    /// file in the folder. Scan, then seal: only files from that turn stay.
    #[test]
    fn sealed_prompt_keeps_only_its_own_edits() {
        let (conn, dir) = setup("seal");
        let folder = dir.to_string_lossy().into_owned();
        std::fs::write(dir.join("keep.md"), "a").unwrap();
        std::fs::write(dir.join("noise.md"), "n").unwrap();
        scan(&conn, &folder).unwrap();

        crate::db::insert(&conn, "p1", "edit keep", "agent", 1, None, Some(&folder)).unwrap();
        let id = conn.last_insert_rowid();
        std::fs::write(dir.join("keep.md"), "b").unwrap();
        assert_eq!(scan(&conn, &folder).unwrap(), 1);
        seal_prompt(&conn, id).unwrap();

        std::fs::write(dir.join("noise.md"), "later").unwrap();
        std::fs::write(dir.join("other.md"), "new").unwrap();
        assert_eq!(scan(&conn, &folder).unwrap(), 0);
        let c = changes_for_prompt(&conn, id);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["path"], "keep.md");
        assert_eq!(latest_prompt(&conn, &folder).unwrap(), None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

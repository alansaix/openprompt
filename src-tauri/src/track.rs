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
    let latest: Option<i64> = conn
        .query_row(
            "SELECT id FROM prompts WHERE folder = ?1 ORDER BY at DESC, id DESC LIMIT 1",
            [folder],
            |r| r.get(0),
        )
        .optional()
        .map_err(err)?;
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

/// Undo one prompt's changes in `folder`. A file is restored to its `before`
/// state only when the disk content still equals the recorded `after`; files
/// touched since (e.g. by a later prompt) are reported in `skipped` and left
/// alone.
pub fn revert_prompt(conn: &Connection, folder: &str, prompt_id: i64) -> Result<Value, String> {
    let root = Path::new(folder);
    type Row = (i64, String, Option<String>, Option<String>);
    let rows: Vec<Row> = conn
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

    fn setup() -> (Connection, std::path::PathBuf) {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let dir = std::env::temp_dir().join(format!("track-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (conn, dir)
    }

    /// The goal scenario: three prompts each edit one file; every prompt shows
    /// its own diff and any single one reverts without touching the others.
    #[test]
    fn scan_attribute_revert() {
        let (conn, dir) = setup();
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

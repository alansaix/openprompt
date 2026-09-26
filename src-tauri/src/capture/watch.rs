//! File watcher + reconcile loop (notify / FSEvents / inotify / ReadDirectoryChanges).

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::Value;

use super::parse::{
    extract_folder, extract_prompt, source_for, turn_closing, turn_ended, user_turn,
};
use crate::paths::{app_data_dir, log_line, transcript_roots};
use crate::store::{self, read_store};

#[derive(Default)]
struct FileState {
    /// Next byte to read. `None` = brand-new file → read from 0.
    offset: Option<u64>,
    pending: String,
}

type States = Arc<Mutex<HashMap<PathBuf, FileState>>>;

fn offsets_path() -> PathBuf {
    app_data_dir().join("transcript-offsets.json")
}

fn load_offsets() -> HashMap<PathBuf, u64> {
    std::fs::read_to_string(offsets_path())
        .ok()
        .and_then(|s| serde_json::from_str::<HashMap<String, u64>>(&s).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|(k, v)| (PathBuf::from(k), v))
        .collect()
}

fn save_offsets(states: &HashMap<PathBuf, FileState>) {
    let map: HashMap<String, u64> = states
        .iter()
        .filter_map(|(p, st)| st.offset.map(|o| (p.to_string_lossy().into_owned(), o)))
        .collect();
    let p = offsets_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(body) = serde_json::to_string(&map) {
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, body).is_ok() {
            let _ = std::fs::rename(tmp, p);
        }
    }
}

/// True if disk capture is on and IDE monitoring is granted.
fn engine_on() -> bool {
    store::engine_on("disk") && crate::permissions::granted("ide")
}

fn line_dedupe_id(path: &Path, line: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    line.hash(&mut h);
    format!("{:x}", h.finish())
}

fn read_new_lines(path: &Path, st: &mut FileState) -> Vec<String> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return Vec::new(),
    };
    let len = file.metadata().ok().map(|m| m.len()).unwrap_or(0);
    let start = match st.offset {
        Some(o) if o <= len => o,
        Some(_) => 0,
        None => 0,
    };
    if start >= len {
        st.offset = Some(len);
        return Vec::new();
    }
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buf = String::new();
    if file.read_to_string(&mut buf).is_err() {
        return Vec::new();
    }
    st.offset = Some(start + buf.len() as u64);
    let combined = std::mem::take(&mut st.pending) + &buf;
    let mut lines = Vec::new();
    if let Some((complete, incomplete)) = combined.rsplit_once('\n') {
        for line in complete.lines() {
            if !line.is_empty() {
                lines.push(line.to_string());
            }
        }
        st.pending = incomplete.to_string();
    } else {
        st.pending = combined;
    }
    lines
}

/// Attribute the file writes an agent reported in one transcript line.
static TRANSCRIPT_FOLDER: Mutex<BTreeMap<PathBuf, String>> = Mutex::new(BTreeMap::new());

// Proofs `remember_folder` handed to adoption during this test thread.
#[cfg(test)]
thread_local! {
    static PROVED_FOLDERS: std::cell::RefCell<Vec<(PathBuf, String)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Remember the workspace an edit in this transcript proved.
///
/// True the first time this transcript is tied to `folder` (or when it switches).
/// That edge re-homes prompts captured before any path proved a workspace.
fn remember_folder(transcript: &Path, folder: &str) -> bool {
    let newly = match TRANSCRIPT_FOLDER.lock() {
        Ok(mut m) => {
            if m.get(transcript).map(String::as_str) == Some(folder) {
                false
            } else {
                m.insert(transcript.to_path_buf(), folder.to_string());
                true
            }
        }
        Err(_) => false,
    };
    if newly {
        // History reads and edit lines both remember the folder before the
        // mention handler runs. Adopting here is what moves the first prompt;
        // doing it only in the handler skipped it once the memo was warm.
        adopt_proved(transcript, folder);
    }
    newly
}

/// Re-home recent unassigned prompts now that `transcript` has a workspace.
fn adopt_proved(transcript: &Path, folder: &str) {
    // Unit tests prove the hook fired. They must not write the user's prompt DB.
    #[cfg(test)]
    {
        PROVED_FOLDERS.with(|p| {
            p.borrow_mut()
                .push((transcript.to_path_buf(), folder.to_string()));
        });
    }
    #[cfg(not(test))]
    adopt_proved_into_db(transcript, folder);
}

#[cfg(not(test))]
fn adopt_proved_into_db(transcript: &Path, folder: &str) {
    let Some(source) = source_for(transcript) else {
        return;
    };
    let store = read_store();
    let Some(project) = crate::store::project_for_folder(&store, folder) else {
        return;
    };
    let Ok(conn) = crate::db::open() else { return };
    match crate::track::adopt_unassigned(&conn, folder, &project, source) {
        Ok(n) if n > 0 => {
            if let Err(e) = crate::track::snapshot_unstarted(&conn, &project, source) {
                log_line(&format!("transcript mention snapshot err={e}"));
            }
            crate::commands::mark_dirty(&project);
            log_line(&format!(
                "transcript mention source={source} adopted {n} into {folder}"
            ));
        }
        Ok(_) => {}
        Err(e) => log_line(&format!("transcript mention adopt err={e}")),
    }
}

/// The workspace an earlier edit in this transcript proved, if any.
fn remembered_folder(transcript: &Path) -> Option<String> {
    TRANSCRIPT_FOLDER.lock().ok()?.get(transcript).cloned()
}

fn record_edits(source: &str, path: &Path, line: &Value) {
    let edits = super::parse::extract_edits(source, line);
    if edits.is_empty() {
        return;
    }
    // A disabled source captures nothing; its edits would land on another source.
    if read_store()["settings"]["sources"][source].as_bool() == Some(false) {
        return;
    }
    let Ok(conn) = crate::db::open() else { return };
    let store = read_store();
    let from_line = extract_folder(source, path, line);
    for e in edits {
        // The file's own connected folder, not the transcript's. Claude's cwd
        // and Cursor's workspace are only one folder of the project.
        let Some(folder) = edit_folder(&store, from_line.as_deref(), &e.path) else {
            log_line(&format!(
                "transcript edit source={source} no watched folder {}",
                e.path
            ));
            continue;
        };
        // This edit located the transcript's workspace; later prompts reuse it.
        remember_folder(path, &folder);
        let Some(project) = crate::store::project_for_folder(&store, &folder) else {
            continue;
        };
        match crate::track::record_edit(&conn, &folder, &project, source, &e) {
            Ok(()) => {
                crate::commands::mark_dirty(&project);
                log_line(&format!("transcript edit source={source} {}", e.path));
            }
            Err(err) => log_line(&format!("transcript edit err={err}")),
        }
    }
}

fn handle_path(path: &Path, states: &States) {
    let Some(source) = source_for(path) else {
        return;
    };
    if !engine_on() {
        return;
    }
    let mut guard = match states.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let st = guard.entry(path.to_path_buf()).or_default();
    let lines = read_new_lines(path, st);
    if !lines.is_empty() {
        save_offsets(&guard);
    }
    drop(guard);

    // Tokens the batch billed, written once after it.
    let mut billed = super::tokens::Billed::new();
    for line in lines {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        // The notch reads the same lines for "working / waiting / done".
        crate::notch::sessions::observe(source, path, &v, || {
            extract_folder(source, path, &v).or_else(|| remembered_folder(path))
        });
        if let Some(text) = extract_prompt(source, &v) {
            // Sent: stop offering Enhance for it, even if the box still reads stale.
            if crate::enhance::sent(&text) {
                if let Some(app) = crate::notch::app() {
                    crate::tray::refresh(app);
                }
            }
            let id = line_dedupe_id(path, &line);
            // No folder on the line → workspace this transcript already proved.
            let folder = extract_folder(source, path, &v)
                .or_else(|| remembered_folder(path))
                .or_else(|| folder_from_history(path));
            let sent = match source {
                "vscode" => super::vscode::sent_at(&v),
                "cursor" => super::cursor::sent_at(&v),
                _ => None,
            };
            match store::capture_prompt_deduped(&text, source, Some(&id), folder.as_deref(), sent) {
                Ok(outcome) => log_line(&format!(
                    "disk capture source={source} chars={} {outcome}",
                    text.len()
                )),
                Err(e) => log_line(&format!("disk capture source={source} err={e}")),
            }
            // The turn's tokens are this prompt's from here - or nobody's, when
            // it was dropped. A finished Copilot request bills on this very line.
            let stored = super::tokens::counts(source)
                .then(|| stored_prompt(&id, path))
                .flatten();
            super::tokens::begin_turn(path, stored);
            super::tokens::observe(source, path, &v, &mut billed);
            // A finished Copilot request already includes the reply. An in-progress
            // one is only the user text; the file edits land in later patches.
            record_edits(source, path, &v);
            if source == "vscode" && super::vscode::request_already_done(&v) {
                settle_folder(source, folder.as_deref());
            }
            continue;
        }
        // An OpenPrompt ask or a slash command: what it bills is no prompt's.
        if user_turn(source, &v).is_some() {
            super::tokens::begin_turn(path, None);
        }
        super::tokens::observe(source, path, &v, &mut billed);
        record_edits(source, path, &v);
        note_turn(source, path, &v, folder_hint(source, path, &v).as_deref());
        note_folder_mention(source, path, &line);
    }
    super::tokens::flush(billed);
}

/// The stored prompt a captured line became, with its token tally opened.
fn stored_prompt(dedupe_id: &str, transcript: &Path) -> Option<i64> {
    let conn = crate::db::open().ok()?;
    let id = crate::db::prompt_by_dedupe(&conn, dedupe_id)?;
    if let Err(e) = crate::db::begin_usage(&conn, id, &transcript.to_string_lossy()) {
        log_line(&format!("usage begin err={e}"));
    }
    Some(id)
}

fn folder_hint(source: &str, path: &Path, line: &Value) -> Option<String> {
    extract_folder(source, path, line)
        .or_else(|| remembered_folder(path))
        .or_else(|| folder_from_history(path))
}

fn settle_folder(source: &str, folder: Option<&str>) {
    let Some(folder) = folder else {
        return;
    };
    let Ok(conn) = crate::db::open() else {
        return;
    };
    if let Err(e) = crate::track::end_turn_in_folder(&conn, folder, source) {
        log_line(&format!("turn end source={source} err={e}"));
    } else {
        crate::commands::mark_dirty(
            &crate::store::project_for_folder(&read_store(), folder).unwrap_or_default(),
        );
    }
}

fn note_turn(source: &str, path: &Path, line: &Value, folder: Option<&str>) {
    let Some(folder) = folder
        .map(str::to_string)
        .or_else(|| remembered_folder(path))
    else {
        return;
    };
    if turn_ended(source, line) {
        settle_folder(source, Some(&folder));
        return;
    }
    // Copilot writes the user line first, then patches the reply. Wait until
    // those patches stop, then import the tree (there is usually no file list).
    if source == "vscode" {
        if let Some(project) = crate::store::project_for_folder(&read_store(), &folder) {
            if super::vscode::reply_landed(line) {
                crate::track::note_turn_tools(&project, source);
                crate::track::note_turn_closing(&project, source);
            } else {
                crate::track::nudge_closing_turn(&project, source);
            }
        }
        return;
    }
    if turn_closing(source, line) {
        if let Some(project) = crate::store::project_for_folder(&read_store(), &folder) {
            crate::track::note_turn_closing(&project, source);
        }
    }
}

/// The first watched folder a transcript line quotes, with its project.
fn folder_mentioned(raw: &str, watched: &[(String, String)]) -> Option<(String, String)> {
    // Flatten Windows escaped separators in JSON lines before comparing.
    let raw = raw.replace("\\\\", "/").replace('\\', "/");
    watched
        .iter()
        .find(|(f, _)| raw.contains(&format!("{}/", f.replace('\\', "/"))))
        .cloned()
}

/// The workspace a transcript proved in lines we no longer replay.
// ponytail: a whole-file read per folderless prompt. Transcripts are a few KB
// and this runs only until the memo is warm.
fn folder_from_history(transcript: &Path) -> Option<String> {
    let text = std::fs::read_to_string(transcript).ok()?;
    let watched = crate::store::all_watched_folders(&read_store());
    let (folder, _) = text.lines().find_map(|l| folder_mentioned(l, &watched))?;
    remember_folder(transcript, &folder);
    Some(folder)
}

/// Which watched folder an edit belongs to.
///
/// Prefer the transcript folder so a relative path (`src/a.ts` from Codex or
/// Cursor) and a file outside the project stay as they do today. A file that
/// lives in a *different* connected folder of the same project is tracked
/// there: Claude's `cwd` and Cursor's workspace name only one of the folders,
/// and using that one made `relative_to` drop every edit in the others.
fn edit_folder(store: &Value, from_line: Option<&str>, path: &str) -> Option<String> {
    let line = from_line.filter(|f| crate::store::project_for_folder(store, f).is_some());
    let by_path = crate::track::folder_for_path(store, path);
    match (line, by_path) {
        (Some(line_folder), Some(path_folder))
            if crate::paths::folder_key(line_folder) != crate::paths::folder_key(&path_folder)
                && crate::store::project_for_folder(store, line_folder)
                    == crate::store::project_for_folder(store, &path_folder) =>
        {
            Some(path_folder)
        }
        (Some(line_folder), _) => Some(line_folder.to_string()),
        (None, path_folder) => path_folder,
    }
}

/// A line with no prompt or edit can still prove the workspace.
fn note_folder_mention(_source: &str, transcript: &Path, raw: &str) {
    if remembered_folder(transcript).is_some() {
        return;
    }
    let store = read_store();
    let Some((folder, _)) = folder_mentioned(raw, &crate::store::all_watched_folders(&store))
    else {
        return;
    };
    // Adopts on this first proof. A later line sees the memo and returns above.
    remember_folder(transcript, &folder);
}

fn watch_root(watcher: &mut RecommendedWatcher, root: &Path) {
    if root.exists() {
        let _ = watcher.watch(root, RecursiveMode::Recursive);
    } else if let Some(parent) = root.parent() {
        let _ = watcher.watch(parent, RecursiveMode::NonRecursive);
    }
}

fn reconcile(states: &States) {
    if !engine_on() {
        return;
    }
    if let Ok(conn) = crate::db::open() {
        if let Ok(n) = crate::track::flush_turns(&conn) {
            if n > 0 {
                log_line(&format!("turn quiet-sealed {n}"));
            }
        }
    }
    for root in transcript_roots() {
        if !root.exists() {
            continue;
        }
        for path in walkdir_jsonl(&root) {
            if source_for(&path).is_none() {
                continue;
            }
            let len = match std::fs::metadata(&path) {
                Ok(m) => m.len(),
                Err(_) => continue,
            };
            let needs = {
                let guard = match states.lock() {
                    Ok(g) => g,
                    Err(_) => continue,
                };
                match guard.get(&path).and_then(|s| s.offset) {
                    Some(o) => {
                        len > o
                            || !guard
                                .get(&path)
                                .map(|s| s.pending.is_empty())
                                .unwrap_or(true)
                    }
                    None => len > 0,
                }
            };
            if needs {
                handle_path(&path, states);
            }
        }
    }
}

/// Start the OS file watcher + reconcile loop (macOS / Windows / Linux).
pub fn spawn() {
    std::thread::spawn(|| {
        let states_map: HashMap<PathBuf, FileState> = load_offsets()
            .into_iter()
            .map(|(p, o)| {
                (
                    p,
                    FileState {
                        offset: Some(o),
                        pending: String::new(),
                    },
                )
            })
            .collect();
        let states: States = Arc::new(Mutex::new(states_map));

        let (tx, rx) = std::sync::mpsc::channel();
        let mut watcher = match RecommendedWatcher::new(
            move |res| {
                let _ = tx.send(res);
            },
            notify::Config::default().with_poll_interval(Duration::from_secs(2)),
        ) {
            Ok(w) => w,
            Err(e) => {
                log_line(&format!("disk watcher failed to start: {e}"));
                return;
            }
        };

        for root in transcript_roots() {
            watch_root(&mut watcher, &root);
        }
        log_line(&format!(
            "disk watcher started on {} (cursor/claude/antigravity/codex)",
            std::env::consts::OS
        ));

        let states_reconcile = Arc::clone(&states);
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(750));
            reconcile(&states_reconcile);
        });

        let mut known_roots = transcript_roots();
        while let Ok(res) = rx.recv() {
            let Ok(event) = res else { continue };
            for root in &known_roots {
                if root.exists() {
                    let _ = watcher.watch(root, RecursiveMode::Recursive);
                }
            }
            known_roots = transcript_roots();

            match event.kind {
                EventKind::Create(_) | EventKind::Modify(_) | EventKind::Any => {}
                _ => continue,
            }
            for path in event.paths {
                if path.is_dir() {
                    continue;
                }
                handle_path(&path, &states);
            }
        }
    });
}

/// Mark every existing transcript at EOF so first launch does not import history.
pub fn seed_offsets_to_eof() {
    let mut states = load_offsets();
    for root in transcript_roots() {
        if !root.exists() {
            continue;
        }
        for path in walkdir_jsonl(&root) {
            if source_for(&path).is_none() {
                continue;
            }
            if states.contains_key(&path) {
                continue;
            }
            if let Ok(meta) = std::fs::metadata(&path) {
                states.insert(path, meta.len());
            }
        }
    }
    let map: HashMap<PathBuf, FileState> = states
        .into_iter()
        .map(|(p, o)| {
            (
                p,
                FileState {
                    offset: Some(o),
                    pending: String::new(),
                },
            )
        })
        .collect();
    save_offsets(&map);
}

pub(super) fn walkdir_jsonl(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                out.push(p);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Antigravity transcripts name no workspace; a quoted path can prove one.
    #[test]
    #[ignore]
    fn replay_real_antigravity_transcript() {
        let root = crate::paths::home_dir().join(".gemini/antigravity/brain");
        let Some(t) = walkdir_jsonl(&root)
            .into_iter()
            .find(|p| source_for(p).is_some())
        else {
            println!("no antigravity transcript on this machine");
            return;
        };
        println!("transcript: {}", t.display());
        let store = read_store();
        let text = std::fs::read_to_string(&t).unwrap();
        let mut memo: Option<String> = None;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if let Some(p) = super::super::parse::extract_prompt("antigravity", &v) {
                let before = super::super::parse::extract_folder("antigravity", &t, &v);
                println!(
                    "PROMPT {:?}\n   before: {:?}\n   after:  {:?}",
                    p.chars().take(60).collect::<String>(),
                    before,
                    before.clone().or_else(|| memo.clone()),
                );
                continue;
            }
            for e in super::super::parse::extract_edits("antigravity", &v) {
                if let Some(f) = crate::track::folder_for_path(&store, &e.path) {
                    memo = Some(f);
                }
            }
        }
    }

    /// A quoted path proves a workspace only when it is inside a watched folder.
    #[test]
    fn folder_mention_needs_a_real_path_inside() {
        let watched = vec![
            ("/code/site".to_string(), "web".to_string()),
            ("/code/api".to_string(), "api".to_string()),
        ];
        let hit = |raw: &str| folder_mentioned(raw, &watched).map(|(_, p)| p);
        // Antigravity's real shape: a VIEW_FILE step quoting a file URI
        assert_eq!(
            hit(r#"{"type":"VIEW_FILE","content":"File Path: `file:///code/site/.openprompt/x.mdc`"}"#)
                .as_deref(),
            Some("web")
        );
        assert_eq!(
            hit(r#"{"content":"ran tests in /code/api/tests"}"#).as_deref(),
            Some("api")
        );
        // the folder name alone, or a same-prefix sibling, is not proof
        assert_eq!(hit(r#"{"content":"about /code/site-other/x.ts"}"#), None);
        assert_eq!(hit(r#"{"content":"nothing relevant"}"#), None);
        // Windows spelling of the same path still matches
        assert_eq!(
            hit(r#"{"content":"C:\\x \\code\\site\\a.ts"}"#).as_deref(),
            Some("web")
        );
    }

    #[test]
    fn a_transcript_inherits_only_its_own_proven_workspace() {
        let anti = PathBuf::from(
            "/h/.gemini/antigravity/brain/abc/.system_generated/logs/transcript.jsonl",
        );
        let other = PathBuf::from(
            "/h/.gemini/antigravity/brain/xyz/.system_generated/logs/transcript.jsonl",
        );

        // Nothing proved yet: prompt stays unassigned until adopted.
        assert_eq!(remembered_folder(&anti), None);

        remember_folder(&anti, "/w/project-a");
        assert_eq!(remembered_folder(&anti).as_deref(), Some("/w/project-a"));
        // a different session learns nothing from this one
        assert_eq!(remembered_folder(&other), None);

        // switching workspace inside one session is followed, not stuck
        remember_folder(&anti, "/w/project-b");
        assert_eq!(remembered_folder(&anti).as_deref(), Some("/w/project-b"));
        assert_eq!(remembered_folder(&other), None);
    }

    /// Claude's cwd and Cursor's workspace are one connected folder. An edit in
    /// another folder of the same project is tracked there. Codex, VS Code and
    /// Antigravity keep the transcript folder for relative paths and for files
    /// that are not in a sibling folder of that project.
    #[test]
    fn edits_in_a_sibling_connected_folder_are_tracked_there() {
        let backend = "/work/Project/Backend";
        let frontend = "/work/Project/Frontend";
        let store = serde_json::json!({
            "projects": [
                { "id": "app", "folders": [backend, frontend] },
                { "id": "other", "folders": ["/work/other"] }
            ]
        });
        let file = |folder: &str, name: &str| format!("{folder}/{name}");
        // Claude session rooted in Frontend, writing the backend.
        assert_eq!(
            edit_folder(&store, Some(frontend), &file(backend, "server.js")).as_deref(),
            Some(backend)
        );
        // Cursor workspace is Backend, editing the frontend.
        assert_eq!(
            edit_folder(&store, Some(backend), &file(frontend, "index.html")).as_deref(),
            Some(frontend)
        );
        // The file is already in the transcript folder.
        assert_eq!(
            edit_folder(&store, Some(backend), &file(backend, "server.js")).as_deref(),
            Some(backend)
        );
        // Antigravity names no workspace; the path decides.
        assert_eq!(
            edit_folder(&store, None, &file(frontend, "index.html")).as_deref(),
            Some(frontend)
        );
        // Codex / Cursor relative path stays with the transcript folder.
        assert_eq!(
            edit_folder(&store, Some(backend), "src/server.js").as_deref(),
            Some(backend)
        );
        // A file in a different project is not pulled off the transcript folder.
        assert_eq!(
            edit_folder(&store, Some(backend), "/work/other/main.ts").as_deref(),
            Some(backend)
        );
    }

    /// The first proof of a workspace is the moment unassigned prompts can move.
    /// A repeat proof must not look new, or adoption would run on every line.
    #[test]
    fn a_workspace_proof_is_new_exactly_once() {
        let anti = PathBuf::from(
            "/h/.gemini/antigravity/brain/prove-once/.system_generated/logs/transcript.jsonl",
        );
        PROVED_FOLDERS.with(|p| p.borrow_mut().clear());
        assert_eq!(remembered_folder(&anti), None);
        assert!(
            remember_folder(&anti, "/w/project-a"),
            "the line that first names the workspace is a new proof"
        );
        assert!(
            !remember_folder(&anti, "/w/project-a"),
            "the same workspace proved again is not a new proof"
        );
        // a different workspace in the same transcript is a new proof
        assert!(remember_folder(&anti, "/w/project-b"));
        let proved = PROVED_FOLDERS.with(|p| p.borrow().clone());
        assert_eq!(
            proved,
            vec![
                (anti.clone(), "/w/project-a".to_string()),
                (anti, "/w/project-b".to_string()),
            ],
            "only a new proof re-homes prompts captured before the workspace was known"
        );
    }
}

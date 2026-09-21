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

use super::parse::{extract_folder, extract_prompt, source_for, turn_closing, turn_ended};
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

/// Remember the workspace an edit in this transcript proved.
fn remember_folder(transcript: &Path, folder: &str) {
    if let Ok(mut m) = TRANSCRIPT_FOLDER.lock() {
        if m.get(transcript).map(String::as_str) != Some(folder) {
            m.insert(transcript.to_path_buf(), folder.to_string());
        }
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
        // Antigravity's transcript names no workspace - find the watched folder
        let Some(folder) = from_line
            .clone()
            .filter(|f| crate::store::project_for_folder(&store, f).is_some())
            .or_else(|| crate::track::folder_for_path(&store, &e.path))
        else {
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
            match store::capture_prompt_deduped(&text, source, Some(&id), folder.as_deref()) {
                Ok(outcome) => log_line(&format!(
                    "disk capture source={source} chars={} {outcome}",
                    text.len()
                )),
                Err(e) => log_line(&format!("disk capture source={source} err={e}")),
            }
            // Copilot appends the request only after the reply — edits are on this line.
            record_edits(source, path, &v);
            if source == "vscode" {
                settle_folder(source, folder.as_deref());
            }
            continue;
        }
        record_edits(source, path, &v);
        note_turn(source, path, &v, folder_hint(source, path, &v).as_deref());
        note_folder_mention(source, path, &line);
    }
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

/// A line with no prompt or edit can still prove the workspace.
fn note_folder_mention(source: &str, transcript: &Path, raw: &str) {
    if remembered_folder(transcript).is_some() {
        return;
    }
    let store = read_store();
    let Some((folder, project)) = folder_mentioned(raw, &crate::store::all_watched_folders(&store))
    else {
        return;
    };
    remember_folder(transcript, &folder);
    let Ok(conn) = crate::db::open() else { return };
    match crate::track::adopt_unassigned(&conn, &folder, &project, source) {
        Ok(n) if n > 0 => {
            crate::commands::mark_dirty(&project);
            log_line(&format!(
                "transcript mention source={source} adopted {n} into {folder}"
            ));
        }
        Ok(_) => {}
        Err(e) => log_line(&format!("transcript mention adopt err={e}")),
    }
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

fn walkdir_jsonl(root: &Path) -> Vec<PathBuf> {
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
}

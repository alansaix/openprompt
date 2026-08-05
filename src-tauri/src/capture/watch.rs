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

use super::parse::{extract_folder, extract_prompt, source_for};
use crate::paths::{app_data_dir, transcript_roots};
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

fn log_line(msg: &str) {
    use std::io::Write;
    let p = app_data_dir().join("mcp.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
    {
        let _ = writeln!(f, "{} {msg}", store::now_ms());
    }
}

fn engine_on() -> bool {
    read_store()["settings"]["engines"]["disk"].as_bool() != Some(false)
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

/// Attribute the file writes an agent reported in one transcript line. Replay-
/// safe: re-reading the same line updates the same change row and baseline.
/// The workspace each transcript has proved it belongs to.
///
/// Antigravity is the reason this exists. Claude's transcript carries `cwd` and
/// Cursor encodes the workspace in its path, so a prompt line alone says which
/// project it belongs to. Antigravity's says nothing — its brain directory is a
/// UUID — so its prompts were filed unassigned and then swept by
/// `purge_unassigned` 30 minutes later unless a file edit happened to re-home
/// them first. Conversational prompts never edit anything, so they vanished.
///
/// Its *edit* lines do carry absolute paths. The first edit in a session
/// identifies the workspace, and every later prompt in that same transcript
/// inherits it. Deliberately per-transcript: never another IDE's folder, and
/// never "whatever project is active" — the two ways this could quietly
/// misfile someone's prompts.
///
/// In memory only. After a restart it re-learns from the next edit, and until
/// then prompts fall back to the existing unassigned-then-adopted path.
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
    // a disabled source captures no prompts — its edits would land on some
    // other source's prompt
    if read_store()["settings"]["sources"][source].as_bool() == Some(false) {
        return;
    }
    let Ok(conn) = crate::db::open() else { return };
    let store = read_store();
    let from_line = extract_folder(source, path, line);
    for e in edits {
        // Antigravity's transcript names no workspace — find the watched folder
        // containing the edited file instead. A file under no project's folder
        // is not ours to record, so there is no git_root fallback any more:
        // that used to invent a workspace nobody had configured.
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
        // this edit just proved which workspace the transcript belongs to —
        // later prompts in it no longer need one of their own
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
        if let Some(text) = extract_prompt(source, &v) {
            let id = line_dedupe_id(path, &line);
            // no folder on the line → the workspace this transcript proved
            // earlier: an edit or mention we saw live, else one sitting in the
            // lines consumed before OpenPrompt (re)started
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
            continue; // a line is a user turn or a tool result, never both
        }
        record_edits(source, path, &v);
        note_folder_mention(source, path, &line);
    }
}

/// The first watched folder a transcript line quotes, with its project.
/// Matched with a trailing '/' so "/code/site" never claims a line that only
/// mentions "/code/site-other"; a quoted path is always a file *inside* the
/// folder, so the separator is there to match.
fn folder_mentioned(raw: &str, watched: &[(String, String)]) -> Option<(String, String)> {
    // a Windows path in a JSON line carries escaped separators ("C:\\x\\y") —
    // flatten both spellings to '/' before comparing
    let raw = raw.replace("\\\\", "/").replace('\\', "/");
    watched
        .iter()
        .find(|(f, _)| raw.contains(&format!("{}/", f.replace('\\', "/"))))
        .cloned()
}

/// The workspace a transcript proved in lines we no longer replay.
///
/// A session opened before OpenPrompt (re)started keeps appending prompts, but
/// its proof — Antigravity's VIEW_FILE step quoting the workspace's rules file
/// — was written once at session start, in lines already behind our offset.
/// The memo that would remember it is in-memory and gone after a restart. So
/// when a prompt arrives with no folder and no memo, re-read the transcript
/// from the top and scan for a watched folder; memoize whatever it proves.
// ponytail: a whole-file read per folderless prompt. Transcripts are a few KB
// and this runs only until the memo is warm — not worth an offset cache.
fn folder_from_history(transcript: &Path) -> Option<String> {
    let text = std::fs::read_to_string(transcript).ok()?;
    let watched = crate::store::all_watched_folders(&read_store());
    let (folder, _) = text.lines().find_map(|l| folder_mentioned(l, &watched))?;
    remember_folder(transcript, &folder);
    Some(folder)
}

/// A line that reports no prompt and no edit can still prove the workspace:
/// Antigravity's tool steps (VIEW_FILE and friends) quote absolute paths — it
/// reads the project's rules file right at session start — and its transcript
/// never names a workspace any other way. When a line quotes a watched folder,
/// remember it for this transcript and re-home the prompts that arrived ahead
/// of the proof, which is how a chat-only session becomes visible at all.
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
            log_line(&format!("transcript mention source={source} adopted {n} into {folder}"));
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

    /// Antigravity's transcript names no workspace, so its prompts used to be
    /// filed unassigned and deleted 30 minutes later unless a file edit
    /// re-homed them first — which conversational prompts never do.
    ///
    /// An edit in the transcript proves the workspace; later prompts in that
    /// same transcript inherit it. The invariant that keeps this safe is that
    /// the memo is per-transcript: one IDE's workspace must never leak into
    /// another's prompts, which is the failure mode a "use the active project"
    /// fallback would have.
    /// Replay this machine's real Antigravity transcript through the same
    /// logic `handle_path` uses, and report which prompts would now be filed.
    /// Ignored: it reads the developer's own ~/.gemini and store.
    #[test]
    #[ignore]
    fn replay_real_antigravity_transcript() {
        let root = crate::paths::home_dir().join(".gemini/antigravity/brain");
        let Some(t) = walkdir_jsonl(&root).into_iter().find(|p| source_for(p).is_some()) else {
            println!("no antigravity transcript on this machine");
            return;
        };
        println!("transcript: {}", t.display());
        let store = read_store();
        let text = std::fs::read_to_string(&t).unwrap();
        let mut memo: Option<String> = None;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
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

    /// A quoted path proves a workspace only when it is *inside* a watched
    /// folder — a sibling with the same prefix must not match, and the first
    /// watched folder quoted wins.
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
        assert_eq!(hit(r#"{"content":"ran tests in /code/api/tests"}"#).as_deref(), Some("api"));
        // the folder name alone, or a same-prefix sibling, is not proof
        assert_eq!(hit(r#"{"content":"about /code/site-other/x.ts"}"#), None);
        assert_eq!(hit(r#"{"content":"nothing relevant"}"#), None);
        // Windows spelling of the same path still matches
        assert_eq!(hit(r#"{"content":"C:\\x \\code\\site\\a.ts"}"#).as_deref(), Some("web"));
    }

    #[test]
    fn a_transcript_inherits_only_its_own_proven_workspace() {
        let anti = PathBuf::from("/h/.gemini/antigravity/brain/abc/.system_generated/logs/transcript.jsonl");
        let other = PathBuf::from("/h/.gemini/antigravity/brain/xyz/.system_generated/logs/transcript.jsonl");

        // nothing proved yet: a prompt still has no folder, and falls back to
        // the existing unassigned-then-adopted path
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

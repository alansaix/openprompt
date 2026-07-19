//! Primary capture engine: watch each IDE's on-disk chat transcripts.
//!
//! Cursor, Claude (Desktop/Code), and Antigravity each append one JSONL file
//! per chat. FSEvents (via `notify`) delivers create/write, and a light
//! reconcile pass catches anything the OS coalesced. Parallel chats are
//! separate files — each turn gets a stable dedupe id so identical wording
//! in two chats is kept. Toggled by Settings `engines.disk` (default on).

use std::collections::HashMap;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::Value;

use crate::store::{self, read_store};

#[derive(Default)]
struct FileState {
    /// Next byte to read. `None` = brand-new file → read from 0 (do not skip
    /// the first user turn that created the chat).
    offset: Option<u64>,
    /// Incomplete trailing line across writes.
    pending: String,
}

type States = Arc<Mutex<HashMap<PathBuf, FileState>>>;

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
}

fn roots() -> Vec<PathBuf> {
    let h = home();
    vec![
        h.join(".cursor/projects"),
        h.join(".claude/projects"),
        h.join(".gemini/antigravity/brain"),
    ]
}

fn offsets_path() -> PathBuf {
    store::store_path().with_file_name("transcript-offsets.json")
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
    let p = store::store_path().with_file_name("mcp.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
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

/// Which source (if any) a path belongs to.
fn source_for(path: &Path) -> Option<&'static str> {
    let s = path.to_string_lossy();
    if !s.ends_with(".jsonl") {
        return None;
    }
    // skip nested agent/tool sub-transcripts — parent chat already has the user turn
    if s.contains("/subagents/") {
        return None;
    }
    if s.contains("/.cursor/projects/") && s.contains("/agent-transcripts/") {
        return Some("cursor");
    }
    if s.contains("/.claude/projects/") {
        return Some("claude");
    }
    if s.contains("/.gemini/antigravity/brain/") && s.ends_with("/logs/transcript.jsonl") {
        return Some("antigravity");
    }
    None
}

fn strip_tag<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let rest = &text[start..];
    let end = rest.find(close)?;
    Some(rest[..end].trim())
}

fn text_from_content(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| {
                if p["type"].as_str() == Some("text") {
                    p["text"].as_str().map(str::to_string)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn extract_prompt(source: &str, line: &Value) -> Option<String> {
    let raw = match source {
        "cursor" => {
            if line["role"].as_str() != Some("user") {
                return None;
            }
            let t = text_from_content(&line["message"]["content"]);
            if t.is_empty() {
                return None;
            }
            strip_tag(&t, "<user_query>", "</user_query>")
                .map(str::to_string)
                .unwrap_or(t)
        }
        "claude" => {
            if line["type"].as_str() != Some("user") {
                return None;
            }
            if let Some(kind) = line["origin"]["kind"].as_str() {
                if kind != "human" {
                    return None;
                }
            }
            let t = text_from_content(&line["message"]["content"]);
            if t.is_empty() {
                return None;
            }
            t
        }
        "antigravity" => {
            if line["type"].as_str() != Some("USER_INPUT") {
                return None;
            }
            if line["source"].as_str() != Some("USER_EXPLICIT") {
                return None;
            }
            let t = line["content"].as_str()?;
            strip_tag(t, "<USER_REQUEST>", "</USER_REQUEST>")
                .map(str::to_string)
                .filter(|s| !s.is_empty())?
        }
        _ => return None,
    };
    let t = raw.trim();
    if t.is_empty() || t.starts_with('/') {
        None
    } else {
        Some(t.to_string())
    }
}

fn read_new_lines(path: &Path, st: &mut FileState) -> Vec<String> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return Vec::new(),
    };
    let len = file.metadata().ok().map(|m| m.len()).unwrap_or(0);
    // New chat file (not in offset map): read from byte 0 so the first user
    // turn is not skipped. Startup seed_offsets_to_eof() marks existing files
    // at EOF so we never backfill months of history.
    let start = match st.offset {
        Some(o) if o <= len => o,
        Some(_) => 0, // truncated/rotated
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
        let Some(text) = extract_prompt(source, &v) else {
            continue;
        };
        let id = line_dedupe_id(path, &line);
        match store::capture_prompt_deduped(&text, source, Some(&id)) {
            Ok(()) => log_line(&format!(
                "disk capture source={source} chars={} ok",
                text.len()
            )),
            Err(e) => log_line(&format!("disk capture source={source} err={e}")),
        }
    }
}

fn watch_root(watcher: &mut RecommendedWatcher, root: &Path) {
    if root.exists() {
        let _ = watcher.watch(root, RecursiveMode::Recursive);
    } else if let Some(parent) = root.parent() {
        let _ = watcher.watch(parent, RecursiveMode::NonRecursive);
    }
}

/// Scan all transcript files and catch up any that grew past our offset.
/// Covers FSEvents coalescing / missed creates for parallel new chats.
fn reconcile(states: &States) {
    if !engine_on() {
        return;
    }
    for root in roots() {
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
                    Some(o) => len > o || !guard.get(&path).map(|s| s.pending.is_empty()).unwrap_or(true),
                    None => len > 0, // brand-new file with content
                }
            };
            if needs {
                handle_path(&path, states);
            }
        }
    }
}

/// Start the FSEvents-backed transcript watcher + reconcile loop.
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

        for root in roots() {
            watch_root(&mut watcher, &root);
        }
        log_line("disk watcher started (cursor/claude/antigravity transcripts)");

        let states_reconcile = Arc::clone(&states);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(750));
                reconcile(&states_reconcile);
            }
        });

        let mut known_roots = roots();
        while let Ok(res) = rx.recv() {
            let Ok(event) = res else { continue };
            for root in &known_roots {
                if root.exists() {
                    let _ = watcher.watch(root, RecursiveMode::Recursive);
                }
            }
            known_roots = roots();

            match event.kind {
                EventKind::Create(_) | EventKind::Modify(_) | EventKind::Any => {}
                _ => continue,
            }
            for path in event.paths {
                if path.is_dir() {
                    // new chat dir — reconcile will pick up its jsonl
                    continue;
                }
                handle_path(&path, &states);
            }
        }
    });
}

/// Warm offsets to EOF for every matching transcript so a first launch does
/// not import months of history. Called once at startup before events flow.
pub fn seed_offsets_to_eof() {
    let mut states = load_offsets();
    for root in roots() {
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

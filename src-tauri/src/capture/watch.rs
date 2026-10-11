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
    /// Bytes of the current line not yet ended by `\n`.
    pending: Vec<u8>,
    /// The current line is past [`MAX_LINE`]; discard until the next newline
    /// so one huge record cannot pin the process.
    skip_line: bool,
}

/// How much of a transcript to pull into memory on one pass.
const READ_CHUNK: usize = 256 * 1024;
/// Stop after this much per wake-up. The rest is read on the next tick.
const READ_BUDGET: usize = 2 * 1024 * 1024;
/// One JSONL record bigger than this is skipped, not stored.
const MAX_LINE: usize = 32 * 1024 * 1024;

type States = Arc<Mutex<HashMap<PathBuf, FileState>>>;

fn offsets_path() -> PathBuf {
    app_data_dir().join("transcript-offsets.json")
}

pub(super) fn load_offsets() -> HashMap<PathBuf, u64> {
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
    let Ok(body) = serde_json::to_string(&map) else {
        return;
    };
    persist_offsets(&body);
}

fn persist_offsets(body: &str) {
    let p = offsets_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = p.with_extension("json.tmp");
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(tmp, p);
    }
}

/// True if disk capture is on and IDE monitoring is granted.
pub(super) fn engine_on() -> bool {
    store::engine_on("disk") && crate::permissions::granted("ide")
}

pub(super) fn line_dedupe_id(path: &Path, line: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    line.hash(&mut h);
    format!("{:x}", h.finish())
}

fn read_new_lines(path: &Path, st: &mut FileState) -> Vec<String> {
    let mut file = match File::open(crate::paths::readable(path)) {
        Ok(f) => f,
        Err(_) => return Vec::new(),
    };
    let len = file.metadata().ok().map(|m| m.len()).unwrap_or(0);
    let mut start = match st.offset {
        Some(o) if o <= len => o,
        // Rewritten (compacted) file. Read it again from the start, in
        // chunks — the old code pulled the whole transcript into one String,
        // which is how a long session reached several gigabytes and then died.
        Some(_) => {
            st.pending.clear();
            st.skip_line = false;
            0
        }
        None => 0,
    };
    if start >= len {
        st.offset = Some(len);
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut budget = READ_BUDGET;
    while budget > 0 && start < len {
        let want = ((len - start) as usize).clamp(1, READ_CHUNK.min(budget));
        let mut buf = vec![0u8; want];
        if file.seek(SeekFrom::Start(start)).is_err() {
            break;
        }
        let n = match file.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        buf.truncate(n);
        start += n as u64;
        st.offset = Some(start);
        budget = budget.saturating_sub(n);
        lines.extend(take_lines(st, &buf));
    }
    lines
}

/// Complete lines in `bytes`. A line that never ends, past [`MAX_LINE`], is
/// dropped so the bytes after its newline are still captured.
fn take_lines(st: &mut FileState, bytes: &[u8]) -> Vec<String> {
    let mut lines = Vec::new();
    for &b in bytes {
        if st.skip_line {
            if b == b'\n' {
                st.skip_line = false;
            }
            continue;
        }
        st.pending.push(b);
        if b == b'\n' {
            let raw = std::mem::take(&mut st.pending);
            push_line(&mut lines, &raw);
        } else if st.pending.len() > MAX_LINE {
            st.pending.clear();
            st.skip_line = true;
            log_line("transcript line skipped: larger than 32MB");
        }
    }
    lines
}

fn push_line(lines: &mut Vec<String>, raw: &[u8]) {
    let line = raw.strip_suffix(b"\n").unwrap_or(raw);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.is_empty() {
        return;
    }
    // Lossy, not `read_to_string`: one bad byte used to abandon the rest of
    // the file, so every later edit in it was missed.
    lines.push(String::from_utf8_lossy(line).into_owned());
}

/// Where to start a transcript this app has never read. One last written
/// over a day ago is history - a source an update just added, files synced
/// from elsewhere - and starts at its end, as on first launch; a newer one is
/// a session that began while the app was not looking, read from the start.
fn first_sight(path: &Path) -> FileState {
    const HISTORY: Duration = Duration::from_secs(24 * 3600);
    let meta = std::fs::metadata(path).ok();
    let old = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age > HISTORY);
    FileState {
        offset: old.then(|| meta.map_or(0, |m| m.len())),
        ..FileState::default()
    }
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
    let st = guard
        .entry(path.to_path_buf())
        .or_insert_with(|| first_sight(path));
    let lines = read_new_lines(path, st);
    // Copy the offsets, then write them after the lock is gone. Saving while
    // the watcher held the mutex stalled every other transcript behind a disk
    // write.
    let offsets = if lines.is_empty() {
        None
    } else {
        let map: HashMap<String, u64> = guard
            .iter()
            .filter_map(|(p, st)| st.offset.map(|o| (p.to_string_lossy().into_owned(), o)))
            .collect();
        serde_json::to_string(&map).ok()
    };
    drop(guard);
    if let Some(body) = offsets {
        persist_offsets(&body);
    }

    // Tokens the batch billed, written once after it.
    let mut billed = super::tokens::Billed::new();
    for line in lines {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        // The notch reads the same lines for "working / waiting / done".
        crate::notch::sessions::observe(source, path, &v, || workspace(source, path, &v));
        if let Some(text) = extract_prompt(source, &v) {
            // Sent: stop offering Enhance for it, even if the box still reads stale.
            if crate::enhance::sent(&text) {
                if let Some(app) = crate::notch::app() {
                    crate::tray::refresh(app);
                }
            }
            let id = line_dedupe_id(path, &line);
            // No usable folder on the line → workspace this transcript proved.
            let folder = folder_hint(source, path, &v);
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
            // VS Code's agent host keeps the request's tokens outside this log.
            if let (Some(p), Some(ev)) = (stored, super::copilot::event_id(&v)) {
                super::copilot::asked(path, p, ev);
            }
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
        if source == "vscode" && turn_ended(source, &v) {
            super::copilot::bill_when_done(path);
        }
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
    workspace(source, path, line).or_else(|| folder_from_history(path))
}

/// The workspace a line names, unless it is only a parent of watched folders
/// (VS Code opened on `Project/` with `Frontend/` and `Backend/` connected):
/// then the folder this transcript proved, if any. Every such prompt used to
/// be dropped as "folder not watched"; unproved it is saved unassigned and the
/// first edit or path inside a watched folder adopts it.
fn workspace(source: &str, path: &Path, line: &Value) -> Option<String> {
    let store = read_store();
    match extract_folder(source, path, line) {
        Some(f) if !holds_watched(&crate::store::all_watched_folders(&store), &f) => {
            Some(crate::store::watched_spelling(&store, &f))
        }
        _ => remembered_folder(path),
    }
}

/// `folder` is not watched itself but has a watched folder inside it.
pub(super) fn holds_watched(watched: &[(String, String)], folder: &str) -> bool {
    use crate::paths::{is_within, path_key};
    let key = path_key(folder);
    !watched.iter().any(|(w, _)| is_within(w, folder))
        && watched
            .iter()
            .any(|(w, _)| path_key(w) != key && is_within(folder, w))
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
    // Any line, including a tool call that names no file. The idle seal is
    // from the last line, so a long Claude turn stays open while it works.
    if let Some(project) = crate::store::project_for_folder(&read_store(), &folder) {
        crate::track::note_turn_seen(&project, source);
    }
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
pub(super) fn folder_mentioned(
    raw: &str,
    watched: &[(String, String)],
) -> Option<(String, String)> {
    // Flatten Windows escaped separators in JSON lines before comparing, and
    // compare under the volume's case rule: on a Mac or Windows the IDE may
    // spell the folder `~/desktop/app` for the project's `~/Desktop/App`.
    let mut raw = raw.replace("\\\\", "/").replace('\\', "/");
    let fold = crate::paths::case_insensitive_fs();
    if fold {
        raw = raw.to_lowercase();
    }
    watched
        .iter()
        .find(|(f, _)| {
            let key = if fold {
                crate::paths::path_key(f)
            } else {
                crate::paths::folder_key(f)
            };
            !key.is_empty() && raw.contains(&format!("{key}/"))
        })
        .cloned()
}

/// How far [`folder_from_history`] has read each transcript without a proof.
static HISTORY_READ: Mutex<BTreeMap<PathBuf, u64>> = Mutex::new(BTreeMap::new());

/// The workspace a transcript proved in lines we no longer replay.
///
/// Resumes where the last unproved read stopped. It runs for every line of a
/// session that never names a watched folder (a Claude started in `~`), and a
/// whole-file read each time was quadratic in the transcript.
// ponytail: a project added later is not looked for in lines already read;
// the next line naming it still proves it.
fn folder_from_history(transcript: &Path) -> Option<String> {
    use std::io::BufRead;
    let mut file = File::open(crate::paths::readable(transcript)).ok()?;
    let len = file.metadata().ok()?.len();
    let mut at = HISTORY_READ
        .lock()
        .ok()?
        .get(transcript)
        .copied()
        .filter(|&n| n <= len)
        .unwrap_or(0);
    file.seek(SeekFrom::Start(at)).ok()?;
    let watched = crate::store::all_watched_folders(&read_store());
    let mut reader = std::io::BufReader::new(file);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        // A line still being written is read again next time.
        match reader.read_until(b'\n', &mut buf) {
            Ok(n) if n > 0 && buf.ends_with(b"\n") => at += n as u64,
            _ => break,
        }
        if let Some((folder, _)) = folder_mentioned(&String::from_utf8_lossy(&buf), &watched) {
            remember_folder(transcript, &folder);
            return Some(folder);
        }
    }
    if let Ok(mut m) = HISTORY_READ.lock() {
        m.insert(transcript.to_path_buf(), at);
    }
    None
}

/// Which watched folder an edit belongs to.
///
/// Prefer the transcript folder so a relative path (`src/a.ts` from Codex or
/// Cursor) and a file outside the project stay as they do today. A file that
/// lives in a *different* connected folder of the same project is tracked
/// there: Claude's `cwd` and Cursor's workspace name only one of the folders,
/// and using that one made `relative_to` drop every edit in the others.
pub(super) fn edit_folder(store: &Value, from_line: Option<&str>, path: &str) -> Option<String> {
    // As the project spells it: the baseline and change rows are keyed by folder.
    let line = from_line
        .filter(|f| crate::store::project_for_folder(store, f).is_some())
        .map(|f| crate::store::watched_spelling(store, f));
    let by_path = crate::track::folder_for_path(store, path);
    match (line, by_path) {
        (Some(line_folder), Some(path_folder))
            if crate::paths::path_key(&line_folder) != crate::paths::path_key(&path_folder)
                && crate::store::project_for_folder(store, &line_folder)
                    == crate::store::project_for_folder(store, &path_folder) =>
        {
            Some(path_folder)
        }
        (Some(line_folder), _) => Some(line_folder),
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
                        ..FileState::default()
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

        let mut watched = std::collections::HashSet::new();
        refresh_watches(&mut watcher, &mut watched);
        log_line(&format!(
            "disk watcher started on {} (cursor/claude/antigravity/codex)",
            std::env::consts::OS
        ));

        let states_reconcile = Arc::clone(&states);
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(750));
            reconcile(&states_reconcile);
        });

        loop {
            // New transcript folders (a first Cursor project, a new VS Code
            // window) are picked up on this timeout. Re-walking every root on
            // every event did that too, and it did it for each write inside
            // workspaceStorage — the desktop froze while the walk ran.
            let event = match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(res) => res.ok(),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            };
            refresh_watches(&mut watcher, &mut watched);
            let Some(event) = event else { continue };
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

/// Watch each transcript root once. A root that does not exist yet watches
/// its parent, and is tried again the next time this runs.
fn refresh_watches(
    watcher: &mut RecommendedWatcher,
    watched: &mut std::collections::HashSet<PathBuf>,
) {
    for root in transcript_roots() {
        if root.exists() {
            if watched.insert(root.clone()) {
                let _ = watcher.watch(&root, RecursiveMode::Recursive);
            }
        } else if let Some(parent) = root.parent() {
            if parent.exists() && watched.insert(parent.to_path_buf()) {
                let _ = watcher.watch(parent, RecursiveMode::NonRecursive);
            }
        }
    }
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
                    ..FileState::default()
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
        let Ok(rd) = std::fs::read_dir(crate::paths::readable(&dir)) else {
            continue;
        };
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().into_owned();
            let p = crate::paths::logical_path(&ent.path());
            let is_dir = ent.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir {
                if should_enter(root, &dir, &name) {
                    stack.push(p);
                }
            } else if name.ends_with(".jsonl") {
                out.push(p);
            }
        }
    }
    out
}

/// Directories that cannot hold a transcript we parse. VS Code's
/// `workspaceStorage` and Cursor's project dir are mostly caches; walking
/// them every tick was the disk storm.
fn should_enter(root: &Path, dir: &Path, child: &str) -> bool {
    const NEVER: &[&str] = &[
        "subagents",
        "node_modules",
        "Cache",
        "CachedData",
        "CachedExtensions",
        "GPUCache",
        "Code Cache",
        "DawnGraphiteCache",
        "DawnWebGPUCache",
    ];
    if NEVER.contains(&child) {
        return false;
    }
    let depth = dir
        .strip_prefix(root)
        .map(|r| r.components().count())
        .unwrap_or(0);
    let root_s = crate::paths::path_slash(root);
    if root_s.contains("/.cursor/projects") && depth == 1 {
        return child == "agent-transcripts";
    }
    if root_s.contains("/workspaceStorage") && depth == 1 {
        return child == "chatSessions";
    }
    // `<id>/events.jsonl`; checkpoints and file copies below it are not logs
    if root_s.contains("/.copilot/session-state") && depth >= 1 {
        return false;
    }
    if root_s.contains("/antigravity") && root_s.contains("/brain") {
        if depth == 1 {
            return child == ".system_generated";
        }
        if depth == 2 {
            return child == "logs";
        }
        if depth >= 3 {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A partial line stays pending, and a bad byte does not swallow the lines after it.
    #[test]
    fn transcript_reads_resume_and_survive_a_bad_byte() {
        let dir = std::env::temp_dir().join(format!("op-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        std::fs::write(&path, b"{\"a\":1}\n\xff not json\n{\"b\":2}\n").unwrap();
        let mut st = FileState::default();
        let lines = read_new_lines(&path, &mut st);
        assert_eq!(
            lines,
            vec![
                "{\"a\":1}".to_string(),
                "\u{FFFD} not json".to_string(),
                "{\"b\":2}".to_string(),
            ]
        );
        assert!(st.pending.is_empty());
        assert!(read_new_lines(&path, &mut st).is_empty());
        // A line that arrives in two writes is one line, read from the offset
        // we already reached — not from the start of the file.
        st.offset = Some(std::fs::metadata(&path).unwrap().len());
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        f.write_all(b"hel").unwrap();
        assert!(read_new_lines(&path, &mut st).is_empty(), "no newline yet");
        f.write_all(b"lo\n").unwrap();
        assert_eq!(read_new_lines(&path, &mut st), vec!["hello".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Caches next to the transcripts are not walked. The jsonl we do parse is.
    #[test]
    fn walker_skips_caches_and_keeps_transcripts() {
        let root = std::env::temp_dir().join(format!("op-walk-{}", std::process::id()));
        let projects = root.join(".cursor").join("projects");
        let _ = std::fs::remove_dir_all(&root);
        let keep = projects.join("app").join("agent-transcripts");
        let skip = projects.join("app").join("terminals");
        std::fs::create_dir_all(&keep).unwrap();
        std::fs::create_dir_all(skip.join("Cache")).unwrap();
        std::fs::write(keep.join("t.jsonl"), "{}\n").unwrap();
        std::fs::write(skip.join("noise.jsonl"), "{}\n").unwrap();
        std::fs::write(skip.join("Cache").join("x.jsonl"), "{}\n").unwrap();
        let found = walkdir_jsonl(&projects);
        assert_eq!(found.len(), 1, "found {found:?}");
        assert!(found[0].ends_with("t.jsonl"));
        let _ = std::fs::remove_dir_all(&root);
    }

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

    /// VS Code opened on `Project/`, with `Frontend/` and `Backend/` connected:
    /// the workspace only holds watched folders, so a proof decides which.
    #[test]
    fn a_parent_of_watched_folders_waits_for_proof() {
        let watched = vec![
            ("/w/Project/Frontend".to_string(), "p".to_string()),
            ("/w/Project/Backend".to_string(), "p".to_string()),
        ];
        assert!(holds_watched(&watched, "/w/Project"));
        assert!(holds_watched(&watched, "/w/Project/"));
        // watched itself, inside one, a same-prefix sibling, unrelated
        assert!(!holds_watched(&watched, "/w/Project/Frontend"));
        assert!(!holds_watched(&watched, "/w/Project/Frontend/src"));
        assert!(!holds_watched(&watched, "/w/Proj"));
        assert!(!holds_watched(&watched, "/elsewhere"));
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

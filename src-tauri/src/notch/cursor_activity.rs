//! Cursor's live run state, read the way Codenotch does: from `composerHeaders`
//! in the editor's `state.vscdb`, not from the jsonl tail.
//!
//! Cursor writes agent-transcripts only in bursts, and the last line is often
//! a tool call, so a jsonl watcher lights the wrong ring (or none). The
//! editor's own row is the honest signal: `unfinishedRunAt` while a run is in
//! flight, `hasBlockingPendingActions` / `hasPendingPlan` when it wants you.
//! Nested `isSubagent` composers are skipped — the parent chat already carries
//! the busy/waiting state.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

use rusqlite::OpenFlags;
use serde_json::Value;

use super::sessions::{ATTENTION, RUNNING};
use crate::store::now_ms;

/// A live Cursor composer. Only busy or waiting rows are returned.
#[derive(Debug, Clone, PartialEq)]
pub struct CursorRun {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub state: &'static str,
    pub started: u64,
}

const STALE_MS: u64 = 15 * 60 * 1000;
/// How long one process-list answer is trusted. Listing every process is the
/// dearest thing this module does, and it was done once a second and again on
/// every broadcast; the editor does not come and go faster than this.
const PROCESS_CHECK_TTL: Duration = Duration::from_secs(5);

struct Cache {
    conn: Option<rusqlite::Connection>,
    sig: (u64, u64),
    up: bool,
    last: Option<Vec<CursorRun>>,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
static EMITTED: Mutex<Option<Option<Vec<CursorRun>>>> = Mutex::new(None);

fn mtime_ms(p: &Path) -> u64 {
    std::fs::metadata(p)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn store_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        crate::paths::home_dir()
            .join("Library/Application Support/Cursor/User/globalStorage/state.vscdb")
    }
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(std::env::var("APPDATA").unwrap_or_default())
            .join("Cursor/User/globalStorage/state.vscdb")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        crate::paths::home_dir().join(".config/Cursor/User/globalStorage/state.vscdb")
    }
}

/// Is the Cursor editor itself running? Answered from the process list at most
/// once per [`PROCESS_CHECK_TTL`].
fn cursor_process_up() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, up)) = *last {
        if at.elapsed() < PROCESS_CHECK_TTL {
            return up;
        }
    }
    let up = list_processes().lines().any(is_cursor_app_process);
    *last = Some((Instant::now(), up));
    up
}

/// One command line per process.
#[cfg(unix)]
fn list_processes() -> String {
    crate::proc::command("ps")
        .args(["-axo", "command="])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// One executable name per process, read from the kernel's process list.
/// This used to run `tasklist.exe` every few seconds while Cursor was open:
/// a console program started over and over behind a running agent.
#[cfg(windows)]
fn list_processes() -> String {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let mut out = String::new();
    // SAFETY: the snapshot handle is closed below, and `entry` is a
    // correctly sized PROCESSENTRY32W the calls only write into.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snap, &mut entry).is_ok();
        while more {
            let name = &entry.szExeFile;
            let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            out.push_str(&String::from_utf16_lossy(&name[..len]));
            out.push('\n');
            more = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// The editor's own process, not a Helper / crashpad sidecar.
///
/// macOS `pgrep -x Cursor` misses it: Darwin's process name is the full
/// binary path (`/Applications/Cursor.app/Contents/MacOS/Cursor`), so an
/// exact `Cursor` match is always false while you are in a live agent.
fn is_cursor_app_process(cmd: &str) -> bool {
    let n = cmd.replace('\\', "/").to_ascii_lowercase();
    if n.contains("helper") || n.contains("crashpad") || n.contains("cursorui") {
        return false;
    }
    let cleaned = n.replace('"', "");
    let bin = cleaned
        .split(|c: char| c == ',' || c.is_whitespace())
        .find(|s| !s.is_empty())
        .unwrap_or(cleaned.as_str());
    let name = bin.rsplit('/').next().unwrap_or(bin).trim();
    name == "cursor" || name == "cursor.exe" || name == "cursor nightly"
}

fn ms(v: &Value) -> Option<u64> {
    v.as_f64()
        .or_else(|| v.as_u64().map(|n| n as f64))
        .map(|n| n as u64)
}

fn flag(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64() == Some(1) || n.as_f64() == Some(1.0),
        Value::String(s) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"),
        _ => false,
    }
}

/// One `composerHeaders` JSON value → a live row, or none.
pub fn session_from_header(
    v: &Value,
    is_subagent: bool,
    cursor_up: bool,
    now: u64,
) -> Option<CursorRun> {
    let id = v["composerId"].as_str().filter(|s| !s.is_empty())?;
    if is_subagent || flag(&v["isSubagent"]) {
        return None;
    }
    if !cursor_up {
        return None;
    }

    let blocked = flag(&v["hasBlockingPendingActions"]) || flag(&v["hasPendingPlan"]);
    let run_start = ms(&v["unfinishedRunAt"]);
    let last_write =
        ms(&v["conversationCheckpointLastUpdatedAt"]).or_else(|| ms(&v["lastUpdatedAt"]));
    let created = ms(&v["createdAt"]);
    let touched = last_write.or(run_start).or(created);

    let fresh = |stamp: Option<u64>| stamp.is_some_and(|t| now.saturating_sub(t) <= STALE_MS);

    let is_running = run_start.is_some() && fresh(last_write.or(run_start));
    let is_waiting = blocked
        && (touched
            .map(|t| now.saturating_sub(t) <= STALE_MS)
            .unwrap_or(true));

    let state = if is_waiting {
        ATTENTION
    } else if is_running {
        RUNNING
    } else {
        return None;
    };

    Some(CursorRun {
        id: format!("cursor-composer-{id}"),
        name: v["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("Untitled chat")
            .to_string(),
        detail: if is_waiting {
            "Needs your input".into()
        } else {
            v["subtitle"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("Working")
                .to_string()
        },
        state,
        started: if is_running {
            run_start.or(touched).unwrap_or(now)
        } else {
            touched.unwrap_or(now)
        },
    })
}

fn open_conn(path: &Path) -> Option<rusqlite::Connection> {
    let conn = rusqlite::Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(80));
    Some(conn)
}

fn query_conn(conn: &rusqlite::Connection, cursor_up: bool, now: u64) -> Option<Vec<CursorRun>> {
    let mut out = Vec::new();
    let mut push_row = |json: String, sub: bool| {
        if let Ok(v) = serde_json::from_str::<Value>(&json) {
            if let Some(run) = session_from_header(&v, sub, cursor_up, now) {
                out.push(run);
            }
        }
    };
    if let Ok(mut stmt) = conn.prepare(
        "SELECT value, isSubagent FROM composerHeaders WHERE isArchived = 0 ORDER BY recency DESC LIMIT 40",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1).unwrap_or(0) != 0))
        }) {
            for row in rows.flatten() {
                push_row(row.0, row.1);
            }
            out.sort_by_key(|r| std::cmp::Reverse(r.started));
            return Some(out);
        }
    }
    let mut stmt = conn
        .prepare(
            "SELECT value FROM composerHeaders WHERE isArchived = 0 ORDER BY recency DESC LIMIT 40",
        )
        .ok()?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0)).ok()?;
    for json in rows.flatten() {
        push_row(json, false);
    }
    out.sort_by_key(|r| std::cmp::Reverse(r.started));
    Some(out)
}

/// Live Cursor composers. `None` if the editor store is missing (fall back to
/// jsonl). `Some(empty)` means the store was read and nothing is in flight.
pub fn poll() -> Option<Vec<CursorRun>> {
    let path = store_path();
    if !path.is_file() {
        *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return None;
    }
    let up = cursor_process_up();
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    let sig = (mtime_ms(&path), mtime_ms(Path::new(&wal)));
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = guard.as_ref() {
        if c.sig == sig && c.up == up {
            return c.last.clone();
        }
    }
    if !up {
        if let Some(c) = guard.as_mut() {
            c.sig = sig;
            c.up = false;
            c.last = Some(Vec::new());
        } else {
            *guard = Some(Cache {
                conn: None,
                sig,
                up: false,
                last: Some(Vec::new()),
            });
        }
        return Some(Vec::new());
    }
    let cache = guard.get_or_insert_with(|| Cache {
        conn: None,
        sig: (0, 0),
        up: true,
        last: None,
    });
    if cache.conn.is_none() {
        cache.conn = open_conn(&path);
    }
    let last = match cache.conn.as_ref() {
        Some(conn) => query_conn(conn, true, now_ms()),
        None => None,
    };
    if last.is_none() {
        cache.conn = None;
    }
    cache.sig = sig;
    cache.up = true;
    cache.last = last.clone();
    last
}

/// True when the live Cursor rows the notch should show have moved.
pub fn changed() -> bool {
    let now = poll();
    let mut prev = EMITTED.lock().unwrap_or_else(|e| e.into_inner());
    if prev.as_ref() == Some(&now) {
        false
    } else {
        *prev = Some(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn header(run: Option<u64>, checkpoint: Option<u64>, blocked: bool, sub: bool) -> Value {
        json!({
            "composerId": "abc",
            "unfinishedRunAt": run,
            "conversationCheckpointLastUpdatedAt": checkpoint,
            "name": "Fix the notch",
            "subtitle": "Working",
            "hasBlockingPendingActions": blocked,
            "isSubagent": sub,
        })
    }

    #[test]
    fn a_live_run_with_the_editor_up_is_busy() {
        let now = 1_000_000;
        let s = session_from_header(
            &header(Some(now - 1_000), Some(now - 500), false, false),
            false,
            true,
            now,
        )
        .unwrap();
        assert_eq!(s.state, RUNNING);
        assert_eq!(s.name, "Fix the notch");
    }

    #[test]
    fn a_run_is_not_busy_when_cursor_is_not_running() {
        let now = 1_000_000;
        assert_eq!(
            session_from_header(
                &header(Some(now - 1_000), Some(now - 500), false, false),
                false,
                false,
                now
            ),
            None
        );
    }

    #[test]
    fn a_silent_checkpoint_is_not_busy() {
        let now = 2_000_000;
        assert_eq!(
            session_from_header(
                &header(
                    Some(now - 20 * 60_000),
                    Some(now - 20 * 60_000),
                    false,
                    false
                ),
                false,
                true,
                now
            ),
            None
        );
    }

    #[test]
    fn a_blocking_plan_is_waiting() {
        let now = 1_000_000;
        let s = session_from_header(
            &header(None, Some(now - 1_000), true, false),
            false,
            true,
            now,
        )
        .unwrap();
        assert_eq!(s.state, ATTENTION);
        assert_eq!(s.detail, "Needs your input");
    }

    #[test]
    fn nested_subagents_are_not_their_own_row() {
        let now = 1_000_000;
        assert_eq!(
            session_from_header(&header(Some(now), Some(now), false, true), false, true, now),
            None
        );
        assert_eq!(
            session_from_header(&header(Some(now), Some(now), false, false), true, true, now),
            None
        );
    }

    #[test]
    fn the_cursor_app_binary_counts_and_helpers_do_not() {
        assert!(is_cursor_app_process(
            "/Applications/Cursor.app/Contents/MacOS/Cursor"
        ));
        assert!(is_cursor_app_process(
            r"C:\Users\me\AppData\Local\Programs\cursor\Cursor.exe"
        ));
        assert!(is_cursor_app_process("\"Cursor.exe\",\"1234\",\"Console\""));
        assert!(is_cursor_app_process("Cursor.exe"));
        assert!(!is_cursor_app_process(

            "/Applications/Cursor.app/Contents/Frameworks/Cursor Helper.app/Contents/MacOS/Cursor Helper"
        ));
        assert!(!is_cursor_app_process(
            "/Applications/Cursor.app/Contents/Frameworks/Cursor Helper (Renderer).app/Contents/MacOS/Cursor Helper (Renderer)"
        ));
        assert!(!is_cursor_app_process(
            "/System/Library/PrivateFrameworks/TextInputUIMacHelper.framework/XPCServices/CursorUIViewService.xpc/Contents/MacOS/CursorUIViewService"
        ));
    }

    /// The process list is read in-process and includes this test binary.
    #[cfg(windows)]
    #[test]
    fn process_list_names_running_executables() {
        let me = std::env::current_exe().unwrap();
        let me = me.file_name().unwrap().to_string_lossy().to_lowercase();
        let list = list_processes().to_lowercase();
        assert!(list.lines().any(|l| l == me), "{me} not in list");
    }
}

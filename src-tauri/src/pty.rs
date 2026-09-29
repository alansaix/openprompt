//! Agent CLIs in a real terminal: one pseudo terminal per tab beside the chat.
//!
//! A tab runs `claude`, `codex`, `agy` … the way the user would start it in a
//! terminal of their own - in the project folder, on the PATH the agent roster
//! resolved it on - with nothing to type. Output goes to the webview as raw
//! bytes over a [`Channel`] (xterm.js decodes UTF-8 across chunk boundaries
//! itself), and the exit code follows the last of it.

use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde_json::{json, Value};
use tauri::ipc::{Channel, InvokeResponseBody};

/// One open terminal: its pseudo console, its input, and a way to stop it.
struct Session {
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
}

static SESSIONS: Mutex<BTreeMap<u32, Arc<Session>>> = Mutex::new(BTreeMap::new());
static NEXT_ID: AtomicU32 = AtomicU32::new(1);

fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn session(id: u32) -> Result<Arc<Session>, String> {
    lock(&SESSIONS)
        .get(&id)
        .cloned()
        .ok_or_else(|| "This terminal has closed".to_string())
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.max(1),
        cols: cols.max(1),
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// The installed CLI behind `agent_id`, unless the team rules it out.
fn program(agent_id: &str) -> Result<String, String> {
    let agent = crate::acp::agent(agent_id)
        .filter(|a| !a.cli.is_empty())
        .ok_or_else(|| format!("{agent_id} has no CLI to open"))?;
    crate::policy::check_agent(agent.id)?;
    crate::acp::locate(agent.cli).ok_or_else(|| {
        format!(
            "{} isn't installed. Install it, then open it again:\n{}",
            agent.label,
            agent.install.here()
        )
    })
}

/// Start `agent_id`'s CLI in `cwd` on a `cols`×`rows` pseudo terminal.
///
/// Returns the session id and, on Windows, the OS build: xterm.js reflows
/// wrapped lines itself only where ConPTY does too.
pub fn open(
    agent_id: &str,
    cwd: &str,
    cols: u16,
    rows: u16,
    output: Channel,
) -> Result<Value, String> {
    let path = program(agent_id)?;
    let id = start(&path, &[], cwd, cols, rows, output)?;
    Ok(json!({ "id": id, "windowsBuild": windows_build() }))
}

/// Run `path` with `args` on a new pseudo terminal; returns the session id.
fn start(
    path: &str,
    args: &[&str],
    cwd: &str,
    cols: u16,
    rows: u16,
    output: Channel,
) -> Result<u32, String> {
    // The same program `proc::command` would start: an npm shim is node on its
    // script, so no cmd.exe sits between the terminal and the agent.
    let launch = crate::proc::launch(path);
    let mut cmd = CommandBuilder::new(&launch.program);
    cmd.args(&launch.args);
    cmd.args(args);
    for (key, value) in &launch.env {
        cmd.env(key, value);
    }
    // The agent's own tools (node, git, npx) need the PATH a shell would have.
    if let Some(path) = crate::acp::login_path() {
        cmd.env("PATH", path);
    }
    cmd.env("COLORTERM", "truecolor");
    #[cfg(unix)]
    {
        cmd.env("TERM", "xterm-256color");
        // A Finder / GNOME launch has no locale; the CLIs print UTF-8 box art.
        if std::env::var_os("LANG").is_none() {
            cmd.env("LANG", "en_US.UTF-8");
        }
    }
    let dir = Path::new(cwd);
    cmd.cwd(if dir.is_dir() {
        dir.to_path_buf()
    } else {
        crate::paths::home_dir()
    });

    let pair = native_pty_system()
        .openpty(size(cols, rows))
        .map_err(|e| e.to_string())?;
    let reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("Could not start {path}: {e}"))?;
    // The slave end holds the pseudo console open as well; only the session may.
    drop(pair.slave);

    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    lock(&SESSIONS).insert(
        id,
        Arc::new(Session {
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            killer: Mutex::new(child.clone_killer()),
        }),
    );

    let out = output.clone();
    let pump = std::thread::spawn(move || pump(reader, &out));
    std::thread::spawn(move || {
        let code = child.wait().ok().map(|s| s.exit_code());
        // ConPTY keeps the output pipe open after its program exits; closing
        // the pseudo console is what lets the pump reach the end.
        let closed = lock(&SESSIONS).remove(&id);
        drop(closed);
        let _ = pump.join();
        let _ = output.send(InvokeResponseBody::Json(
            json!({ "exit": code }).to_string(),
        ));
    });

    Ok(id)
}

/// Copy the terminal's output to the webview until the pseudo console closes.
fn pump(mut reader: Box<dyn Read + Send>, output: &Channel) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            // A tab that stopped listening still gets drained, so the program
            // never blocks on a full pipe.
            Ok(n) => {
                let _ = output.send(InvokeResponseBody::Raw(buf[..n].to_vec()));
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
}

/// Keystrokes and pastes, in the order the tab sent them.
pub fn write(id: u32, data: &str) -> Result<(), String> {
    let session = session(id)?;
    let mut writer = lock(&session.writer);
    writer
        .write_all(data.as_bytes())
        .and_then(|_| writer.flush())
        .map_err(|e| e.to_string())
}

pub fn resize(id: u32, cols: u16, rows: u16) -> Result<(), String> {
    let session = session(id)?;
    let master = lock(&session.master);
    master.resize(size(cols, rows)).map_err(|e| e.to_string())
}

/// Stop the program and close its terminal. Closing the pseudo console takes
/// anything it started along with it.
pub fn close(id: u32) {
    let Some(session) = lock(&SESSIONS).remove(&id) else {
        return;
    };
    let _ = lock(&session.killer).kill();
}

/// Every terminal, for a reloaded page (its tabs are gone) and for quitting.
pub fn close_all() {
    let all = std::mem::take(&mut *lock(&SESSIONS));
    for session in all.values() {
        let _ = lock(&session.killer).kill();
    }
}

#[cfg(windows)]
fn windows_build() -> Option<u32> {
    crate::acp::registry_string(
        windows::Win32::System::Registry::HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
        "CurrentBuildNumber",
    )?
    .trim()
    .parse()
    .ok()
}

#[cfg(not(windows))]
fn windows_build() -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, Receiver};
    use std::time::{Duration, Instant};

    enum Event {
        Out(Vec<u8>),
        Exit(Value),
    }

    /// A channel as the webview holds one, feeding a receiver.
    fn listen() -> (Channel, Receiver<Event>) {
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let output = Channel::new(move |body| {
            let event = match body {
                InvokeResponseBody::Raw(bytes) => Event::Out(bytes),
                InvokeResponseBody::Json(json) => Event::Exit(serde_json::from_str(&json).unwrap()),
            };
            let _ = lock(&tx).send(event);
            Ok(())
        });
        (output, rx)
    }

    /// Everything printed until the exit report, which must come last. Types
    /// `input` at once, and answers the cursor-position query ConPTY holds its
    /// output behind, the way xterm.js does.
    fn until_exit(id: u32, rx: &Receiver<Event>, input: &str) -> (String, Value) {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut seen = String::new();
        let mut answered = false;
        write(id, input).unwrap();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left).expect("the program exits in time") {
                Event::Out(bytes) => {
                    seen.push_str(&String::from_utf8_lossy(&bytes));
                    if !answered && seen.contains("\x1b[6n") {
                        answered = true;
                        write(id, "\x1b[1;1R").unwrap();
                    }
                }
                Event::Exit(exit) => {
                    // Nothing may follow the exit report.
                    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
                    return (seen, exit);
                }
            }
        }
    }

    #[cfg(windows)]
    fn shell() -> (String, Vec<&'static str>, &'static str, &'static str) {
        let cmd = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into());
        (
            cmd,
            vec!["/d", "/q", "/k"],
            "echo op-%OS%-pty\r\nexit 3\r\n",
            "op-Windows_NT-pty",
        )
    }

    #[cfg(unix)]
    fn shell() -> (String, Vec<&'static str>, &'static str, &'static str) {
        let script = r#"read line; echo "op-$line-pty"; exit 3"#;
        (
            "/bin/sh".into(),
            vec!["-c", script],
            "unix\n",
            "op-unix-pty",
        )
    }

    /// Typed input reaches the program, its output comes back, and the exit
    /// code arrives after the last of it - and the session is gone by then.
    #[test]
    fn a_program_runs_to_its_exit_code() {
        let (program, args, input, expect) = shell();
        let (output, rx) = listen();
        let dir = std::env::temp_dir();
        let id = start(&program, &args, &dir.to_string_lossy(), 80, 24, output).unwrap();
        resize(id, 100, 30).unwrap();
        let (seen, exit) = until_exit(id, &rx, input);
        assert!(seen.contains(expect), "output was {seen:?}");
        assert_eq!(exit["exit"], 3);
        assert!(session(id).is_err());
        assert!(write(id, "late").is_err());
    }

    /// Closing a tab stops what runs in it, however long it meant to run.
    #[test]
    fn closing_stops_the_program() {
        let (program, args) = if cfg!(windows) {
            let (cmd, _, _, _) = shell();
            (cmd, vec!["/d", "/q", "/k"])
        } else {
            ("/bin/sh".to_string(), vec!["-c", "sleep 60"])
        };
        let (output, rx) = listen();
        let dir = std::env::temp_dir();
        let id = start(&program, &args, &dir.to_string_lossy(), 80, 24, output).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        close(id);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if let Event::Exit(_) = rx.recv_timeout(left).expect("closing ends it") {
                break;
            }
        }
        assert!(session(id).is_err());
    }
}

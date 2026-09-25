//! Claude Code hooks: the real session state, so the notch's waiting ring
//! matches the permission prompt on screen instead of guessing from a quiet
//! transcript.
//!
//! The hook command is OpenPrompt's own executable with [`FLAG`]. It reads the
//! JSON Claude Code passes on stdin and drops one small file into a spool
//! directory, which the running app reads and deletes. Nothing listens on a
//! port, and when OpenPrompt is not running the hook writes nothing: the app
//! keeps an `.alive` file fresh while it runs.
//!
//! On macOS and Linux the same seven events as Codenotch are wired, merged into
//! `~/.claude/settings.json` next to the user's own hooks, with a backup first.
//! Ours are recognised by the flag in their command.
//!
//! The hook never gets in Claude Code's way: it prints nothing (a
//! UserPromptSubmit hook's output would become context), always exits 0, and
//! gives up on any error.
//!
//! Windows wires `Notification` only. Cursor runs every command hook in
//! `~/.claude/settings.json` for its own agent too, and on Windows it starts
//! each one as `powershell.exe` without hiding the window: a console flashed up
//! twice per tool call, before our executable had even started. Cursor skips
//! `Notification`, so that hook still gives Claude Code's "needs your input"
//! ring without Cursor ever starting anything. Running and done come from the
//! transcript there, as they do for every other IDE.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use crate::store::now_ms;

pub const FLAG: &str = "--openprompt-claude-hook";

/// (Claude Code event, whether it takes a tool matcher, the state it reports)
const WIRING: &[(&str, bool, &str)] = &[
    ("SessionStart", false, "session_start"),
    ("UserPromptSubmit", false, "running"),
    ("PreToolUse", true, "running"),
    ("PostToolUse", true, "running"),
    ("Notification", false, "attention"),
    ("Stop", false, "done"),
    ("SessionEnd", false, "session_end"),
];

/// Claude Code events Cursor does not run (its hooks log says so). On Windows
/// only these are wired - see the module docs.
const CURSOR_SKIPS: &[&str] = &["Notification"];

/// The wiring this platform installs.
fn wired() -> Vec<(&'static str, bool, &'static str)> {
    WIRING
        .iter()
        .filter(|(event, _, _)| !cfg!(windows) || CURSOR_SKIPS.contains(event))
        .copied()
        .collect()
}

const MAX_STDIN: u64 = 256 * 1024;
const ALIVE: &str = ".alive";
/// The app touches `.alive` this often...
const ALIVE_TOUCH_MS: u64 = 30_000;
/// ...and a hook treats it as gone once it is this old.
const ALIVE_FRESH_MS: u64 = 90_000;
/// Events left over from before this run started are not replayed.
const REPLAY_MS: u64 = 60_000;

fn spool_dir() -> PathBuf {
    crate::paths::app_data_dir().join("claude-hooks")
}

fn settings_path() -> PathBuf {
    crate::paths::home_dir()
        .join(".claude")
        .join("settings.json")
}

// ---- the hook process ----

/// Entry point when Claude Code runs `<openprompt> --openprompt-claude-hook <state>`.
pub fn run_hook(state: Option<String>) {
    let mut body = String::new();
    let _ = std::io::stdin().take(MAX_STDIN).read_to_string(&mut body);
    let Some(state) = state.filter(|s| WIRING.iter().any(|(_, _, st)| st == s)) else {
        return;
    };
    let dir = spool_dir();
    if !app_alive(&dir) {
        return;
    }
    let input: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let record = json!({
        "e": state,
        "event": input["hook_event_name"],
        "at": now_ms(),
        "sessionId": input["session_id"],
        "transcriptPath": input["transcript_path"],
        "cwd": input["cwd"],
        "prompt": input["prompt"],
        "message": input["message"],
        "toolName": input["tool_name"],
    });
    let name = format!("{:013}-{}", now_ms(), std::process::id());
    let tmp = dir.join(format!("{name}.tmp"));
    if std::fs::write(&tmp, record.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, dir.join(format!("{name}.json")));
    }
}

fn app_alive(dir: &Path) -> bool {
    std::fs::metadata(dir.join(ALIVE))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age.as_millis() < ALIVE_FRESH_MS as u128)
}

// ---- the app side ----

/// One event, as the hook wrote it.
pub struct HookEvent {
    pub state: String,
    /// Claude Code's own name for it: PreToolUse, Notification…
    pub event: String,
    pub session_id: String,
    pub transcript_path: String,
    pub cwd: String,
    pub prompt: String,
    pub message: String,
    pub tool_name: String,
}

fn settle_hook_turn(ev: &HookEvent) {
    if ev.cwd.is_empty() {
        return;
    }
    let source =
        crate::capture::parse::source_for(Path::new(&ev.transcript_path)).unwrap_or("claude");
    match ev.state.as_str() {
        "running" => {
            if let Some(pid) =
                crate::store::project_for_folder(&crate::store::read_store(), &ev.cwd)
            {
                crate::track::note_turn_tools(&pid, source);
            }
        }
        "done" => {
            if let Ok(conn) = crate::db::open() {
                let _ = crate::track::end_turn_in_folder(&conn, &ev.cwd, source);
            }
        }
        _ => {}
    }
}

fn parse(raw: &str) -> Option<(u64, HookEvent)> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    Some((
        v["at"].as_u64().unwrap_or(0),
        HookEvent {
            state: s("e"),
            event: s("event"),
            session_id: s("sessionId"),
            transcript_path: s("transcriptPath"),
            cwd: s("cwd"),
            prompt: s("prompt"),
            message: s("message"),
            tool_name: s("toolName"),
        },
    ))
}

/// Read the spool while the app runs. Events are applied only while the notch
/// is on and IDE monitoring is allowed; otherwise they are just cleared away.
pub fn spawn() {
    std::thread::spawn(|| {
        let dir = spool_dir();
        let _ = std::fs::create_dir_all(&dir);
        let started = now_ms();
        let mut touched = 0u64;
        loop {
            let now = now_ms();
            if now.saturating_sub(touched) >= ALIVE_TOUCH_MS {
                touched = now;
                let _ = std::fs::write(dir.join(ALIVE), std::process::id().to_string());
            }
            let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
                .map(|rd| {
                    rd.flatten()
                        .map(|e| e.path())
                        .filter(|p| p.extension().is_some_and(|x| x == "json"))
                        .collect()
                })
                .unwrap_or_default();
            // Names start with the time, so this is arrival order.
            files.sort();
            let apply = !files.is_empty() && super::enabled() && crate::permissions::granted("ide");
            let mut changed = false;
            for path in files {
                let raw = std::fs::read_to_string(&path).unwrap_or_default();
                let _ = std::fs::remove_file(&path);
                let Some((at, ev)) = parse(&raw) else {
                    continue;
                };
                if at + REPLAY_MS >= started {
                    settle_hook_turn(&ev);
                    if apply {
                        changed |= super::sessions::hook(&ev);
                    }
                }
            }
            if changed {
                super::broadcast();
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}

/// The app is quitting: hooks stop writing at once rather than for 90 s.
pub fn stop() {
    let _ = std::fs::remove_file(spool_dir().join(ALIVE));
}

// ---- ~/.claude/settings.json ----

fn is_ours(entry: &Value) -> bool {
    entry["hooks"].as_array().is_some_and(|hs| {
        hs.iter()
            .any(|h| h["command"].as_str().is_some_and(|c| c.contains(FLAG)))
    })
}

fn load(path: &Path) -> Result<Value, String> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(json!({})),
        // A settings file we cannot read is the user's to fix, not ours to replace.
        Ok(text) => serde_json::from_str(&text)
            .map_err(|e| format!("{} is not valid JSON ({e}).", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(e.to_string()),
    }
}

fn backup_and_write(path: &Path, root: &Value) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    if path.exists() {
        let backup = path.with_extension(format!("json.openprompt-bak-{}", now_ms() / 1000));
        std::fs::copy(path, backup).map_err(|e| format!("Couldn't back up settings: {e}"))?;
    }
    let text = serde_json::to_string_pretty(root).map_err(|e| e.to_string())?;
    std::fs::write(path, text + "\n").map_err(|e| e.to_string())
}

/// The command Claude Code runs, quoted for its shell.
fn command(exe: &Path, state: &str) -> String {
    let exe = exe.to_string_lossy().replace('"', "\\\"");
    format!("\"{exe}\" {FLAG} {state}")
}

/// `root` with our entries replaced by fresh ones for `exe` (or removed).
fn wire(root: Value, exe: Option<&Path>) -> Value {
    wire_events(root, exe, &wired())
}

fn wire_events(mut root: Value, exe: Option<&Path>, events: &[(&str, bool, &str)]) -> Value {
    if !root.is_object() {
        root = json!({});
    }
    if !root["hooks"].is_object() {
        root["hooks"] = json!({});
    }
    let hooks = root["hooks"].as_object_mut().expect("hooks is an object");
    for list in hooks.values_mut() {
        if let Some(entries) = list.as_array_mut() {
            entries.retain(|e| !is_ours(e));
        }
    }
    if let Some(exe) = exe {
        for (event, matcher, state) in events {
            let mut entry = json!({
                "hooks": [{ "type": "command", "command": command(exe, state), "timeout": 5 }]
            });
            if *matcher {
                entry["matcher"] = json!("*");
            }
            let list = hooks.entry(event.to_string()).or_insert_with(|| json!([]));
            if !list.is_array() {
                *list = json!([]);
            }
            list.as_array_mut().expect("list is an array").push(entry);
        }
    }
    // Leave no empty event lists behind.
    hooks.retain(|_, v| v.as_array().is_none_or(|a| !a.is_empty()));
    root
}

/// The executable our installed hooks run, if they are installed.
fn installed_exe(root: &Value) -> Option<String> {
    root["hooks"].as_object()?.values().find_map(|list| {
        list.as_array()?.iter().find_map(|e| {
            e["hooks"].as_array()?.iter().find_map(|h| {
                let c = h["command"].as_str()?;
                let (exe, _) = c.split_once(FLAG)?;
                Some(exe.trim().trim_matches('"').replace("\\\"", "\""))
            })
        })
    })
}

pub fn is_installed() -> bool {
    load(&settings_path()).is_ok_and(|root| installed_exe(&root).is_some())
}

pub fn set_installed(on: bool) -> Result<bool, String> {
    let path = settings_path();
    let root = load(&path)?;
    if !on && installed_exe(&root).is_none() {
        return Ok(false);
    }
    let exe = crate::paths::stable_exe().map_err(|e| e.to_string())?;
    let next = wire(root, on.then_some(exe.as_path()));
    backup_and_write(&path, &next)?;
    Ok(on)
}

/// Install the hooks when they are missing, and point an existing install at
/// this copy of OpenPrompt when the binary moved. Startup does this itself;
/// there is no settings switch.
pub fn ensure_installed() {
    let path = settings_path();
    let Ok(root) = load(&path) else {
        return;
    };
    if installed_exe(&root).is_none() {
        if let Err(e) = set_installed(true) {
            crate::paths::log_line(&format!("claude hooks: {e}"));
        }
    } else {
        repoint();
    }
}

/// Installed hooks that point at another copy of OpenPrompt (it moved, or
/// updated to a new path), or that are not this platform's set - Windows
/// installs from before carried all seven - are rewired to this one.
pub fn repoint() {
    let path = settings_path();
    let Ok(root) = load(&path) else { return };
    if installed_exe(&root).is_none() {
        return;
    }
    let Ok(exe) = crate::paths::stable_exe() else {
        return;
    };
    let next = wire(root.clone(), Some(exe.as_path()));
    if next != root {
        let _ = backup_and_write(&path, &next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_keeps_the_users_hooks_and_replaces_only_ours() {
        let user = json!({ "hooks": [{ "type": "command", "command": "say done" }] });
        let root = json!({ "model": "opus", "hooks": { "Stop": [user.clone()] } });
        let exe = Path::new("/Applications/OpenPrompt.app/Contents/MacOS/OpenPrompt");
        let once = wire_events(root, Some(exe), WIRING);
        let twice = wire_events(once.clone(), Some(exe), WIRING);
        assert_eq!(once, twice, "installing again changes nothing");
        assert_eq!(twice["model"], "opus");
        let stop = twice["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert_eq!(stop[0], user);
        assert_eq!(
            stop[1]["hooks"][0]["command"],
            format!("\"{}\" {FLAG} done", exe.display())
        );
        assert_eq!(twice["hooks"]["PreToolUse"][0]["matcher"], "*");
        assert!(twice["hooks"]["Notification"][0].get("matcher").is_none());
        assert_eq!(twice["hooks"].as_object().unwrap().len(), WIRING.len());
        assert_eq!(installed_exe(&twice).as_deref(), exe.to_str());

        let removed = wire_events(twice, None, WIRING);
        assert_eq!(removed["hooks"], json!({ "Stop": [user] }));
        assert_eq!(installed_exe(&removed), None);
    }

    /// Windows wires only what Cursor skips, and an install from before -
    /// all seven events - is rewired down to that on the next start.
    #[test]
    fn windows_wires_nothing_cursor_would_run() {
        let exe = Path::new(r"C:\Apps\OpenPrompt\openprompt.exe");
        let old = wire_events(json!({}), Some(exe), WIRING);
        let only = wire_events(old.clone(), Some(exe), &[WIRING[4]]);
        assert_eq!(WIRING[4].0, "Notification");
        let events: Vec<&String> = only["hooks"].as_object().unwrap().keys().collect();
        assert_eq!(events, vec!["Notification"]);
        assert!(only != old, "the old seven are rewritten, not kept");
        assert_eq!(installed_exe(&only).as_deref(), exe.to_str());
        if cfg!(windows) {
            assert!(wired().iter().all(|(e, _, _)| CURSOR_SKIPS.contains(e)));
            assert_eq!(wire(old, Some(exe)), only);
        } else {
            assert_eq!(wired(), WIRING.to_vec());
        }
    }

    #[test]
    fn a_path_with_quotes_round_trips() {
        let exe = Path::new("/Users/a \"b\"/OpenPrompt");
        let root = wire(json!({}), Some(exe));
        assert_eq!(installed_exe(&root).as_deref(), exe.to_str());
    }

    #[test]
    fn spooled_events_parse_leniently() {
        let (at, ev) = parse(
            r#"{"e":"attention","at":5,"sessionId":"s1","transcriptPath":"/t.jsonl","message":"Claude needs your permission to use Bash","prompt":null}"#,
        )
        .unwrap();
        assert_eq!(at, 5);
        assert_eq!(ev.state, "attention");
        assert_eq!(ev.transcript_path, "/t.jsonl");
        assert_eq!(ev.prompt, "");
        assert!(parse("not json").is_none());
    }
}

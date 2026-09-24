//! Register the MCP server with the IDEs on this machine, once per IDE.
//!
//! One user-level entry per IDE, not a file in every repo: the server answers
//! only inside a monitored project (see the module docs above), so a workspace
//! OpenPrompt doesn't know gets a one-line "not a project" and nothing else.
//!
//! JSON configs (Cursor - which `cursor-agent` shares - VS Code, Antigravity)
//! are edited in place with a backup first, like the Claude Code hooks. Claude
//! Code and Codex are asked through their own `mcp add` / `mcp remove`, which
//! know their config's format and locking better than we do. An IDE that is
//! not installed is skipped, and one whose config we cannot read is reported,
//! never replaced.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::{FLAG, NAME};
use crate::store::now_ms;

/// Where `settings.ideIndex` lives; missing means on.
const SETTING: &str = "ideIndex";

enum How {
    /// A JSON file holding servers under `key`.
    Json {
        path: fn() -> Option<PathBuf>,
        key: &'static str,
        entry: fn(&str) -> Value,
    },
    /// A Codex `config.toml`, edited one table at a time.
    Toml { path: fn() -> Option<PathBuf> },
    /// The IDE's own CLI.
    Cli {
        bin: &'static str,
        add: fn(&str) -> Vec<String>,
        remove: &'static [&'static str],
        /// The command it has registered for us, read without starting it.
        registered: fn() -> Option<String>,
    },
}

struct Ide {
    id: &'static str,
    label: &'static str,
    how: How,
}

fn home() -> PathBuf {
    crate::paths::home_dir()
}

/// `path` when the folder the IDE keeps it in exists - the IDE is installed.
fn when_dir(path: PathBuf) -> Option<PathBuf> {
    path.parent().filter(|d| d.is_dir()).map(|_| path.clone())
}

fn vscode_user_dir() -> Option<PathBuf> {
    let dir = if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA")?)
            .join("Code")
            .join("User")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/Code/User")
    } else {
        home().join(".config/Code/User")
    };
    Some(dir)
}

fn plain_entry(exe: &str) -> Value {
    json!({ "command": exe, "args": [FLAG] })
}

fn typed_entry(exe: &str) -> Value {
    json!({ "type": "stdio", "command": exe, "args": [FLAG] })
}

const IDES: &[Ide] = &[
    Ide {
        id: "cursor",
        label: "Cursor",
        how: How::Json {
            path: || when_dir(home().join(".cursor").join("mcp.json")),
            key: "mcpServers",
            entry: plain_entry,
        },
    },
    Ide {
        id: "claude",
        label: "Claude Code",
        how: How::Cli {
            bin: "claude",
            add: |exe| {
                let entry = json!({ "type": "stdio", "command": exe, "args": [FLAG], "env": {} });
                ["mcp", "add-json", "--scope", "user", NAME]
                    .iter()
                    .map(|s| s.to_string())
                    .chain([entry.to_string()])
                    .collect()
            },
            remove: &["mcp", "remove", "--scope", "user", NAME],
            registered: || {
                let text = std::fs::read_to_string(home().join(".claude.json")).ok()?;
                let root: Value = serde_json::from_str(&text).ok()?;
                root["mcpServers"][NAME]["command"]
                    .as_str()
                    .map(str::to_string)
            },
        },
    },
    // Not `codex mcp add`: it rewrites the whole file, reordering tables and
    // reformatting values. Only our own table is touched here.
    Ide {
        id: "codex",
        label: "Codex",
        how: How::Toml {
            path: || when_dir(home().join(".codex").join("config.toml")),
        },
    },
    Ide {
        id: "vscode",
        label: "VS Code",
        how: How::Json {
            path: || when_dir(vscode_user_dir()?.join("mcp.json")),
            key: "servers",
            entry: typed_entry,
        },
    },
    Ide {
        id: "antigravity",
        label: "Antigravity",
        how: How::Json {
            path: || {
                when_dir(
                    home()
                        .join(".gemini")
                        .join("antigravity")
                        .join("mcp_config.json"),
                )
            },
            key: "mcpServers",
            entry: plain_entry,
        },
    },
    // The `agy` CLI keeps its own copy (`agy mcp add` writes both files).
    Ide {
        id: "antigravity-cli",
        label: "Antigravity CLI",
        how: How::Json {
            path: || {
                when_dir(
                    home()
                        .join(".gemini")
                        .join("config")
                        .join("mcp_config.json"),
                )
            },
            key: "mcpServers",
            entry: plain_entry,
        },
    },
];

/// `text` without our `[mcp_servers.<name>]` table or its subtables, every
/// other line as it was, line endings kept.
fn toml_without(text: &str, name: &str) -> String {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let head = format!("[mcp_servers.{name}]");
    let sub = format!("[mcp_servers.{name}.");
    let mut skipping = false;
    let kept: Vec<&str> = text
        .lines()
        .filter(|line| {
            let t = line.trim();
            if t.starts_with('[') {
                skipping = t == head || t.starts_with(&sub);
            }
            !skipping
        })
        .collect();
    let mut out = kept.join(nl);
    out.truncate(out.trim_end().len());
    if !out.is_empty() {
        out.push_str(nl);
    }
    out
}

/// `text` with our table at the end, pointing at `exe`.
fn toml_with(text: &str, name: &str, exe: &str) -> String {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = toml_without(text, name);
    if !out.is_empty() {
        out.push_str(nl);
    }
    // A literal string needs no escaping of a Windows path's backslashes.
    let command = if exe.contains('\'') {
        format!("\"{}\"", exe.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        format!("'{exe}'")
    };
    out.push_str(&format!(
        "[mcp_servers.{name}]{nl}command = {command}{nl}args = [\"{FLAG}\"]{nl}"
    ));
    out
}

/// `command` of `[mcp_servers.<name>]` in a Codex `config.toml`.
fn toml_command(text: &str, name: &str) -> Option<String> {
    let header = format!("[mcp_servers.{name}]");
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == header;
            continue;
        }
        if !inside {
            continue;
        }
        let Some(value) = line.strip_prefix("command").map(str::trim_start) else {
            continue;
        };
        let value = value.strip_prefix('=')?.trim();
        return Some(if let Some(v) = value.strip_prefix('\'') {
            v.trim_end_matches('\'').to_string() // literal string: as written
        } else {
            value
                .trim_matches('"')
                .replace("\\\\", "\\")
                .replace("\\\"", "\"")
        });
    }
    None
}

/// This copy of OpenPrompt, spelled the way every config gets it.
fn this_exe() -> Result<String, String> {
    std::env::current_exe()
        .map(|p| crate::paths::plain(&p.to_string_lossy()))
        .map_err(|e| e.to_string())
}

pub fn enabled() -> bool {
    enabled_in(&crate::store::read_store())
}

/// The switch, from a store already read.
pub fn enabled_in(store: &Value) -> bool {
    store["settings"][SETTING].as_bool().unwrap_or(true)
}

fn load(path: &Path) -> Result<Value, String> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(json!({})),
        // Comments or a typo: the user's file to fix, not ours to replace.
        Ok(text) => serde_json::from_str(&text)
            .map_err(|e| format!("{} is not plain JSON ({e}).", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(e.to_string()),
    }
}

/// A dated copy beside `path` before we change it (nothing to keep if empty).
fn backup(path: &Path) -> Result<(), String> {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 0) {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("bak");
        let copy = path.with_extension(format!("{ext}.openprompt-bak-{}", now_ms() / 1000));
        std::fs::copy(path, copy).map_err(|e| format!("Couldn't back up: {e}"))?;
    }
    Ok(())
}

fn backup_and_write(path: &Path, root: &Value) -> Result<(), String> {
    backup(path)?;
    let text = serde_json::to_string_pretty(root).map_err(|e| e.to_string())?;
    std::fs::write(path, text + "\n").map_err(|e| e.to_string())
}

/// `root` with our server set to `exe`, or removed with `None`.
fn with_server(mut root: Value, key: &str, entry: Option<Value>) -> Value {
    if !root.is_object() {
        root = json!({});
    }
    match entry {
        Some(e) => {
            if !root[key].is_object() {
                root[key] = json!({});
            }
            root[key][NAME] = e;
        }
        None => {
            // `get_mut`, not `root[key]`: indexing a missing key inserts a null.
            if let Some(servers) = root.get_mut(key).and_then(Value::as_object_mut) {
                servers.remove(NAME);
            }
        }
    }
    root
}

/// One IDE's state: found at all, and the command registered for us.
fn state(ide: &Ide) -> (bool, Option<String>) {
    match &ide.how {
        How::Json { path, key, .. } => match path() {
            Some(p) => {
                let cmd = load(&p)
                    .ok()
                    .and_then(|root| root[*key][NAME]["command"].as_str().map(str::to_string));
                (true, cmd)
            }
            None => (false, None),
        },
        How::Toml { path } => match path() {
            Some(p) => {
                let text = std::fs::read_to_string(p).unwrap_or_default();
                (true, toml_command(&text, NAME))
            }
            None => (false, None),
        },
        How::Cli {
            bin, registered, ..
        } => (crate::acp::locate(bin).is_some(), registered()),
    }
}

/// Register (`Some(exe)`) or remove (`None`) our server for one IDE.
fn apply(ide: &Ide, exe: Option<&str>) -> Result<(), String> {
    match &ide.how {
        How::Json { path, key, entry } => {
            let path = path().ok_or("not installed")?;
            let root = load(&path)?;
            let next = with_server(root.clone(), key, exe.map(entry));
            if next != root {
                backup_and_write(&path, &next)?;
            }
            Ok(())
        }
        How::Toml { path } => {
            let path = path().ok_or("not installed")?;
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(e.to_string()),
            };
            let next = match exe {
                Some(exe) => toml_with(&text, NAME, exe),
                None => toml_without(&text, NAME),
            };
            if next != text {
                backup(&path)?;
                std::fs::write(&path, next).map_err(|e| e.to_string())?;
            }
            Ok(())
        }
        How::Cli {
            bin,
            add,
            remove,
            registered,
        } => {
            let cli = crate::acp::locate(bin).ok_or("not installed")?;
            // Neither CLI replaces an entry in place, so a move is remove + add.
            if registered().is_some() {
                run(
                    &cli,
                    &remove.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                )?;
            }
            if let Some(exe) = exe {
                run(&cli, &add(exe))?;
            }
            Ok(())
        }
    }
}

fn run(cli: &str, args: &[String]) -> Result<(), String> {
    let mut cmd = crate::proc::command(cli);
    cmd.args(args);
    if let Some(path) = crate::acp::login_path() {
        cmd.env("PATH", path);
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let err = if err.trim().is_empty() {
        String::from_utf8_lossy(&out.stdout)
    } else {
        err
    };
    Err(crate::agents::truncate_chars(err.trim(), 200))
}

/// What Settings shows: the switch, and each installed IDE's registration.
pub fn status() -> Value {
    let exe = this_exe().unwrap_or_default();
    let ides: Vec<Value> = IDES
        .iter()
        .map(|ide| {
            let (found, cmd) = state(ide);
            json!({
                "id": ide.id,
                "label": ide.label,
                "found": found,
                "registered": cmd.is_some(),
                // Registered, but for another copy of OpenPrompt.
                "elsewhere": cmd.is_some_and(|c| !same_exe(&c, &exe)),
            })
        })
        .collect();
    json!({ "on": enabled(), "ides": ides })
}

fn same_exe(a: &str, b: &str) -> bool {
    let key = |s: &str| {
        let k = crate::paths::plain(s.trim()).replace('\\', "/");
        if cfg!(windows) {
            k.to_lowercase()
        } else {
            k
        }
    };
    key(a) == key(b)
}

/// Save the switch and register or remove the server everywhere it applies.
/// Each IDE's failure is reported beside it; one broken config doesn't stop
/// the others.
pub fn set(on: bool) -> Result<Value, String> {
    crate::store::update(|store| {
        store["settings"][SETTING] = json!(on);
        Ok(())
    })?;
    let exe = this_exe()?;
    let mut failed = vec![];
    for ide in IDES {
        let (found, cmd) = state(ide);
        if !found || (!on && cmd.is_none()) {
            continue;
        }
        if let Err(e) = apply(ide, on.then_some(exe.as_str())) {
            failed.push(json!({ "id": ide.id, "label": ide.label, "error": e }));
        }
    }
    let mut out = status();
    out["failed"] = json!(failed);
    Ok(out)
}

/// Startup: with the switch on, register every installed IDE that lacks the
/// server, and repoint entries left by another copy of OpenPrompt (it moved,
/// updated, or a dev build ran last).
pub fn ensure() {
    if !enabled() {
        return;
    }
    let Ok(exe) = this_exe() else { return };
    for ide in IDES {
        let (found, cmd) = state(ide);
        if !found || cmd.as_deref().is_some_and(|c| same_exe(c, &exe)) {
            continue;
        }
        if let Err(e) = apply(ide, Some(&exe)) {
            crate::paths::log_line(&format!("mcp: {} not registered: {e}", ide.label));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Our entry goes in and comes out; the user's servers are untouched.
    #[test]
    fn json_entry_round_trips_beside_the_users_servers() {
        let theirs = json!({ "mcpServers": { "github": { "command": "gh-mcp" } }, "other": 1 });
        let added = with_server(theirs.clone(), "mcpServers", Some(plain_entry("C:/op.exe")));
        assert_eq!(added["mcpServers"]["github"]["command"], "gh-mcp");
        assert_eq!(added["mcpServers"][NAME]["args"], json!([FLAG]));
        assert_eq!(added["other"], 1);
        assert_eq!(with_server(added, "mcpServers", None), theirs);
        // an empty file becomes a config holding just ours
        let fresh = with_server(json!({}), "servers", Some(typed_entry("/op")));
        assert_eq!(fresh["servers"][NAME]["type"], "stdio");
        // removing from a file without the key leaves it as it was
        assert_eq!(
            with_server(json!({ "x": 1 }), "servers", None),
            json!({ "x": 1 })
        );
    }

    /// Codex writes TOML; the registered command is read back from it.
    #[test]
    fn codex_toml_command_is_read_back() {
        let text = r#"
model = "gpt-5"
[mcp_servers.github]
command = "gh"
[mcp_servers.openprompt]
command = "C:\\Users\\me\\OpenPrompt\\openprompt.exe"
args = ["--openprompt-mcp"]
[projects.'C:\x']
trust_level = "trusted"
"#;
        assert_eq!(
            toml_command(text, NAME).as_deref(),
            Some(r"C:\Users\me\OpenPrompt\openprompt.exe")
        );
        assert_eq!(toml_command(text, "github").as_deref(), Some("gh"));
        assert_eq!(toml_command(text, "missing"), None);
        let literal = "[mcp_servers.openprompt]\ncommand = 'C:\\op.exe'\n";
        assert_eq!(toml_command(literal, NAME).as_deref(), Some(r"C:\op.exe"));
    }

    /// Our table goes in at the end and comes out again; every other line of
    /// the user's file - order, formatting, comments, line endings - stays.
    #[test]
    fn codex_table_round_trips_without_touching_the_rest() {
        let theirs = "model = \"gpt-5\"\r\n# my servers\r\n[mcp_servers.github]\r\n\
                      command = \"gh\"\r\nstartup_timeout_sec = 120\r\n";
        let exe = r"C:\Users\me\OpenPrompt\openprompt.exe";
        let added = toml_with(theirs, NAME, exe);
        assert!(added.starts_with(theirs), "{added}");
        assert_eq!(toml_command(&added, NAME).as_deref(), Some(exe));
        assert!(!added.replace("\r\n", "").contains('\n'), "CRLF kept");
        assert_eq!(toml_without(&added, NAME), theirs);
        // re-adding replaces rather than duplicates, subtables included
        let with_env = added + "[mcp_servers.openprompt.env]\r\nX = \"1\"\r\n";
        let moved = toml_with(&with_env, NAME, "/new/op");
        assert_eq!(
            moved.matches("[mcp_servers.openprompt").count(),
            1,
            "{moved}"
        );
        assert_eq!(toml_command(&moved, NAME).as_deref(), Some("/new/op"));
        // a new file holds just our table
        assert!(toml_with("", NAME, "/op").starts_with("[mcp_servers.openprompt]\n"));
    }

    #[test]
    fn exe_paths_compare_by_spelling() {
        assert!(same_exe(r"\\?\C:\a\op.exe", "C:/a/op.exe") || !cfg!(windows));
        assert!(!same_exe("/a/op", "/b/op"));
    }
}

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
    /// A file written beside the server entry and removed with it.
    companion: Option<Companion>,
}

/// Text an IDE reads on its own, to point its model at the server.
struct Companion {
    path: fn() -> Option<PathBuf>,
    text: &'static str,
    /// The file is the user's too (a global `AGENTS.md` / `GEMINI.md`): ours
    /// is a fenced block inside it, and their text stays as they wrote it.
    shared: bool,
}

/// Around our block in a shared instructions file.
const BLOCK_START: &str = "<!-- openprompt:start -->";
const BLOCK_END: &str = "<!-- openprompt:end -->";

/// Codex and Antigravity don't show a model an MCP server's instructions
/// either, and each reads global rules from a file of its own - Codex's
/// `~/.codex/AGENTS.md`, Antigravity's (IDE and `agy`) `~/.gemini/config/GEMINI.md`.
/// Without this, Antigravity asked for "my name from notes" searched the whole
/// disk for note files and read unrelated ones. These clients only read the
/// tool descriptions once a tool is loaded, so the cross-folder rule - look in
/// the project's other folders before inventing what is there - lives here.
const GLOBAL_RULES: &str = "## OpenPrompt

In a folder that belongs to an OpenPrompt project, the `openprompt` MCP server holds the project's context, kept outside the repo. A project can span several folders - a frontend and its backend are often separate folders, and each is a workspace of its own:

- `project_context`: the project's goal and instructions, every folder of it, the notes the user wrote in OpenPrompt, and where the work left off. Pass `focus` - the task in a few words - to get only the part that task is about.
- `search_project`: a search across every folder of the project, plus past prompts, notes and agent transcripts; `detail: \"paths\"` says just where things are.
- `read_project`: the exact lines of one file, prompt or note a search pointed at.

Pass your workspace's absolute path as `folder` on every call.

At the start of a task, call `project_context` once: it says whether this workspace is one folder of a larger project. When the task touches code that is not in this workspace - an API or server it calls, routes, models, shared types or config - find it with `search_project` before writing anything; never invent endpoints or types you cannot see. When the user mentions their notes, saved context or earlier work, call `project_context` first. OpenPrompt notes are not files on disk: do not search the disk or read unrelated files for them. If these tools are listed as deferred, load them before use. Outside an OpenPrompt project they say so; carry on without them.";

/// VS Code hands a model an MCP server's tools by name only - they sit in a
/// "load before use" list behind its tool search - and drops the server's own
/// instructions, while Copilot tells the model its "notes" live in its own
/// `/memories/`. Asked for a name kept in an OpenPrompt note, it searched
/// there and gave up. A user-profile instructions file applying to every chat
/// (outside any repo) is how the model learns the tools exist.
const VSCODE_INSTRUCTIONS: &str = "---
description: 'OpenPrompt: the notes, instructions and saved context of the project, and a search across all of its folders'
applyTo: '**'
---
OpenPrompt keeps this project's context outside the repo and serves it through the `openprompt` MCP server's tools. They may be listed as deferred tools (names ending in `project_context`, `search_project` and `read_project`) - load them before use. A project can span several folders: a frontend and its backend are often separate folders, and this workspace may be only one of them.

- `project_context`: the project's goal and instructions, every folder of it, the notes the user wrote in OpenPrompt, and where the work left off. Pass `focus` - the task in a few words - to get only the part that task is about. Read it when the user mentions their notes, saved context or earlier work - OpenPrompt notes are not in `/memories/` or in any file, so don't search the workspace for them.
- `search_project`: search every folder of the project, plus past prompts, notes and agent transcripts, for code or earlier work - including folders outside this workspace. `detail: \"paths\"` says just where things are.
- `read_project`: the exact lines of one file, prompt or note a search pointed at.

Pass the workspace's absolute path as `folder` on every call. At the start of a task, call `project_context` once to learn whether this workspace is one folder of a larger project. When the task touches code that is not in this workspace - an API or server it calls, routes, models, shared types or config - find it with `search_project` before writing anything; never invent endpoints or types you cannot see.

Outside a project OpenPrompt monitors, the tools say so; carry on without them.
";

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

/// Global rules for the Antigravity IDE and the `agy` CLI alike (checked:
/// `agy` reads this file, and the IDE's config root is `~/.gemini/config`).
const ANTIGRAVITY_RULES: Companion = Companion {
    path: || when_dir(home().join(".gemini").join("config").join("GEMINI.md")),
    text: GLOBAL_RULES,
    shared: true,
};

const IDES: &[Ide] = &[
    Ide {
        id: "cursor",
        label: "Cursor",
        how: How::Json {
            path: || when_dir(home().join(".cursor").join("mcp.json")),
            key: "mcpServers",
            entry: plain_entry,
        },
        companion: None,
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
        companion: None,
    },
    // Not `codex mcp add`: it rewrites the whole file, reordering tables and
    // reformatting values. Only our own table is touched here.
    Ide {
        id: "codex",
        label: "Codex",
        how: How::Toml {
            path: || when_dir(home().join(".codex").join("config.toml")),
        },
        companion: Some(Companion {
            path: || when_dir(home().join(".codex").join("AGENTS.md")),
            text: GLOBAL_RULES,
            shared: true,
        }),
    },
    Ide {
        id: "vscode",
        label: "VS Code",
        how: How::Json {
            path: || when_dir(vscode_user_dir()?.join("mcp.json")),
            key: "servers",
            entry: typed_entry,
        },
        companion: Some(Companion {
            path: || {
                let user = vscode_user_dir().filter(|d| d.is_dir())?;
                Some(user.join("prompts").join("openprompt.instructions.md"))
            },
            text: VSCODE_INSTRUCTIONS,
            shared: false,
        }),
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
        companion: Some(ANTIGRAVITY_RULES),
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
        companion: Some(ANTIGRAVITY_RULES),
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
    crate::paths::stable_exe()
        .map(|p| crate::paths::plain(&p.to_string_lossy()))
        .map_err(|e| e.to_string())
}

/// Where the IDEs' copy of the server lives on Windows.
fn server_copy() -> PathBuf {
    crate::paths::app_data_dir()
        .join("bin")
        .join("openprompt-mcp.exe")
}

/// The binary MCP clients run: on Windows a copy of this one, once
/// [`refresh_server_copy`] has made it; this one otherwise.
pub fn server_exe() -> String {
    let copy = server_copy();
    if cfg!(windows) && copy.is_file() {
        return crate::paths::plain(&copy.to_string_lossy());
    }
    this_exe().unwrap_or_default()
}

/// Bring the Windows copy of the server up to date with this build, and say
/// what to register.
///
/// An IDE keeps its MCP server running for as long as it is open, and Windows
/// will not replace a running .exe: pointed at the app itself, the IDEs held
/// `target\debug\openprompt.exe` so `tauri dev` could not rebuild it, and would
/// have held an installed app against its own update. The copy has the same
/// lock, but a running file can still be renamed: the old copy moves aside
/// (its servers keep running from there until the IDE restarts them) and the
/// new one takes its name. Leftovers go once nothing runs them.
fn refresh_server_copy() -> Result<String, String> {
    let src = std::env::current_exe().map_err(|e| e.to_string())?;
    if !cfg!(windows) {
        return this_exe(); // nothing locks a running binary elsewhere
    }
    let dest = server_copy();
    let dir = dest.parent().ok_or("no folder for the server copy")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // copies moved aside by earlier refreshes, once no IDE runs them
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().ends_with(".old") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let meta = std::fs::metadata(&src).map_err(|e| e.to_string())?;
    let built = meta.modified().ok();
    let current =
        std::fs::metadata(&dest).is_ok_and(|d| d.len() == meta.len() && d.modified().ok() == built);
    if !current {
        if dest.exists() && std::fs::remove_file(&dest).is_err() {
            let aside = dir.join(format!("openprompt-mcp.{}.old", now_ms()));
            std::fs::rename(&dest, aside).map_err(|e| e.to_string())?;
        }
        // Whole or not at all: an IDE starting the server mid-copy must not
        // find half a file.
        let tmp = dest.with_extension("exe.tmp");
        std::fs::copy(&src, &tmp).map_err(|e| e.to_string())?;
        if let Some(t) = built {
            let f = std::fs::OpenOptions::new()
                .write(true)
                .open(&tmp)
                .map_err(|e| e.to_string())?;
            f.set_modified(t).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    }
    Ok(crate::paths::plain(&dest.to_string_lossy()))
}

/// What a user is told when this copy cannot be the server IDEs run.
const MOVE_TO_APPLICATIONS: &str = "OpenPrompt is running from a temporary location (opened \
     straight from Downloads or from its disk image), so your IDEs could not start it again \
     after it quits. Move OpenPrompt to Applications and open it from there.";

/// Why the IDEs cannot be pointed at `exe`, on macOS: the app was started
/// where Gatekeeper moved it (App Translocation: a random read-only path, gone
/// once the app quits) or from its mounted disk image (gone once ejected).
/// Registered there, every IDE would lose the server at its next restart.
/// Elsewhere the path is stable - Windows registers a copy in the app's data
/// folder - so nothing stands in the way.
pub fn exe_problem(exe: &str) -> Option<&'static str> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    temporary_location(exe, |volume| {
        // a disk image's window shows a link to /Applications to drag onto
        Path::new(volume).join("Applications").is_symlink()
    })
}

/// [`exe_problem`] for any OS's spelling, `disk_image` saying whether a
/// `/Volumes/<name>` is one. Split out so it is tested everywhere.
fn temporary_location(exe: &str, disk_image: impl Fn(&str) -> bool) -> Option<&'static str> {
    if exe.contains("/AppTranslocation/") {
        return Some(MOVE_TO_APPLICATIONS);
    }
    let volume = exe.strip_prefix("/Volumes/")?.split('/').next()?;
    disk_image(&format!("/Volumes/{volume}")).then_some(MOVE_TO_APPLICATIONS)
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
/// Register (`Some(exe)`) or remove (`None`) our server - and its companion
/// file - for one IDE.
fn apply(ide: &Ide, exe: Option<&str>) -> Result<(), String> {
    apply_server(ide, exe)?;
    apply_companion(ide, exe.is_some())
}

/// Write or remove the IDE's companion file, if it has one.
fn apply_companion(ide: &Ide, on: bool) -> Result<(), String> {
    let Some(c) = &ide.companion else {
        return Ok(());
    };
    let Some(path) = (c.path)() else {
        return Ok(());
    };
    if c.shared {
        write_block(&path, on.then_some(c.text))
    } else {
        write_companion(&path, on.then_some(c.text))
    }
}

/// `text` as our fenced block in the file at `path` - added at the end,
/// updated where it stands - or the block taken out with `None`, deleting the
/// file only if nothing of the user's is left in it.
fn write_block(path: &Path, text: Option<&str>) -> Result<(), String> {
    let cur = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    let next = match text {
        Some(text) => block_in(&cur, text),
        None => block_out(&cur),
    };
    if next == cur {
        return Ok(());
    }
    if next.trim().is_empty() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, next).map_err(|e| e.to_string())
}

/// Where our block sits in `text`: its start and just past its end marker.
fn block_span(text: &str) -> Option<(usize, usize)> {
    let start = text.find(BLOCK_START)?;
    let end = text[start..]
        .find(BLOCK_END)
        .map(|e| start + e + BLOCK_END.len())
        .unwrap_or(text.len());
    Some((start, end))
}

fn block_in(cur: &str, text: &str) -> String {
    let block = format!("{BLOCK_START}\n{text}\n{BLOCK_END}");
    match block_span(cur) {
        Some((start, end)) => format!("{}{block}{}", &cur[..start], &cur[end..]),
        None if cur.trim().is_empty() => format!("{block}\n"),
        None => {
            let sep = if cur.ends_with('\n') { "\n" } else { "\n\n" };
            format!("{cur}{sep}{block}\n")
        }
    }
}

fn block_out(cur: &str) -> String {
    let Some((start, end)) = block_span(cur) else {
        return cur.to_string();
    };
    let before = cur[..start].trim_end();
    let after = cur[end..].trim_start_matches(['\r', '\n']);
    match (before.is_empty(), after.is_empty()) {
        (true, _) => after.to_string(),
        (false, true) => format!("{before}\n"),
        (false, false) => format!("{before}\n\n{after}"),
    }
}

/// `text` at `path` (its folder created), or the file gone with `None`.
/// Nothing is written when it already reads `text`.
fn write_companion(path: &Path, text: Option<&str>) -> Result<(), String> {
    match text {
        Some(text) => {
            if std::fs::read_to_string(path).is_ok_and(|cur| cur == text) {
                return Ok(());
            }
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            std::fs::write(path, text).map_err(|e| e.to_string())
        }
        None => match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        },
    }
}

fn apply_server(ide: &Ide, exe: Option<&str>) -> Result<(), String> {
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
    let exe = server_exe();
    let seen = super::activity();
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
                // Its agents' last connection and call, from the server itself:
                // registered is not the same as reaching it.
                "seen": seen.get(ide.id),
            })
        })
        .collect();
    json!({ "on": enabled(), "ides": ides, "problem": exe_problem(&exe) })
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
    if on {
        if let Some(why) = exe_problem(&this_exe()?) {
            return Err(why.to_string());
        }
    }
    crate::store::update(|store| {
        store["settings"][SETTING] = json!(on);
        Ok(())
    })?;
    let exe = refresh_server_copy()?;
    let mut failed = vec![];
    for ide in IDES {
        let (found, cmd) = state(ide);
        if !found {
            continue;
        }
        let done = if on {
            apply(ide, Some(&exe))
        } else if cmd.is_some() {
            apply(ide, None)
        } else {
            // Nothing registered, but a companion left behind still goes.
            apply_companion(ide, false)
        };
        if let Err(e) = done {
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
    let exe = match refresh_server_copy() {
        Ok(exe) => exe,
        Err(e) => {
            // Registering the app itself still works; it just holds the exe.
            crate::paths::log_line(&format!("mcp: server copy not refreshed: {e}"));
            let Ok(exe) = this_exe() else { return };
            exe
        }
    };
    // Leave the IDEs on the path they have rather than one that will vanish.
    if let Some(why) = exe_problem(&exe) {
        crate::paths::log_line(&format!("mcp: not registering {exe}: {why}"));
        return;
    }
    for ide in IDES {
        let (found, cmd) = state(ide);
        if !found {
            continue;
        }
        // Registered for this copy already: only the companion may be missing
        // (installs from before there was one) or out of date.
        let done = if cmd.as_deref().is_some_and(|c| same_exe(c, &exe)) {
            apply_companion(ide, true)
        } else {
            apply(ide, Some(&exe))
        };
        if let Err(e) = done {
            crate::paths::log_line(&format!("mcp: {} not registered: {e}", ide.label));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A macOS app run from where Gatekeeper moved it, or from its disk image,
    /// is not a path to give an IDE; an installed one is.
    #[test]
    fn temporary_app_locations_are_refused() {
        let dmg = |v: &str| v == "/Volumes/OpenPrompt";
        let translocated = "/private/var/folders/x/T/AppTranslocation/1A2B/d/OpenPrompt.app/Contents/MacOS/openprompt";
        assert!(temporary_location(translocated, dmg).is_some());
        assert!(temporary_location(
            "/Volumes/OpenPrompt/OpenPrompt.app/Contents/MacOS/openprompt",
            dmg
        )
        .is_some());
        // an app installed on an external drive is fine
        assert!(temporary_location(
            "/Volumes/Work/Apps/OpenPrompt.app/Contents/MacOS/openprompt",
            dmg
        )
        .is_none());
        assert!(temporary_location(
            "/Applications/OpenPrompt.app/Contents/MacOS/openprompt",
            dmg
        )
        .is_none());
        assert!(
            temporary_location(r"C:\Users\me\.openprompt\bin\openprompt-mcp.exe", dmg).is_none()
        );
        if !cfg!(target_os = "macos") {
            assert!(
                exe_problem(translocated).is_none(),
                "only macOS translocates"
            );
        }
    }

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

    /// VS Code's instructions file goes in beside the server and out with it,
    /// and says what VS Code will not: which tools, and that notes live there.
    #[test]
    fn companion_file_is_written_and_removed() {
        let dir = std::env::temp_dir().join(format!("op-companion-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("prompts").join("openprompt.instructions.md");
        write_companion(&file, Some(VSCODE_INSTRUCTIONS)).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), VSCODE_INSTRUCTIONS);
        write_companion(&file, Some(VSCODE_INSTRUCTIONS)).unwrap(); // idempotent
        write_companion(&file, None).unwrap();
        assert!(!file.exists());
        write_companion(&file, None).unwrap(); // already gone is fine
        let _ = std::fs::remove_dir_all(&dir);

        // applies to every chat, and names the tools and the notes
        assert!(VSCODE_INSTRUCTIONS.starts_with(
            "---
"
        ));
        assert!(VSCODE_INSTRUCTIONS.contains("applyTo: '**'"));
        for word in ["project_context", "search_project", "notes", "/memories/"] {
            assert!(VSCODE_INSTRUCTIONS.contains(word), "{word}");
        }
    }

    /// A global rules file keeps the user's own rules; our block goes in once,
    /// is updated in place, and comes out leaving their text as it was.
    #[test]
    fn global_rules_block_keeps_the_users_rules() {
        let theirs = "# My rules\n\nAlways use pnpm.\n";
        let added = block_in(theirs, GLOBAL_RULES);
        assert!(added.starts_with(theirs), "{added}");
        assert!(added.contains(BLOCK_START));
        assert!(added.contains("OpenPrompt notes are not files on disk"));
        assert_eq!(block_in(&added, GLOBAL_RULES), added, "idempotent");
        let stale = added.replace("carry on without them", "old wording");
        assert_eq!(block_in(&stale, GLOBAL_RULES), added, "updated in place");
        assert_eq!(block_out(&added), theirs, "removal restores their file");
        // a file that held only our block ends up empty (write_block deletes it)
        assert!(block_out(&block_in("", GLOBAL_RULES)).trim().is_empty());
        assert_eq!(
            block_out(theirs),
            theirs,
            "nothing of ours, nothing changes"
        );

        let dir = std::env::temp_dir().join(format!("op-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("GEMINI.md");
        write_block(&file, Some(GLOBAL_RULES)).unwrap();
        assert!(std::fs::read_to_string(&file)
            .unwrap()
            .contains("project_context"));
        write_block(&file, None).unwrap();
        assert!(!file.exists(), "a file that was only ours goes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exe_paths_compare_by_spelling() {
        assert!(same_exe(r"\\?\C:\a\op.exe", "C:/a/op.exe") || !cfg!(windows));
        assert!(!same_exe("/a/op", "/b/op"));
    }
}

//! Agent Client Protocol (JSON-RPC on stdio) for local CLI agents.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
#[cfg(any(unix, windows))]
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// Whole conversation budget; wedged-agent ceiling, not an expected wait.
const TIMEOUT: Duration = Duration::from_secs(120);

/// Budget for an Agent Mode sub-task.
const TASK_TIMEOUT: Duration = Duration::from_secs(900);

/// Budget for one Connect handshake against a resolved binary - long enough for a
/// slow agent, short enough that a wedged one errors instead of looking hung.
const HANDSHAKE: Duration = Duration::from_secs(60);

/// Budget for "list your models" - a catalog fetch, paid once per Connect.
const MODELS_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a blocking wait may sleep before it re-checks [`aborted`].
const ABORT_POLL: Duration = Duration::from_millis(250);

/// Raised by Agent Mode's Stop. Every loop that can block on an agent polls it,
/// so cancelling kills the work instead of waiting out a 15-minute budget.
static ABORT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Stop every in-flight agent call as soon as it next looks up.
pub fn abort_now() {
    ABORT.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Clear the signal before starting fresh work.
pub fn clear_abort() {
    ABORT.store(false, std::sync::atomic::Ordering::SeqCst);
}

pub fn aborted() -> bool {
    ABORT.load(std::sync::atomic::Ordering::SeqCst)
}

/// The error every aborted call returns; `is_cancel` recognises it downstream.
pub const CANCELLED: &str = "Cancelled";

pub fn is_cancel(err: &str) -> bool {
    err == CANCELLED
}

/// A running agent process and the framing around its stdio.
struct Conn {
    child: Child,
    stdin: ChildStdin,
    /// `Ok` = a stdout line (one JSON-RPC message), `Err` = a stderr line.
    rx: Receiver<Result<String, String>>,
    /// Last stderr line; useful when the agent dies at startup.
    stderr: String,
    id: i64,
    /// Agent text accumulated from message updates since [`Conn::take_text`].
    text: String,
    /// True once the agent reports an idle state (protocol v2 completion).
    idle: bool,
    /// Approve permission requests (Agent Mode only).
    allow: bool,
    input_tokens: u64,
    output_tokens: u64,
}

impl Drop for Conn {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Directories found to hold a CLI only after it was installed (npm's global
/// prefix, asked of npm itself). Kept beside the known ones for this run.
static LEARNED_DIRS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// npm's global prefix when `~/.npmrc` moves it off the default - the usual cure
/// for `EACCES` on `npm install -g`, and a place no GUI PATH ever names.
fn npmrc_prefix(text: &str, home: &Path) -> Option<PathBuf> {
    let value = text.lines().find_map(|line| {
        let line = line.trim();
        if line.starts_with(';') || line.starts_with('#') {
            return None;
        }
        let (key, value) = line.split_once('=')?;
        (key.trim() == "prefix").then(|| value.trim().trim_matches(['"', '\'']).to_string())
    })?;
    let home_str = home.to_string_lossy();
    let expanded = match value.strip_prefix('~') {
        Some(rest) => format!("{home_str}{rest}"),
        None => value
            .replace("${HOME}", &home_str)
            .replace("$HOME", &home_str)
            .replace("${USERPROFILE}", &home_str),
    };
    let path = PathBuf::from(expanded);
    path.is_absolute().then_some(path)
}

/// Every `bin` under an nvm root: the default alias's version first, then
/// newest first. `read_dir` order is arbitrary, and the first match on PATH is
/// the one that runs - an old Node there runs an old CLI.
#[cfg(unix)]
fn nvm_bin_dirs(root: &Path) -> Vec<PathBuf> {
    let numbers = |s: &str| -> Vec<u64> {
        s.trim()
            .trim_start_matches('v')
            .split('.')
            .map_while(|p| p.parse().ok())
            .collect()
    };
    let mut versions: Vec<(Vec<u64>, PathBuf)> = std::fs::read_dir(root.join("versions/node"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| {
            (
                numbers(&e.file_name().to_string_lossy()),
                e.path().join("bin"),
            )
        })
        .collect();
    versions.sort_by(|a, b| b.0.cmp(&a.0));
    // `alias/default` is "24", "v24.11.1", or a name (`lts/*`, `node`); a name
    // has no numbers and leaves newest-first standing.
    let default = std::fs::read_to_string(root.join("alias/default"))
        .map(|s| numbers(&s))
        .unwrap_or_default();
    if !default.is_empty() {
        versions.sort_by_key(|(v, _)| !v.starts_with(&default));
    }
    versions.into_iter().map(|(_, dir)| dir).collect()
}

/// Where Unix agent CLIs actually land, whether or not any PATH names it.
///
/// A Finder / GNOME app is started with `/usr/bin:/bin:/usr/sbin:/sbin`. Every
/// directory below is one an installer or a Node version manager writes to and
/// then adds to PATH in `~/.zshrc` / `~/.bashrc` - which that app never reads.
/// This list is what made the same build find Claude on one Mac and not the
/// next: the first had it under a directory named here, the second did not.
#[cfg(unix)]
fn unix_candidate_dirs(home: &Path, env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let set = |key: &str| env(key).filter(|v| !v.trim().is_empty()).map(PathBuf::from);
    let mut dirs = vec![
        // Vendor installers: Claude's native one, cursor-agent, agy.
        home.join(".local/bin"),
        home.join("bin"),
        // `claude migrate-installer` puts Claude here behind a shell *alias*,
        // so it is on nobody's PATH, the user's own terminal included.
        home.join(".claude/local"),
        // Antigravity appends this to ~/.zshrc when the app is installed.
        home.join(".antigravity/antigravity/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/opt/local/bin"),
        PathBuf::from("/snap/bin"),
        PathBuf::from("/home/linuxbrew/.linuxbrew/bin"),
        home.join(".linuxbrew/bin"),
    ];
    // npm's global prefix, when it isn't Node's own directory.
    let npmrc = std::fs::read_to_string(home.join(".npmrc"))
        .ok()
        .and_then(|text| npmrc_prefix(&text, home));
    for prefix in set("NPM_CONFIG_PREFIX").into_iter().chain(npmrc) {
        dirs.push(prefix.join("bin"));
    }
    dirs.push(home.join(".npm-global/bin"));
    dirs.push(home.join(".npm-packages/bin"));
    // Other package managers' global bins.
    dirs.extend(set("PNPM_HOME"));
    dirs.push(home.join("Library/pnpm"));
    dirs.push(home.join(".local/share/pnpm"));
    dirs.push(home.join(".yarn/bin"));
    dirs.push(home.join(".config/yarn/global/node_modules/.bin"));
    dirs.extend(set("BUN_INSTALL").map(|d| d.join("bin")));
    dirs.push(home.join(".bun/bin"));
    // Node version managers. Their shims are how `npm` and every npm-installed
    // CLI are reached, and none of them is on a GUI PATH.
    dirs.extend(set("VOLTA_HOME").map(|d| d.join("bin")));
    dirs.push(home.join(".volta/bin"));
    dirs.push(home.join(".asdf/shims"));
    dirs.push(home.join(".local/share/mise/shims"));
    dirs.push(home.join(".nodenv/shims"));
    dirs.push(home.join(".fnm/aliases/default/bin"));
    dirs.push(home.join(".local/share/fnm/aliases/default/bin"));
    dirs.push(home.join("Library/Application Support/fnm/aliases/default/bin"));
    dirs.extend(set("N_PREFIX").map(|d| d.join("bin")));
    dirs.push(home.join("n/bin"));
    let nvm_roots = set("NVM_DIR")
        .into_iter()
        .chain([home.join(".nvm"), home.join(".config/nvm")]);
    for root in nvm_roots {
        dirs.extend(nvm_bin_dirs(&root));
    }
    // Nix.
    dirs.push(home.join(".nix-profile/bin"));
    dirs.push(PathBuf::from("/nix/var/nix/profiles/default/bin"));
    dirs.push(PathBuf::from("/run/current-system/sw/bin"));
    dirs
}

#[cfg(unix)]
fn extra_unix_path_dirs() -> Vec<PathBuf> {
    let learned = LEARNED_DIRS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    unix_candidate_dirs(&crate::paths::home_dir(), &|key| std::env::var(key).ok())
        .into_iter()
        .chain(learned)
        .filter(|d| d.is_dir())
        .collect()
}

/// Where Windows agent CLIs land that the registry `PATH` may not name: npm's
/// global shims, the vendor installers' folder, and the other package managers.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_candidate_dirs(home: &Path, env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let set = |key: &str| env(key).filter(|v| !v.trim().is_empty()).map(PathBuf::from);
    let mut dirs = Vec::new();
    // On Windows npm links global commands into the prefix itself, not `bin`.
    let npmrc = std::fs::read_to_string(home.join(".npmrc"))
        .ok()
        .and_then(|text| npmrc_prefix(&text, home));
    dirs.extend(set("NPM_CONFIG_PREFIX"));
    dirs.extend(npmrc);
    dirs.extend(set("APPDATA").map(|d| d.join("npm")));
    dirs.push(home.join(".local").join("bin"));
    dirs.push(home.join(".claude").join("local"));
    dirs.extend(set("PNPM_HOME"));
    if let Some(local) = set("LOCALAPPDATA") {
        dirs.push(local.join("pnpm"));
        dirs.push(local.join("Volta").join("bin"));
        dirs.push(local.join("Microsoft").join("WinGet").join("Links"));
    }
    dirs.push(home.join(".bun").join("bin"));
    dirs.push(home.join("scoop").join("shims"));
    dirs.extend(set("NVM_SYMLINK"));
    dirs.extend(set("ProgramFiles").map(|d| d.join("nodejs")));
    dirs
}

/// Merge the PATH a GUI process was launched with, each PATH a shell reported,
/// and the directories Unix installers actually write to.
#[cfg(unix)]
fn compose_unix_login_path(inherited: &str, shells: &[Option<String>]) -> String {
    let mut merged: Vec<String> = std::env::split_paths(inherited)
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|d| !d.is_empty())
        .collect();
    let push = |merged: &mut Vec<String>, dir: String| {
        if !dir.is_empty() && !merged.iter().any(|d| d == &dir) {
            merged.push(dir);
        }
    };
    for shell in shells.iter().flatten() {
        for dir in std::env::split_paths(shell) {
            push(&mut merged, dir.to_string_lossy().into_owned());
        }
    }
    for dir in extra_unix_path_dirs().into_iter().chain(own_path_dirs()) {
        push(&mut merged, dir.to_string_lossy().into_owned());
    }
    merged.join(":")
}

/// OpenPrompt's own Node.js and what its npm installed, for the end of the
/// PATH. Last on purpose: they stand in on a machine with no Node, and a Node
/// the user has - or installs later - is found first.
fn own_path_dirs() -> Vec<PathBuf> {
    let node = crate::node::installed().and_then(|node| node.parent().map(Path::to_path_buf));
    std::iter::once(crate::node::npm_bin_dir())
        .chain(node)
        .filter(|d| d.is_dir())
        .collect()
}

/// What a shell printed between our markers. Everything around them - a motd,
/// a prompt theme, a `fortune` - is the rc file talking and is ignored.
#[cfg(unix)]
fn marked_path(output: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(output);
    let start = text.rfind("<op>")? + 4;
    let rest = &text[start..];
    let path = rest[..rest.find("</op>")?].trim();
    (!path.is_empty()).then(|| path.to_string())
}

/// The user's shell: `$SHELL`, else the platform default when it is there.
#[cfg(unix)]
fn user_shell() -> Option<String> {
    std::env::var("SHELL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            let default = if cfg!(target_os = "macos") {
                "/bin/zsh"
            } else {
                "/bin/bash"
            };
            Path::new(default).is_file().then(|| default.to_string())
        })
}

/// The PATH the user's shell ends up with, or `None` when the shell is one we
/// can't ask, or it didn't answer within `budget`.
///
/// Asked twice by [`compute_login_path`]. A login shell (`-l`) reads
/// `.zprofile` / `.bash_profile`. An interactive one (`-i`) also reads
/// `.zshrc` / `.bashrc`, which is where nvm, bun, pnpm and most vendor
/// installers put their `export PATH=` - and where most Linux `.bashrc` files
/// return early unless the shell is interactive.
///
/// Three things keep an rc file from wedging the app, which is why interactive
/// was dropped once before:
/// - a hard `budget`, after which the shell's whole process group is killed;
/// - the answer is read as it arrives, so a background job the rc file started
///   that keeps stdout open, or one that fills the pipe, can't hold the wait;
/// - `setsid`: with no controlling terminal an interactive shell can't stop
///   itself waiting for the foreground, or take the terminal `tauri dev` runs in.
#[cfg(unix)]
fn ask_shell_path(shell: &str, interactive: bool, budget: Duration) -> Option<String> {
    use std::io::Read;
    use std::os::unix::process::CommandExt;

    let name = Path::new(shell).file_name()?.to_str()?.to_string();
    let script = match name.as_str() {
        "zsh" | "bash" => "printf '<op>%s</op>' \"$PATH\"",
        "sh" | "dash" | "ksh" if !interactive => "printf '<op>%s</op>' \"$PATH\"",
        // fish keeps PATH as a list; installers add to it with `fish_add_path`.
        "fish" => "printf '<op>%s</op>' (string join : $PATH)",
        _ => return None,
    };
    let mut cmd = Command::new(shell);
    cmd.arg("-l");
    if interactive {
        cmd.arg("-i");
    }
    cmd.arg("-c")
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env("TERM", "dumb")
        // For an rc file that wants to stay quiet for a tool: the same idea as
        // VS Code's VSCODE_RESOLVING_ENVIRONMENT.
        .env("OPENPROMPT_RESOLVING_ENVIRONMENT", "1")
        // oh-my-zsh: don't stop to offer an update; don't start tmux.
        .env("DISABLE_AUTO_UPDATE", "true")
        .env("ZSH_TMUX_AUTOSTART", "false");
    // SAFETY: `setsid` is async-signal-safe and touches nothing of ours.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = stdout.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + budget;
    let mut seen: Vec<u8> = Vec::new();
    let found = loop {
        if let Some(path) = marked_path(&seen) {
            break Some(path);
        }
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(chunk) => seen.extend(chunk),
            // Out of time, or the shell closed stdout without answering.
            Err(_) => break None,
        }
    };
    // The session leader's pid is its process group: this takes whatever the
    // rc file left running with it.
    // SAFETY: plain syscall on a pid we own.
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
    found
}

/// The `PATH` a GUI process doesn't inherit.
///
/// Finder / GNOME / KDE start an app with the system PATH and never source a
/// shell rc file, so cursor-agent / agy / everything under nvm is invisible to
/// it. Same merge as Windows: keep what we were launched with, add what the
/// user's shell reports (login and interactive, asked side by side), and always
/// append the directories the installers actually use - so a shell that is
/// slow, exotic or broken still leaves the known places covered.
#[cfg(unix)]
fn compute_login_path() -> Option<String> {
    let inherited = std::env::var("PATH").unwrap_or_default();
    let (login, interactive) = match user_shell() {
        Some(shell) => std::thread::scope(|s| {
            let interactive = s.spawn(|| ask_shell_path(&shell, true, Duration::from_secs(5)));
            let login = ask_shell_path(&shell, false, Duration::from_secs(4));
            (login, interactive.join().ok().flatten())
        }),
        None => (None, None),
    };
    let merged = compose_unix_login_path(&inherited, &[login, interactive]);
    (!merged.is_empty()).then_some(merged)
}

/// The `PATH` this process was *not* started with.
///
/// The Windows half of the problem above. An installer that appends to `PATH`
/// writes it to the registry and broadcasts `WM_SETTINGCHANGE`; it does not, and
/// cannot, rewrite the environment block of a process that is already running.
/// So installing `agy` or `cursor-agent` while OpenPrompt is open leaves them
/// invisible to it forever - the CLI is on the user's PATH by every check they
/// know how to make, and Settings still says it isn't installed.
///
/// Reading the persisted value is the same move `login_path` makes on macOS:
/// ask where the PATH really lives rather than trust the one we inherited.
#[cfg(windows)]
fn compute_login_path() -> Option<String> {
    let inherited = std::env::var("PATH").unwrap_or_default();
    // Machine then user, the order Windows composes them in.
    let persisted = [
        (
            windows::Win32::System::Registry::HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ),
        (
            windows::Win32::System::Registry::HKEY_CURRENT_USER,
            "Environment",
        ),
    ]
    .into_iter()
    .filter_map(|(root, subkey)| registry_string(root, subkey, "Path"))
    .collect::<Vec<_>>()
    .join(";");

    // Keep what we were launched with and add only what is missing: the
    // inherited PATH can hold entries no registry value mentions, and losing
    // one of those would trade this bug for a worse one.
    let mut merged: Vec<String> = std::env::split_paths(&inherited)
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|d| !d.is_empty())
        .collect();
    let seen = |list: &[String], dir: &str| {
        list.iter().any(|d| {
            d.trim_end_matches(['\\', '/'])
                .eq_ignore_ascii_case(dir.trim_end_matches(['\\', '/']))
        })
    };
    // Then the places installers write to, whether or not either PATH names
    // them: an installer that failed to update PATH, or one that never tries.
    let learned = LEARNED_DIRS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let known: Vec<String> =
        windows_candidate_dirs(&crate::paths::home_dir(), &|key| std::env::var(key).ok())
            .into_iter()
            .chain(learned)
            .filter(|d| d.is_dir())
            .chain(own_path_dirs())
            .map(|d| d.to_string_lossy().into_owned())
            .collect();
    let persisted: Vec<String> = std::env::split_paths(&persisted)
        .map(|d| d.to_string_lossy().into_owned())
        .collect();
    for dir in persisted.into_iter().chain(known) {
        if !dir.is_empty() && !seen(&merged, &dir) {
            merged.push(dir);
        }
    }
    (!merged.is_empty()).then(|| merged.join(";"))
}

/// One string value out of the registry (a `PATH`, say), with `%VAR%`
/// references expanded.
#[cfg(windows)]
pub(crate) fn registry_string(
    root: windows::Win32::System::Registry::HKEY,
    subkey: &str,
    name: &str,
) -> Option<String> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegGetValueW, RRF_RT_ANY};

    let subkey = HSTRING::from(subkey);
    let name = HSTRING::from(name);
    let mut bytes: u32 = 0;
    unsafe {
        // Size first: PATH has no useful upper bound to guess at.
        if RegGetValueW(
            root,
            &subkey,
            &name,
            RRF_RT_ANY,
            None,
            None,
            Some(&mut bytes),
        ) != ERROR_SUCCESS
            || bytes == 0
        {
            return None;
        }
        let mut buf = vec![0u16; bytes as usize / 2 + 1];
        let mut len = bytes;
        // RegGetValue expands REG_EXPAND_SZ for us unless asked not to, so a
        // PATH written as `%USERPROFILE%\.local\bin` arrives usable.
        if RegGetValueW(
            root,
            &subkey,
            &name,
            RRF_RT_ANY,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut len),
        ) != ERROR_SUCCESS
        {
            return None;
        }
        let chars = (len as usize / 2).min(buf.len());
        let value = String::from_utf16_lossy(&buf[..chars]);
        // Everything up to the terminator. `RegGetValueW` reports the size of
        // the *unexpanded* string when asked for a length first, so an expanded
        // REG_EXPAND_SZ can leave the terminator mid-buffer with slack after it.
        // A PATH entry cannot hold a NUL, so cutting at the first one is always
        // right - and leaving one in makes every later spawn fail with
        // "nul byte found in provided data".
        let value = value.split('\0').next().unwrap_or_default().to_string();
        (!value.is_empty()).then_some(value)
    }
}

#[cfg(not(any(unix, windows)))]
fn compute_login_path() -> Option<String> {
    None
}

/// Cached [`compute_login_path`]; `None` until first asked or after [`reload_login_path`].
static LOGIN_PATH: Mutex<Option<Option<&'static str>>> = Mutex::new(None);

pub(crate) fn login_path() -> Option<&'static str> {
    let mut cached = LOGIN_PATH.lock().unwrap_or_else(|e| e.into_inner());
    // ponytail: leaks one PATH string per reload (a few KB per install or Refresh),
    // which keeps every `&'static str` caller as it was.
    *cached.get_or_insert_with(|| compute_login_path().map(|p| &*Box::leak(p.into_boxed_str())))
}

/// Forget the cached PATH, so a directory an installer just created or added to
/// the user's PATH (`~/.local/bin`, the registry on Windows) is seen without a restart.
pub(crate) fn reload_login_path() {
    *LOGIN_PATH.lock().unwrap_or_else(|e| e.into_inner()) = None;
    CLI_IDENTITY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    NODE_MAJORS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

/// A coding agent OpenPrompt can drive over ACP or print mode.
pub struct Agent {
    pub id: &'static str,
    pub label: &'static str,
    /// The CLI the agent fronts - what the user installs and signs in to.
    pub cli: &'static str,
    /// Direct command, when it (or its adapter) is on PATH.
    pub bin: &'static str,
    pub bin_args: &'static [&'static str],
    /// npm package that provides the same thing through `npx`.
    pub npx: Option<(&'static str, &'static [&'static str])>,
    /// Environment variable that points this agent's adapter at a CLI already
    /// on the machine. With it the adapter needs no copy of its own - the
    /// ~300MB that made installing one slow.
    pub cli_env: Option<&'static str>,
    /// Print-mode args for CLIs that don't speak ACP.
    pub print: Option<&'static [&'static str]>,
    /// Print-mode args for Agent Mode sub-tasks (edits and commands allowed).
    pub print_task: Option<&'static [&'static str]>,
    /// Args that list models (`id<tab|" - ">Label` per line).
    pub list_models: Option<&'static [&'static str]>,
    /// Print-mode flag that lets an Agent Mode run use the MCP servers the CLI
    /// has configured (OpenPrompt's project index among them) with no one there
    /// to approve them. Empty when the CLI needs none.
    pub print_mcp: &'static [&'static str],
    /// What to run to install the CLI - shown when it isn't on PATH.
    pub install: Install,
}

/// What to run to install a CLI, per platform.
///
/// An npm-published agent is the same one line everywhere. A shell installer is
/// not: `curl … | bash` needs a POSIX shell, and Windows has neither that nor
/// the same install script, so pasting the Unix line there just fails.
#[derive(Clone, Copy)]
pub struct Install {
    pub macos: &'static str,
    pub linux: &'static str,
    pub windows: &'static str,
}

impl Install {
    /// One command that works the same on all three.
    const fn every(cmd: &'static str) -> Self {
        Self {
            macos: cmd,
            linux: cmd,
            windows: cmd,
        }
    }

    /// A POSIX shell one-liner for macOS and Linux, PowerShell for Windows.
    const fn shell(unix: &'static str, windows: &'static str) -> Self {
        Self {
            macos: unix,
            linux: unix,
            windows,
        }
    }

    /// The command for the platform this copy is running on.
    pub fn here(&self) -> &'static str {
        if cfg!(target_os = "windows") {
            self.windows
        } else if cfg!(target_os = "linux") {
            self.linux
        } else {
            self.macos
        }
    }
}

/// The tools OpenPrompt captures from are the tools it connects to.
pub const AGENTS: &[Agent] = &[
    Agent {
        id: "claude",
        label: "Claude",
        cli: "claude",
        bin: "claude-agent-acp",
        bin_args: &[],
        npx: Some(("@agentclientprotocol/claude-agent-acp", &[])),
        cli_env: Some("CLAUDE_CODE_EXECUTABLE"),
        print: None,
        print_task: None,
        list_models: None,
        print_mcp: &[],
        install: Install::every("npm install -g @anthropic-ai/claude-code"),
    },
    Agent {
        id: "codex",
        label: "Codex",
        cli: "codex",
        bin: "codex-acp",
        bin_args: &[],
        npx: Some(("@agentclientprotocol/codex-acp", &[])),
        cli_env: Some("CODEX_PATH"),
        print: None,
        print_task: None,
        list_models: None,
        print_mcp: &[],
        install: Install::every("npm install -g @openai/codex"),
    },
    Agent {
        id: "cursor",
        label: "Cursor",
        cli: "cursor-agent",
        bin: "cursor-agent",
        bin_args: &[],
        npx: None,
        cli_env: None,
        // --trust: print mode otherwise stops at an unanswerable Workspace Trust prompt.
        // stream-json + partial output: NDJSON events as the agent works - text
        // deltas, tool calls with file paths - so the chat shows the work live.
        // `print_prompt` folds the stream back into the final answer.
        print: Some(&[
            "-p",
            "--output-format",
            "stream-json",
            "--stream-partial-output",
            "--trust",
        ]),
        // --force: sub-tasks edit and run commands; without it headless mode stalls.
        print_task: Some(&[
            "-p",
            "--output-format",
            "stream-json",
            "--stream-partial-output",
            "--trust",
            "--force",
        ]),
        list_models: Some(&["--list-models"]),
        print_mcp: &["--approve-mcps"],
        install: Install::shell(
            "curl https://cursor.com/install -fsS | bash",
            "irm 'https://cursor.com/install?win32=true' | iex",
        ),
    },
    Agent {
        id: "antigravity",
        label: "Antigravity",
        cli: "agy",
        bin: "agy",
        bin_args: &[],
        npx: None,
        cli_env: None,
        // --dangerously-skip-permissions: otherwise headless print mode prompts.
        print: Some(&["--dangerously-skip-permissions", "--print"]),
        print_task: None, // the answer flags already skip approvals
        list_models: Some(&["models"]),
        print_mcp: &[],
        install: Install::shell(
            "curl -fsSL https://antigravity.google/cli/install.sh | bash",
            "irm https://antigravity.google/cli/install.ps1 | iex",
        ),
    },
    // GitHub Copilot CLI speaks ACP itself (`copilot --acp --stdio`), so it is
    // driven like Claude and Codex, without an adapter. Permission requests
    // arrive over ACP and are approved for Agent Mode tasks only.
    Agent {
        id: "copilot",
        label: "Copilot",
        cli: "copilot",
        bin: "copilot",
        bin_args: &["--acp", "--stdio"],
        npx: None,
        cli_env: None,
        print: None,
        print_task: None,
        list_models: None,
        print_mcp: &[],
        install: Install::every("npm install -g @github/copilot"),
    },
];

pub fn agent(id: &str) -> Option<&'static Agent> {
    AGENTS.iter().find(|a| a.id == id)
}

/// The command that fixes this row - the CLI it fronts, then the ACP adapter.
fn install_hint(a: &Agent) -> String {
    if a.cli.is_empty() || locate_cli(a).is_none() {
        return a.install.here().to_string();
    }
    match a.npx {
        Some((pkg, _)) if adapter_missing(a) => adapter_install(a, pkg),
        _ => a.install.here().to_string(),
    }
}

/// OpenPrompt's own npm prefix for the ACP adapters it installs.
///
/// Claude and Codex are driven through an adapter package, not their CLI. It
/// used to go in with `npm install -g`, and that is what made Connect work on
/// the machine it was built on and nowhere else:
/// - a global install is refused (`EACCES`) wherever Node came from a system
///   installer, which is most machines that didn't use a version manager;
/// - under nvm / fnm / volta "global" belongs to one Node version, so the
///   adapter vanished the day the default version changed;
/// - and finding it again depended on that directory being on a PATH we see.
///
/// A folder of our own has none of those problems: always writable, always in
/// the same place, and looked up by path instead of by PATH.
fn adapters_dir() -> PathBuf {
    crate::paths::app_data_dir().join("agents")
}

/// A program npm linked at `path`, as something this platform can start.
fn npm_bin(path: PathBuf) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    // The extensionless file is a script; Windows has to start the `.cmd`
    // npm writes next to it.
    #[cfg(windows)]
    {
        Some(
            crate::proc::runnable(path.as_os_str())
                .to_string_lossy()
                .into_owned(),
        )
    }
    #[cfg(not(windows))]
    {
        Some(path.to_string_lossy().into_owned())
    }
}

/// The entry script of the adapter in [`adapters_dir`], if OpenPrompt
/// installed it there - read from the package's own manifest.
fn owned_adapter_script(a: &Agent) -> Option<PathBuf> {
    let (pkg, _) = a.npx?;
    let package = adapters_dir().join("node_modules").join(pkg);
    let manifest = std::fs::read_to_string(package.join("package.json")).ok()?;
    let manifest: Value = serde_json::from_str(&manifest).ok()?;
    let script = match &manifest["bin"] {
        Value::String(only) => only.as_str(),
        bins => bins[a.bin].as_str()?,
    };
    let script = package.join(script);
    script.is_file().then_some(script)
}

/// How to start that adapter: a Node new enough for it, on the script itself.
///
/// Not npm's `.bin` link. That is `#!/usr/bin/env node`, so it runs whichever
/// Node is first on PATH - the old one, on a machine that has an old one - and
/// on Windows it is a `.cmd` that has to go through cmd.exe.
fn owned_adapter(a: &Agent) -> Option<Vec<String>> {
    let script = owned_adapter_script(a)?;
    Some(vec![adapter_node()?, script.to_string_lossy().into_owned()])
}

/// `node --version` per path, asked once. Cleared with the PATH.
static NODE_MAJORS: Mutex<Vec<(String, Option<u32>)>> = Mutex::new(Vec::new());

/// The major version of the Node at `path`; `None` if it won't say.
fn node_major(path: &str) -> Option<u32> {
    let known = NODE_MAJORS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(p, _)| p == path)
        .map(|(_, major)| *major);
    if let Some(major) = known {
        return major;
    }
    let major = version_of(path)
        .and_then(|v| crate::node::version_of(&v))
        .map(|v| v.0);
    NODE_MAJORS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((path.to_string(), major));
    major
}

/// The Node that runs the adapters: the first on PATH that is new enough.
/// OpenPrompt's own sits last there, so the user's wins whenever it will do.
fn adapter_node() -> Option<String> {
    locate_all("node")
        .into_iter()
        .find(|path| node_major(path).is_some_and(|major| major >= crate::node::MIN_MAJOR))
}

/// This agent's installed CLI, as a path its adapter can start by itself.
///
/// With one, the adapter is installed without the copy of the CLI it would
/// otherwise bring along, and told to use this one: the same program the user
/// already signed in to, and ~300MB that never has to download.
fn adapter_cli(a: &Agent) -> Option<String> {
    a.cli_env?;
    let path = locate_cli(a)?;
    if cfg!(windows) {
        windows_adapter_cli(a, Path::new(&path))
    } else {
        Some(path)
    }
}

/// Windows: Codex's adapter starts an npm `.cmd` shim as readily as an exe.
/// Claude's starts exactly the file it is given, so that has to be the exe:
/// the native installer's, or the one inside npm's package beside its shim.
/// Any other layout is `None`, and the adapter is installed whole, as before.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_adapter_cli(a: &Agent, path: &Path) -> Option<String> {
    let exe = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    if exe || a.id != "claude" {
        return Some(path.to_string_lossy().into_owned());
    }
    let inner = path
        .parent()?
        .join("node_modules")
        .join("@anthropic-ai")
        .join("claude-code")
        .join("bin")
        .join("claude.exe");
    inner
        .is_file()
        .then(|| inner.to_string_lossy().into_owned())
}

/// The variable that hands one of OpenPrompt's own adapters the installed
/// CLI, for the process about to start as `argv`. Nothing for an adapter the
/// user installed themselves (it has its own copy), or when they set the
/// variable already.
fn adapter_env(argv: &[String]) -> Option<(&'static str, String)> {
    let ours = adapters_dir().join("node_modules");
    let script = argv
        .iter()
        .take(2)
        .map(Path::new)
        .find(|p| p.starts_with(&ours))?;
    let a = AGENTS.iter().find(|a| {
        a.npx
            .is_some_and(|(pkg, _)| script.starts_with(ours.join(pkg)))
    })?;
    let key = a.cli_env?;
    if std::env::var_os(key).is_some() {
        return None;
    }
    Some((key, adapter_cli(a)?))
}

/// One argument for the shell [`run_shell`] uses here - and for the user's
/// own terminal, where the same line is pasted. Left bare when it needs no
/// quoting, so the common case reads as a plain command.
fn shell_arg(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/\\:._-@~".contains(c));
    if plain {
        arg.to_string()
    } else if cfg!(windows) {
        // PowerShell: a quote inside single quotes is doubled.
        format!("'{}'", arg.replace('\'', "''"))
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

/// What installs (or reinstalls) an adapter package into [`adapters_dir`].
fn adapter_install(a: &Agent, pkg: &str) -> String {
    // The adapter's optional dependency is a whole second copy of the CLI
    // (~300MB of a ~400MB install). Left out whenever the installed CLI can be
    // handed to it instead - and when the CLI is not here yet, since the step
    // before this one is what installs it. Kept only where a CLI is here in a
    // form the adapter can't start (see `windows_adapter_cli`).
    let light = a.cli_env.is_some() && (locate_cli(a).is_none() || adapter_cli(a).is_some());
    // `@latest`: without it an adapter already here is "up to date" to npm, and
    // Update would change nothing.
    format!(
        "npm install --prefix {} --no-audit --no-fund {}{pkg}@latest",
        shell_arg(&adapters_dir().to_string_lossy()),
        if light { "--omit=optional " } else { "" }
    )
}

/// An npm line that names a folder of OpenPrompt's own (`--prefix`): the
/// adapters', or the one its npm installs CLIs into - not the user's globals.
/// What lives there runs on the Node [`adapter_node`] picks, so npm does too.
fn is_adapter_step(cmd: &str) -> bool {
    cmd.starts_with("npm ") && cmd.contains(" --prefix ")
}

/// The ACP adapter this agent needs is nowhere it can be started from: not
/// ours (with a Node to run it), not on PATH, not in npx's cache.
fn adapter_missing(a: &Agent) -> bool {
    a.npx.is_some()
        && owned_adapter(a).is_none()
        && locate(a.bin).is_none()
        && npx_cached(a.bin).is_none()
}

/// Whether `cmd` can't run until [`crate::node::ensure`] has fetched a Node:
/// an npm line with no npm to run it, or an adapter with no Node new enough.
fn step_lacks_node(cmd: &str) -> bool {
    if !cmd.starts_with("npm ") {
        return false;
    }
    locate("npm").is_none() || (is_adapter_step(cmd) && adapter_node().is_none())
}

/// Whether anything still to install for this row is waiting on a Node.
fn lacks_node(a: &Agent) -> bool {
    let cli_missing = a.cli.is_empty() || locate_cli(a).is_none();
    let adapter_missing = adapter_missing(a);
    (cli_missing || adapter_missing)
        && install_steps(a, cli_missing, adapter_missing)
            .iter()
            .any(|cmd| step_lacks_node(cmd))
}

/// One line for a terminal that installs everything this row still lacks.
///
/// [`install`] goes a step at a time with [`install_hint`]; a person typing
/// it in should not have to come back for the adapter. This is what every
/// surface that hands the command over shows - the row, a failed install,
/// "install it, then connect".
fn manual_install(a: &Agent) -> String {
    let cli_missing = a.cli.is_empty() || locate_cli(a).is_none();
    manual_install_line(a, cli_missing, adapter_missing(a))
}

/// The commands that install what is known to be missing, in order: the CLI,
/// then its adapter. With nothing missing it is the CLI's own line, which is
/// also what updates it.
fn install_steps(a: &Agent, cli_missing: bool, adapter_missing: bool) -> Vec<String> {
    let cli = a.install.here().to_string();
    let adapter = a
        .npx
        .filter(|_| adapter_missing)
        .map(|(pkg, _)| adapter_install(a, pkg));
    match (cli_missing, adapter) {
        (false, Some(adapter)) => vec![adapter],
        (true, Some(adapter)) => vec![cli, adapter],
        _ => vec![cli],
    }
}

/// [`install_steps`] as one line. Windows PowerShell 5 has no `&&`.
fn manual_install_line(a: &Agent, cli_missing: bool, adapter_missing: bool) -> String {
    install_steps(a, cli_missing, adapter_missing).join(if cfg!(windows) { "; " } else { " && " })
}

/// Ask npm where `install -g` puts things, and look there from now on.
///
/// The last resort for "npm said it installed it and we can't find it": a
/// global prefix moved by something we don't read (an env var set in an rc
/// file the shell query missed, a system-wide npmrc).
fn learn_npm_prefix() {
    let Some(npm) = locate("npm") else { return };
    let mut cmd = crate::proc::command(&npm);
    cmd.args(["prefix", "-g"]).stdin(Stdio::null());
    let Ok(out) = with_login_path(cmd).output() else {
        return;
    };
    let prefix = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if prefix.is_empty() {
        return;
    }
    let prefix = PathBuf::from(prefix);
    let dir = if cfg!(windows) {
        prefix
    } else {
        prefix.join("bin")
    };
    let mut learned = LEARNED_DIRS.lock().unwrap_or_else(|e| e.into_inner());
    if dir.is_dir() && !learned.contains(&dir) {
        learned.push(dir);
    }
}

/// Event carrying one line of a running install's output: `{agent, line}`.
pub const INSTALL_EVENT: &str = "agent-install";

/// Agents whose CLI rejected the flags Connect starts it with: an old version,
/// or another program with the same name (AWS Copilot is also `copilot`). The
/// row offers Update instead of Connect until an update has run.
static OUTDATED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

fn set_outdated(id: &'static str, on: bool) {
    let mut list = OUTDATED.lock().unwrap_or_else(|e| e.into_inner());
    list.retain(|x| *x != id);
    if on {
        list.push(id);
    }
}

fn is_outdated(id: &str) -> bool {
    OUTDATED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&id)
}

/// Run what [`install_hint`] says until this agent can connect. Claude and Codex
/// take two steps (the CLI, then its ACP adapter), so each step that leaves a new
/// command to run is followed by that one. A command that comes back a second
/// time installed something we still can't find, and looping on it won't help.
/// `update` runs the install once even though the CLI is already here, which is
/// how npm and the vendor scripts upgrade it.
pub fn install(id: &str, update: bool) -> Result<(), String> {
    let a = agent(id).ok_or_else(|| format!("Unknown agent: {id}"))?;
    let mut ran: Vec<String> = Vec::new();
    // An update reinstalls both whatever is here - the adapter too: a broken
    // one is as likely as a broken CLI.
    let mut queued = if update {
        install_steps(a, true, true)
    } else {
        Vec::new()
    };
    loop {
        let cmd = if !queued.is_empty() {
            queued.remove(0)
        } else if command_for(a).is_none() {
            install_hint(a)
        } else {
            break;
        };
        if ran.contains(&cmd) {
            return Err(format!(
                "{} installed, but OpenPrompt can't find it yet. Press Refresh, or restart \
                 OpenPrompt.\n\nInstalled with: {cmd}",
                a.label
            ));
        }
        // What the row shows while this step runs: its output is npm's or an
        // installer's, and says little about where the whole job has got to.
        let stage = |line: String| {
            crate::account::emit(
                INSTALL_EVENT,
                json!({ "agent": id, "line": line, "stage": true }),
            )
        };
        // No Node to run this step with: fetch OpenPrompt's own, once, rather
        // than send the user off to install one.
        if step_lacks_node(&cmd) {
            if !crate::node::available() {
                return Err(needs_node(a));
            }
            crate::node::ensure(&stage).map_err(|e| {
                format!(
                    "Couldn't set up Node.js for {}.\n\n{e}\n\nInstalling Node.js yourself from \
                     nodejs.org works too - then press Refresh.",
                    a.label
                )
            })?;
            reload_login_path();
            if step_lacks_node(&cmd) {
                return Err(needs_node(a));
            }
        }
        stage(if is_adapter_step(&cmd) {
            format!("Downloading {}'s connector…", a.label)
        } else if update {
            format!("Updating {}…", a.label)
        } else {
            format!("Installing {}…", a.label)
        });
        run_shell(id, &cmd).map_err(|e| {
            let why = if refused(&e) {
                format!("Your system blocked installing {}.", a.label)
            } else {
                format!("Couldn't install {}.", a.label)
            };
            // The user's own terminal is usually allowed what this app's shell
            // was refused, so the error ends with the line to paste there - the
            // whole of what is still missing, counting what this step left behind.
            reload_login_path();
            format!(
                "{why}\n\n{e}\nTo install it by hand, run: {}",
                manual_install(a)
            )
        })?;
        reload_login_path();
        if cmd.starts_with("npm install -g ") && locate_cli(a).is_none() {
            learn_npm_prefix();
            reload_login_path();
        }
        ran.push(cmd);
    }
    set_outdated(a.id, false);
    Ok(())
}

/// Nothing npm-installed can go in, or run, without Node.js.
fn needs_node(a: &Agent) -> String {
    format!(
        "{} needs Node.js. Install it from nodejs.org, then press Refresh.",
        a.label
    )
}

/// Remove the copy of this agent's CLI that OpenPrompt would run, and the npm
/// ACP adapter beside it. Only that copy: a second one further down PATH is
/// left alone and returned, so the row can say it is still there.
pub fn uninstall(id: &str) -> Result<Option<String>, String> {
    let a = agent(id).ok_or_else(|| format!("Unknown agent: {id}"))?;
    let path = locate_cli(a).ok_or_else(|| format!("{} isn't installed.", a.label))?;
    let npm_pkgs: Vec<&str> = a
        .install
        .here()
        .strip_prefix("npm install -g ")
        .into_iter()
        .chain(a.npx.map(|(pkg, _)| pkg))
        .collect();
    match removal_for(a, Path::new(&path), &npm_pkgs) {
        Removal::Run(cmd) => run_shell(id, &cmd)
            // A file still in use is often let go a moment later.
            .or_else(|e| {
                if !refused(&e) {
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(1500));
                run_shell(id, &cmd)
            })
            .map_err(|e| {
                let why = if refused(&e) {
                    in_use(a.label)
                } else {
                    format!("Couldn't uninstall {}.", a.label)
                };
                format!("{why}\n\n{e}\nTo remove it by hand, run: {cmd}")
            })?,
        Removal::Delete(paths) => {
            for p in paths {
                let gone = if p.is_dir() && !p.is_symlink() {
                    std::fs::remove_dir_all(&p)
                } else {
                    std::fs::remove_file(&p)
                };
                gone.or_else(|e| match e.kind() {
                    std::io::ErrorKind::NotFound => Ok(()),
                    _ => Err(format!(
                        "{}\n\n{e}\nTo remove it by hand, delete: {}",
                        in_use(a.label),
                        p.display()
                    )),
                })?;
            }
        }
    }
    // The adapter does nothing without its CLI. Only an npm one is removed:
    // nothing else installs it, and a guess at files to delete isn't worth it.
    if a.bin != a.cli {
        if let Some(pkg) = locate(a.bin).and_then(|p| npm_package_of(Path::new(&p), &npm_pkgs)) {
            let _ = run_shell(id, &format!("npm uninstall -g {pkg}"));
        }
        // And the copy OpenPrompt installed for itself.
        if let (Some((pkg, _)), Some(_)) = (a.npx, owned_adapter_script(a)) {
            let _ = run_shell(
                id,
                &format!(
                    "npm uninstall --prefix {} {pkg}",
                    shell_arg(&adapters_dir().to_string_lossy())
                ),
            );
        }
    }
    reload_login_path();
    set_outdated(a.id, false);
    Ok(locate_cli(a))
}

enum Removal {
    /// The package manager that put it there takes it back out.
    Run(String),
    /// A standalone installer's files: the command on PATH, and its own folder.
    Delete(Vec<std::path::PathBuf>),
}

/// How the CLI at `path` was installed, judged from where it really lives.
fn removal_for(a: &Agent, path: &Path, npm_pkgs: &[&str]) -> Removal {
    if let Some(pkg) = npm_package_of(path, npm_pkgs) {
        // Put there by OpenPrompt's own npm: name the folder, because the npm
        // that runs this may by now be one the user installed, and its idea of
        // "global" is somewhere else.
        let ours = crate::node::npm_prefix();
        return Removal::Run(if path.starts_with(&ours) {
            format!(
                "npm uninstall -g --prefix {} {pkg}",
                shell_arg(&ours.to_string_lossy())
            )
        } else {
            format!("npm uninstall -g {pkg}")
        });
    }
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let parts = components(&real);
    for (dir, flag) in [("Cellar", ""), ("Caskroom", "--cask ")] {
        if let Some(name) = parts
            .iter()
            .position(|p| p == dir)
            .and_then(|i| parts.get(i + 1))
        {
            return Removal::Run(format!("brew uninstall {flag}{name}"));
        }
    }
    // Standalone installers (Cursor, Antigravity, Claude's native one) drop a
    // link or binary on PATH and keep the program in a folder named after it.
    let home = crate::paths::home_dir();
    let mut roots = vec![home.join(".local/share")];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.push(local.into());
    }
    let named = |name: &str| {
        let name = name.to_lowercase();
        name.contains(a.cli) || name.contains(a.id)
    };
    let mut delete = vec![path.to_path_buf()];
    for p in [path, real.as_path()] {
        for root in &roots {
            let Ok(rest) = p.strip_prefix(root) else {
                continue;
            };
            if let Some(first) = rest.components().next() {
                let dir = root.join(first);
                if named(&first.as_os_str().to_string_lossy()) && !delete.contains(&dir) {
                    delete.push(dir);
                }
            }
        }
    }
    // Claude's native installer on Windows copies the exe into ~/.local/bin
    // rather than linking it, so its versions folder can't be found from the path.
    let share = home.join(".local/share").join(a.cli);
    if path.parent() == Some(home.join(".local/bin").as_path())
        && share.is_dir()
        && !delete.contains(&share)
    {
        delete.push(share);
    }
    Removal::Delete(delete)
}

fn components(p: &Path) -> Vec<String> {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect()
}

/// The global npm package `path` belongs to: in the real path on macOS and
/// Linux (a link into `lib/node_modules/<pkg>`), or beside a Windows `.cmd`
/// shim, which sits next to the global `node_modules` instead of linking into it.
fn npm_package_of(path: &Path, known: &[&str]) -> Option<String> {
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let parts = components(&real);
    if let Some(i) = parts.iter().position(|p| p == "node_modules") {
        let name = parts.get(i + 1)?;
        return Some(if name.starts_with('@') {
            format!("{name}/{}", parts.get(i + 2)?)
        } else {
            name.clone()
        });
    }
    let modules = path.parent()?.join("node_modules");
    known
        .iter()
        .find(|pkg| modules.join(pkg).is_dir())
        .map(|pkg| pkg.to_string())
}

/// One command through this platform's shell, streaming each output line as
/// [`INSTALL_EVENT`]. The `curl … | bash` lines need a POSIX shell; Windows'
/// `irm … | iex` and `npm` both run in the PowerShell every Windows ships with.
/// The error is the exit status and the last lines of output.
fn run_shell(id: &str, cmd: &str) -> Result<(), String> {
    let mut c = if cfg!(windows) {
        let mut c = crate::proc::command("powershell");
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            cmd,
        ]);
        c
    } else {
        let mut c = crate::proc::command("/bin/sh");
        c.args(["-c", cmd]);
        c
    };
    // The installers need node / curl from the user's PATH, not the GUI's.
    if let Some(p) = login_path() {
        c.env("PATH", p);
    }
    for (key, value) in npm_env(cmd) {
        c.env(key, value);
    }
    let mut child = c
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't start a shell: {e}"))?;

    // Both pipes on their own threads, so neither fills up and stalls the installer.
    let (tx, rx) = channel::<String>();
    let pump = |pipe: Box<dyn std::io::Read + Send>, tx: std::sync::mpsc::Sender<String>| {
        std::thread::spawn(move || {
            for chunk in BufReader::new(pipe).split(b'\n').map_while(Result::ok) {
                // A progress bar redraws with `\r`; only its latest frame is news.
                let text = String::from_utf8_lossy(&chunk);
                let line = text.rsplit('\r').map(clean_line).find(|l| !l.is_empty());
                // npm's pointer to its own log file says nothing to the user.
                if let Some(line) = line.filter(|l| !l.starts_with("A complete log of this run")) {
                    let _ = tx.send(line);
                }
            }
        });
    };
    if let Some(out) = child.stdout.take() {
        pump(Box::new(out), tx.clone());
    }
    if let Some(err) = child.stderr.take() {
        pump(Box::new(err), tx);
    } else {
        drop(tx);
    }
    let mut tail: Vec<String> = Vec::new();
    // Ends once both pumps hit EOF and drop their senders.
    for line in rx {
        crate::account::emit(INSTALL_EVENT, json!({ "agent": id, "line": line }));
        tail.push(line);
        if tail.len() > 8 {
            tail.remove(0);
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{status}\n{}", tail.join("\n")))
    }
}

/// What an npm line needs in its environment beyond the user's PATH.
fn npm_env(cmd: &str) -> Vec<(&'static str, std::ffi::OsString)> {
    let mut env = Vec::new();
    if !cmd.starts_with("npm ") {
        return env;
    }
    let path = login_path()
        .map(str::to_string)
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let dir_of = |program: &str| Path::new(program).parent().map(Path::to_path_buf);
    // An adapter is installed by the Node that will run it. Left to PATH, a
    // machine with an old Node would use that one's npm, which may predate the
    // flags the line passes.
    if let Some(dir) = adapter_node()
        .filter(|_| is_adapter_step(cmd))
        .and_then(|node| dir_of(&node))
    {
        dirs.insert(0, dir);
    }
    let npm = programs_on(dirs.iter().cloned(), "npm").into_iter().next();
    if let Some(npm) = npm.filter(|npm| Path::new(npm).starts_with(crate::node::root())) {
        // OpenPrompt's own npm runs on OpenPrompt's own Node, whatever `node`
        // comes first on PATH - a Node that shipped without npm may be far too
        // old for this one.
        if let Some(dir) = dir_of(&npm) {
            dirs.insert(0, dir);
        }
        // And it installs `-g` packages into a folder beside the runtime, not
        // inside it, so they outlive the Node release that put them there.
        // (`--prefix` on the line still wins over this.)
        env.push(("NPM_CONFIG_PREFIX", crate::node::npm_prefix().into()));
    }
    if let Ok(joined) = std::env::join_paths(&dirs) {
        env.push(("PATH", joined));
    }
    env
}

/// The OS refused: a file in use, or not ours to change - not a broken command.
fn refused(err: &str) -> bool {
    let e = err.to_lowercase();
    [
        "eacces",
        "eperm",
        "ebusy",
        "permission denied",
        "rejected by your operating system",
        "operation not permitted",
        "access is denied",
        "used by another process",
    ]
    .iter()
    .any(|m| e.contains(m))
}

fn in_use(label: &str) -> String {
    format!("Your system blocked uninstalling {label}.")
}

/// An output line without its ANSI colour codes or npm's `npm error` prefix, trimmed.
fn clean_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // CSI: ESC [ params… final byte in @..~
            if chars.next() == Some('[') {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
        } else if !c.is_control() {
            out.push(c);
        }
    }
    let out = out.trim();
    ["npm error", "npm ERR!", "npm warn", "npm WARN"]
        .iter()
        .find_map(|p| out.strip_prefix(p))
        .unwrap_or(out)
        .trim()
        .to_string()
}

/// Gateway key for the hosted Enhance / commit route. Not an agent - nothing
/// routes to it in Agent Mode - but its limit cooldown orders [`oneshot`].
const HOSTED_ROUTE: &str = "openprompt";

/// Split a stored command line into argv, keeping quoted runs together.
///
/// A command is stored as one string and split again on the way to `spawn`, so
/// a program under `C:\Program Files\...` - or any home directory with a space
/// in it - has to survive the round trip. [`quoted`] puts the quotes on.
fn argv(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in cmd.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Quote one argv entry if [`argv`] would otherwise split it.
fn quoted(part: &str) -> String {
    if part.contains(char::is_whitespace) {
        format!("\"{part}\"")
    } else {
        part.to_string()
    }
}

/// How this agent would start here (own binary, else `npx`).
fn command_for(a: &Agent) -> Option<(&'static str, String)> {
    // a print-mode agent is its CLI, full stop - no adapter, no npx
    if a.print.is_some() {
        return locate_cli(a).map(|p| ("cli", p));
    }
    // The adapter only drives the CLI. npx can fetch the adapter; it cannot fetch
    // the account the CLI signs in to - so without the CLI there is nothing to
    // connect to, and Connect stays off.
    locate_cli(a)?;
    let join = |program: &[String], rest: &[&str]| {
        program
            .iter()
            .map(|part| quoted(part))
            .chain(rest.iter().map(|s| s.to_string()))
            .collect::<Vec<_>>()
            .join(" ")
    };
    // The path `locate` resolved, not the bare name. Windows `CreateProcess`
    // looks only for `.exe`, so the npm shim that PATH resolves perfectly well
    // as `claude-agent-acp.cmd` fails to spawn by name with "program not found".
    // Copilot is its own adapter: the same name, so the same foreign-copy check.
    // An adapter OpenPrompt installed for itself goes before one on PATH: it is
    // the copy Update rewrites, so an old global one can't keep winning.
    let program = if a.bin == a.cli {
        locate_cli(a).map(|cli| vec![cli])
    } else {
        owned_adapter(a).or_else(|| locate(a.bin).map(|bin| vec![bin]))
    };
    if let Some(program) = program {
        return Some(("path", join(&program, a.bin_args)));
    }
    let (_, args) = a.npx?;
    // No `npx -y` fallback: these adapters carry ~300MB of native binaries, so a
    // cold fetch outlasts any sane Connect and two at once corrupt each other's
    // half-written tree. Install it once, deliberately - see `install_hint`.
    npx_cached(a.bin).map(|bin| ("path", join(&[bin], args)))
}

/// The adapter `npx` already downloaded, if it did - same program, no wait.
fn npx_cached(bin: &str) -> Option<String> {
    let dirs = std::fs::read_dir(crate::paths::home_dir().join(".npm/_npx")).ok()?;
    dirs.flatten()
        .find_map(|entry| npm_bin(entry.path().join("node_modules/.bin").join(bin)))
}

/// Whether the program a binding was connected with is still where it was. A
/// Node version switch, an uninstall or a reinstall elsewhere moves a CLI out
/// from under a stored path; the caller then resolves it afresh rather than
/// fail every prompt with "couldn't start" until someone reconnects.
fn still_there(command: &str) -> bool {
    let argv = argv(command);
    match argv.first() {
        // A bare name is looked up at spawn; only a path can be checked here.
        Some(program) if Path::new(program).is_absolute() => {
            // `node <script>`: the script is the other half of the program.
            let script = argv.get(1).map(Path::new).filter(|p| p.is_absolute());
            Path::new(program).is_file() && script.map_or(true, Path::exists)
        }
        Some(_) => true,
        None => false,
    }
}

/// CLI bindings from Settings.
fn stored_bindings() -> Vec<Value> {
    let store = crate::store::read_store();
    if let Some(arr) = store["settings"]["agents"].as_array() {
        arr.iter()
            .filter(|b| b["command"].as_str().is_some_and(|c| !c.trim().is_empty()))
            .cloned()
            .collect()
    } else {
        let mut found = Vec::new();
        for key in ["agent", "claude"] {
            let v = &store["settings"][key];
            if v.is_object() && v["command"].as_str().is_some_and(|c| !c.trim().is_empty()) {
                found = vec![v.clone()];
                break;
            }
        }
        found
    }
}

/// Stored CLIs, less any agent the team does not allow. Every roster reads
/// this, so an agent a team rules out runs nowhere: Agent Mode, Enhance,
/// commit messages.
fn bindings() -> Vec<Value> {
    let mut list = stored_bindings();
    list.retain(|b| {
        b["agentId"]
            .as_str()
            .is_none_or(crate::policy::agent_allowed)
    });
    list
}

/// The stored binding for one agent id, if that agent is connected.
fn binding_for(agent_id: &str) -> Option<Value> {
    bindings()
        .into_iter()
        .find(|b| b["agentId"].as_str() == Some(agent_id))
}

/// True if at least one local CLI is connected.
pub fn connected() -> bool {
    !stored_bindings().is_empty()
        || std::env::var("OPENPROMPT_ACP_CMD")
            .ok()
            .is_some_and(|c| !c.trim().is_empty())
}

/// True if connected agents should do this job instead of OpenPrompt cloud.
fn agent_does(key: &str) -> bool {
    if !connected() {
        return false;
    }
    crate::store::read_store()["settings"][key]
        .as_bool()
        .unwrap_or(true)
}

/// Rewrite tray drafts with the agent rather than the hosted OpenPrompt API.
pub fn enhance_on() -> bool {
    agent_does("enhanceAgent")
}

/// Write commit messages with the agent rather than the hosted OpenPrompt API.
pub fn commit_on() -> bool {
    agent_does("commitAgent")
}

/// What Connect should launch for `agent_id`.
fn setup_command(agent_id: Option<&str>, overridden: Option<&str>) -> Result<String, String> {
    if let Some(cmd) = overridden.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(cmd.to_string());
    }
    if let Some(cmd) = std::env::var("OPENPROMPT_ACP_CMD")
        .ok()
        .filter(|c| !c.trim().is_empty())
    {
        return Ok(cmd);
    }
    let id = agent_id.unwrap_or("claude");
    let a = agent(id).ok_or_else(|| format!("Unknown agent: {id}"))?;
    command_for(a)
        .map(|(_, cmd)| cmd)
        .ok_or_else(|| not_on_path(a))
}

/// "Not installed" with the command that installs it - the only useful next step.
fn not_on_path(a: &Agent) -> String {
    format!(
        "{} isn't ready yet. Install it, then connect:\n{}",
        a.label,
        manual_install(a)
    )
}

/// Find an executable on the same `PATH` the agent will be spawned with.
pub(crate) fn locate(bin: &str) -> Option<String> {
    locate_all(bin).into_iter().next()
}

/// This agent's CLI on PATH, passing over a program that only shares its name.
pub(crate) fn locate_cli(a: &Agent) -> Option<String> {
    locate_all(a.cli).into_iter().find(|p| !is_foreign(a, p))
}

/// Paths already asked whether they are someone else's program. Cleared with
/// the PATH, since an install or uninstall can put a different file there.
static CLI_IDENTITY: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());

/// AWS Copilot installs a `copilot` too. It answers `--version` with
/// "copilot version: v1.x" and refuses `--acp`, so taking it for GitHub's sent
/// people to a Connect that could only fail. It's the one CLI name we know is
/// shared; each path is asked once.
fn is_foreign(a: &Agent, path: &str) -> bool {
    if a.id != "copilot" {
        return false;
    }
    let known = CLI_IDENTITY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(p, _)| p == path)
        .map(|(_, foreign)| *foreign);
    known.unwrap_or_else(|| {
        let foreign = version_of(path).is_some_and(|v| v.starts_with("copilot version:"));
        CLI_IDENTITY
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((path.to_string(), foreign));
        foreign
    })
}

/// Every match for `bin` on that `PATH`, in the order a shell would try them.
fn locate_all(bin: &str) -> Vec<String> {
    let Some(path) = login_path()
        .map(str::to_string)
        .or_else(|| std::env::var("PATH").ok())
    else {
        return Vec::new();
    };
    programs_on(std::env::split_paths(&path), bin)
}

/// Every `bin` in `dirs`, in order.
fn programs_on(dirs: impl Iterator<Item = PathBuf>, bin: &str) -> Vec<String> {
    // Windows: `.exe`, then `.cmd`. The extensionless file npm/nvm writes
    // beside the shim is a Unix script. CreateProcess rejects it with
    // os error 193 ("%1 is not a valid Win32 application").
    let names: Vec<String> = if cfg!(windows) {
        vec![
            format!("{bin}.exe"),
            format!("{bin}.cmd"),
            format!("{bin}.bat"),
            bin.to_string(),
        ]
    } else {
        vec![bin.to_string()]
    };
    let mut found: Vec<String> = Vec::new();
    for dir in dirs {
        // Windows: the first name that exists in a dir is the one that runs there.
        if let Some(p) = names.iter().map(|n| dir.join(n)).find(|p| p.is_file()) {
            let p = p.to_string_lossy().into_owned();
            if !found.contains(&p) {
                found.push(p);
            }
        }
    }
    found
}

/// Model choices a print-mode CLI reports; empty if it cannot answer.
/// Models a print-mode CLI reports, and why it refused when the reason is that
/// nobody is signed in.
///
/// This doubles as the sign-in probe: asking a CLI to list its models is the
/// cheapest question that still needs an account, so a refusal here is what
/// separates "connected" from "connected and actually usable". The refusal used
/// to be discarded, which is why Connect succeeded and prompts then failed.
fn cli_models(bin: &str, args: &[&str]) -> (Vec<Value>, Option<String>) {
    match print_prompt(bin, args, "", "", "models", MODELS_TIMEOUT, false) {
        Ok(out) => (parse_models(&out), None),
        // Any failure here is worth keeping, not only the phrases we recognise.
        // A signed-out `agy` does not say "not logged in" - it stops answering,
        // and dropping that left the roster claiming Connected until a run
        // eventually timed out on it.
        Err(e) if is_auth_error(&e) => (vec![], Some(e)),
        Err(e) => (
            vec![],
            Some(format!(
                "This CLI could not list its models ({}). It may not be signed in - \
                 run it in a terminal, sign in, then press Refresh.",
                e.trim()
            )),
        ),
    }
}

/// Parse `id<TAB>Label` or `id - Label` lines into `{id,label}`.
fn parse_models(out: &str) -> Vec<Value> {
    out.lines()
        .filter_map(|line| {
            let line = line.trim();
            let (id, label) = line.split_once('\t').or_else(|| line.split_once(" - "))?;
            let id = id.trim();
            (!id.is_empty() && !id.contains(char::is_whitespace))
                .then(|| json!({ "id": id, "label": label.trim() }))
        })
        .collect()
}

/// Models an ACP session offers (v2 `models` or v1 config `model`).
fn session_models(session: &Value) -> Vec<Value> {
    if let Some(list) = session["models"]["availableModels"].as_array() {
        return list
            .iter()
            .filter_map(|m| {
                let id = m["modelId"].as_str()?;
                Some(json!({ "id": id, "label": m["name"].as_str().unwrap_or(id) }))
            })
            .collect();
    }
    session["configOptions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|o| o["id"] == "model")
        .and_then(|o| o["options"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m["value"].as_str()?;
            Some(json!({ "id": id, "label": m["name"].as_str().unwrap_or(id) }))
        })
        .collect()
}

/// The model this agent was pointed at in Settings, if any.
fn model_for(agent_id: &str) -> Option<String> {
    let m = binding_for(agent_id)?["model"].as_str()?.trim().to_string();
    (!m.is_empty()).then_some(m)
}

/// Ask a located binary for its version, for the Settings page to show.
fn version_of(path: &str) -> Option<String> {
    let mut cmd = crate::proc::command(path);
    cmd.arg("--version");
    // nvm/npm shims are `#!/usr/bin/env node`. A GUI PATH has no node.
    let out = with_login_path(cmd).output().ok()?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!v.is_empty()).then_some(v)
}

/// Installed CLIs and connected bindings, with no side effects.
pub fn detect() -> Value {
    let roster = bindings();
    let connected_ids: Vec<&str> = roster
        .iter()
        .filter_map(|b| b["agentId"].as_str())
        .collect();
    let own_node = crate::node::available();
    let agents: Vec<Value> = AGENTS
        .iter()
        .map(|a| {
            let cli = locate_cli(a);
            let run = command_for(a);
            let binding = roster
                .iter()
                .find(|b| b["agentId"].as_str() == Some(a.id))
                .cloned();
            // What stands between this row and Connect, so every screen names
            // the same next step: the CLI itself, or only the adapter that
            // drives it (Claude, Codex) - which Connect can fetch on its own.
            let setup = match (&cli, &run) {
                (None, _) => Some("cli"),
                (Some(_), None) => Some("adapter"),
                _ => None,
            };
            // What is left to install can't run without a Node this machine
            // doesn't have (none at all, or one too old for the adapter).
            let lacks_node = setup.is_some() && lacks_node(a);
            json!({
                "id": a.id,
                "label": a.label,
                // CLI the user signs in to; npx can fetch an adapter, not an account.
                "cli": a.cli,
                "cliFound": cli.is_some(),
                // shown verbatim whenever this row can't connect yet, and
                // handed over for a terminal: all of it, not the next step
                "install": manual_install(a),
                "cliPath": cli,
                // "how would this start", or null when it can't
                "command": run.as_ref().map(|(_, c)| c.clone()),
                "via": run.as_ref().map(|(s, _)| *s),
                "setup": setup,
                // Install / Connect fetches OpenPrompt's own Node.js first, and
                // the row says so before the button is pressed
                "fetchesNode": lacks_node && own_node,
                // no Node, and no build of it to fetch for this computer:
                // Install would only fail, so the row sends them to nodejs.org
                "needsNode": lacks_node && !own_node,
                "connected": connected_ids.contains(&a.id),
                // the team does not allow it: not connectable, and never run
                "blocked": !crate::policy::agent_allowed(a.id),
                // its CLI refused Connect's flags; the row offers Update
                "outdated": is_outdated(a.id),
                // handshake metadata when this row is connected
                "binding": binding,
                // connected, but its usage needs something only the user can do
                "usageHint": binding.is_some().then(|| crate::gateway::usage_hint(a.id)).flatten(),
            })
        })
        .collect();
    json!({
        // Shared roster; with none, Enhance / Commit use the hosted API and
        // Agent Mode has nothing to run on.
        "bound": connected(),
        // first connected binding, for older UI that still reads singular
        "binding": roster.first().cloned().unwrap_or_else(|| json!({})),
        "bindings": roster,
        "agents": agents,
        // Feature toggles follow the connection until explicitly overridden.
        "enhanceAgent": enhance_on(),
        "commitAgent": commit_on(),
        "npx": locate("npx").is_some(),
    })
}

/// Last `--version` answer per CLI path, and when that scan ran.
static CLI_VERSIONS: Mutex<(u64, Vec<(String, Option<String>)>)> = Mutex::new((0, Vec::new()));

/// How long a version scan stands before a status call redoes it.
const VERSIONS_EVERY_MS: u64 = 5 * 60_000;

/// [`detect`] plus each installed CLI's last known `--version`.
///
/// The version is only a label. Starting every CLI to read it — and the sign-in
/// probe beside it — is [`detect_probed`], which the Refresh button calls.
/// [`HEALTH_EVENT`] still brings the views back when that scan finds something new.
pub fn detect_fresh() -> Value {
    // Reading the roster must not start a CLI. A tab opening this used to launch
    // every connected agent (`--version`, `models`) and a console flashed open.
    apply_cached_versions(detect())
}

/// The roster, plus a fresh version and sign-in check. The Refresh button asks
/// for this. A tab opening the same list does not.
pub fn detect_probed() -> Value {
    refresh_probes();
    let out = detect();
    let paths: Vec<String> = out["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["cliPath"].as_str().map(str::to_string))
        .collect();
    let stale = {
        let scan = CLI_VERSIONS.lock().unwrap_or_else(|e| e.into_inner());
        crate::store::now_ms() >= scan.0 + VERSIONS_EVERY_MS
            || paths.iter().any(|p| !scan.1.iter().any(|(q, _)| q == p))
    };
    if stale && crate::main_window_on_screen() {
        rescan_versions(paths);
    }
    apply_cached_versions(out)
}

fn apply_cached_versions(mut out: Value) -> Value {
    let scan = CLI_VERSIONS.lock().unwrap_or_else(|e| e.into_inner());
    for a in out["agents"].as_array_mut().into_iter().flatten() {
        let known = a["cliPath"]
            .as_str()
            .and_then(|p| scan.1.iter().find(|(q, _)| q == p));
        if let Some((_, version)) = known {
            a["cliVersion"] = json!(version);
        }
    }
    out
}

/// Ask each CLI at `paths` for its version on a background thread, one scan at a
/// time, and tell the views when anything came back different.
fn rescan_versions(paths: Vec<String>) {
    static SCANNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if SCANNING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let fresh: Vec<(String, Option<String>)> = paths
            .into_iter()
            .map(|p| {
                let version = version_of(&p);
                (p, version)
            })
            .collect();
        let changed = {
            let mut scan = CLI_VERSIONS.lock().unwrap_or_else(|e| e.into_inner());
            let changed = fresh
                .iter()
                .any(|(p, v)| scan.1.iter().find(|(q, _)| q == p).map(|(_, w)| w) != Some(v));
            *scan = (crate::store::now_ms(), fresh);
            changed
        };
        SCANNING.store(false, std::sync::atomic::Ordering::SeqCst);
        if changed {
            crate::account::emit(HEALTH_EVENT, json!({}));
        }
    });
}

/// Event the Agents view reloads on when a probe changed what it knows.
pub const HEALTH_EVENT: &str = "agent-health";

/// Re-run the health probe for every connected CLI, at most once a minute and
/// never on the caller's thread. When anything changed, [`HEALTH_EVENT`] tells
/// the view to reload, so the note is on screen before the user presses Send.
///
/// The answer at Connect goes stale the moment a session expires: Cursor and
/// Antigravity kept saying Connected until a run eventually failed on them,
/// which for Antigravity is a timeout minutes into a task. Per agent:
/// - Cursor, Antigravity: `--list-models` / `models` - a signed-out CLI says so.
/// - Codex: `codex login status`.
/// - Claude: the usage endpoint, in `gateway.rs` (its token is in the keychain).
/// - Copilot: no offline check; a run's own sign-in error is kept from the run.
///
/// A CLI that fails for another reason (network, timeout) is a `problem` too:
/// a run would only fail on it later, after its whole budget.
pub fn refresh_probes() {
    const EVERY_MS: u64 = 60_000;
    static LAST: Mutex<u64> = Mutex::new(0);
    // The plan refresh reloads the Agent Mode view every minute, tray included.
    // A probe starts every connected CLI, and nobody is reading the answer.
    if !crate::main_window_on_screen() {
        return;
    }
    let now = crate::store::now_ms();
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if now < *last + EVERY_MS {
            return;
        }
        *last = now;
    }
    std::thread::spawn(move || {
        let mut changed = false;
        for a in AGENTS.iter() {
            // Only what the user connected: probing the rest starts CLIs they
            // never asked us to run.
            if binding_for(a.id).is_none() {
                continue;
            }
            let Some(path) = locate_cli(a) else { continue };
            let verdict = if let Some(args) = a.list_models {
                match print_prompt(&path, args, "", "", a.label, MODELS_TIMEOUT, false) {
                    Ok(_) => Ok(()),
                    Err(e) => Err(e),
                }
            } else if a.id == "codex" {
                codex_login_status(&path)
            } else {
                continue;
            };
            changed |= note_probe(a, verdict);
        }
        if changed {
            crate::account::emit(HEALTH_EVENT, json!({}));
        }
    });
}

/// The CLI's own "is anyone signed in", where it has one. `Ok` is "can't tell".
fn sign_in_status(a: &Agent, path: &str) -> Result<(), String> {
    match a.id {
        "codex" => codex_login_status(path),
        "claude" => claude_auth_status(path),
        _ => Ok(()),
    }
}

/// `claude auth status` prints `{"loggedIn": false, …}` when nobody is. An
/// older Claude Code without the command prints no JSON: that is "can't tell".
fn claude_auth_status(path: &str) -> Result<(), String> {
    let out = spawnable(path, &["auth".into(), "status".into()])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't start Claude Code: {e}"))?;
    let status: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    if status["loggedIn"] == json!(false) {
        Err("Not signed in. Run `claude auth login` in a terminal, then Refresh.".into())
    } else {
        Ok(())
    }
}

/// `codex login status` exits non-zero and says "Not logged in" when it is.
fn codex_login_status(path: &str) -> Result<(), String> {
    let out = spawnable(path, &["login".into(), "status".into()])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't start Codex: {e}"))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.success() && !text.to_ascii_lowercase().contains("not logged in") {
        Ok(())
    } else {
        Err(format!(
            "Not logged in. {}",
            text.trim().lines().next().unwrap_or("")
        ))
    }
}

/// File a probe's verdict on the binding: a sign-in error under `authError`,
/// any other failure under `problem`, success clears both. True when it changed.
fn note_probe(a: &Agent, verdict: Result<(), String>) -> bool {
    match verdict {
        Ok(()) => note_auth_error(a.id, None) | note_problem(a.id, None),
        Err(e) if is_auth_error(&e) => {
            let msg = format!(
                "{} isn't signed in. Run `{}` in a terminal and sign in, then Refresh.",
                a.label, a.cli
            );
            note_problem(a.id, None) | note_auth_error(a.id, Some(&msg))
        }
        Err(e) => {
            let first = e
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim();
            let msg = format!(
                "{} isn't answering: {}",
                a.label,
                crate::agents::truncate_chars(first, 160)
            );
            note_auth_error(a.id, None) | note_problem(a.id, Some(&msg))
        }
    }
}

fn try_spawn(argv: &[String]) -> Result<Conn, String> {
    let mut cmd = crate::proc::command(&argv[0]);
    cmd.args(&argv[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut cmd = with_login_path(cmd);
    // An adapter OpenPrompt installed carries no CLI of its own; hand it the
    // one on this machine.
    if let Some((key, cli)) = adapter_env(argv) {
        cmd.env(key, cli);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let stdin = child.stdin.take().ok_or("no stdin")?;
    let (tx, rx) = channel();
    // Drain both pipes; a full stderr pipe blocks the agent mid-write.
    for (pipe, wrap) in [
        (
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
            true,
        ),
        (
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
            false,
        ),
    ] {
        let Some(pipe) = pipe else { continue };
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                let msg = if wrap { Ok(line) } else { Err(line) };
                if tx.send(msg).is_err() {
                    return;
                }
            }
        });
    }
    Ok(Conn {
        child,
        stdin,
        rx,
        stderr: String::new(),
        id: 0,
        text: String::new(),
        idle: false,
        allow: false,
        input_tokens: 0,
        output_tokens: 0,
    })
}

/// Answer `session/request_permission`; Agent Mode picks allow, others cancel.
fn permission_outcome(params: &Value, allow: bool) -> Value {
    let chosen = if allow {
        params["options"]
            .as_array()
            .into_iter()
            .flatten()
            // allow_always first: one grant covers the rest of the sub-task
            .find(|o| matches!(o["kind"].as_str(), Some("allow_always")))
            .or_else(|| {
                params["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|o| matches!(o["kind"].as_str(), Some("allow_once")))
            })
            .and_then(|o| o["optionId"].as_str())
    } else {
        None
    };
    match chosen {
        Some(id) => json!({ "outcome": "selected", "optionId": id }),
        None => json!({ "outcome": "cancelled" }),
    }
}

/// Start one resolved command.
fn spawn(command: &str) -> Result<Conn, String> {
    let argv = argv(command);
    let first = argv.first().cloned().ok_or("No agent command")?;
    try_spawn(&argv).map_err(|e| format!("Couldn't start {first}: {e}"))
}

impl Conn {
    fn send(&mut self, msg: &Value) -> Result<(), String> {
        writeln!(self.stdin, "{msg}").map_err(|e| format!("Agent stopped listening: {e}"))?;
        self.stdin
            .flush()
            .map_err(|e| format!("Agent stopped listening: {e}"))
    }

    /// Next JSON-RPC reply; notifications are absorbed, requests answered.
    /// `idle` is the silence budget: any stdout line pushes the deadline out.
    fn next(&mut self, deadline: &mut Instant, idle: Option<Duration>) -> Result<Value, String> {
        loop {
            if aborted() {
                return Err(CANCELLED.into());
            }
            // Sleep in short slices, not to the full budget, so Stop is felt now.
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("The agent timed out.".into());
            }
            let line = match self.rx.recv_timeout(left.min(ABORT_POLL)) {
                Ok(Ok(line)) => {
                    if let Some(d) = idle {
                        *deadline = Instant::now() + d;
                    }
                    line
                }
                Ok(Err(err)) => {
                    self.stderr = err;
                    continue;
                }
                Err(RecvTimeoutError::Timeout) if Instant::now() < *deadline => continue,
                Err(RecvTimeoutError::Timeout) => return Err("The agent timed out.".into()),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(match self.stderr.trim() {
                        "" => "The agent exited before answering.".into(),
                        e => format!(
                            "The agent exited: {}",
                            e.chars().take(200).collect::<String>()
                        ),
                    })
                }
            };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue; // a non-JSON line on stdout isn't ours to interpret
            };
            match msg["method"].as_str() {
                Some("session/update") => self.absorb(&msg["params"]["update"]),
                // Any request from the agent.
                Some(method) => {
                    if let Some(id) = msg.get("id").filter(|v| !v.is_null()) {
                        let reply = if method == "session/request_permission" {
                            // The index tools only read, so read-only sessions run them too.
                            let allow = self.allow || crate::mcp::is_own_tool(&msg["params"]);
                            let outcome = permission_outcome(&msg["params"], allow);
                            json!({"jsonrpc":"2.0","id":id,"result":{"outcome":outcome}})
                        } else {
                            json!({"jsonrpc":"2.0","id":id,
                                   "error":{"code":-32601,"message":format!("{method} is not supported")}})
                        };
                        self.send(&reply)?;
                    }
                }
                None => return Ok(msg),
            }
        }
    }

    /// Fold one `session/update` into the accumulated reply.
    fn absorb(&mut self, update: &Value) {
        let joined = |blocks: &Value| -> String {
            blocks
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|c| c["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("")
                })
                .unwrap_or_default()
        };
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                if let Some(t) = update["content"]["text"].as_str() {
                    self.text.push_str(t);
                    crate::live::text(t);
                }
            }
            // Protocol v2 upsert: a `content` array replaces what came before.
            Some("agent_message") => {
                if update["content"].is_array() {
                    self.text = joined(&update["content"]);
                    crate::live::set_text(&self.text);
                }
            }
            // The agent's tools, as it uses them: title, kind, the files touched.
            Some("tool_call") | Some("tool_call_update") => live_tool_call(update),
            // The agent's own to-do list.
            Some("plan") => {
                let entries: Vec<Value> = update["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|e| {
                        json!({
                            "text": e["content"].as_str().unwrap_or(""),
                            "status": match e["status"].as_str() {
                                Some("in_progress") => "running",
                                Some("completed") => "done",
                                _ => "pending",
                            },
                        })
                    })
                    .collect();
                crate::live::todos(entries);
            }
            Some("state_update") => {
                if update["state"] == "idle" {
                    self.idle = true;
                }
                self.take_usage(update);
            }
            _ => self.take_usage(update),
        }
    }

    fn take_usage(&mut self, v: &Value) {
        let (input, output) = usage_of(v);
        if input + output > 0 {
            self.input_tokens = input;
            self.output_tokens = output;
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.call_within(method, params, TIMEOUT, false)
    }

    /// Like [`Conn::call`], with an explicit timeout.
    /// `idle`: the budget is silence; a still-streaming agent is not killed.
    fn call_within(
        &mut self,
        method: &str,
        params: Value,
        budget: Duration,
        idle: bool,
    ) -> Result<Value, String> {
        self.id += 1;
        let id = self.id;
        self.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        let mut deadline = Instant::now() + budget;
        loop {
            let msg = self.next(&mut deadline, idle.then_some(budget))?;
            if msg["id"].as_i64() != Some(id) {
                continue;
            }
            if let Some(e) = msg["error"]["message"].as_str() {
                // Some agents put the real cause in `data.details` and leave
                // `message` as a bare "Internal error"; keep both.
                return Err(match msg["error"]["data"]["details"].as_str() {
                    Some(d) if !d.is_empty() => format!("{e}: {d}"),
                    _ => e.to_string(),
                });
            }
            return Ok(msg["result"].clone());
        }
    }
}

/// One ACP `tool_call` / `tool_call_update` into the live view. The first
/// carries title, kind and locations; updates may carry any subset, and the
/// `content` of an edit names the file in its `diff` block.
fn live_tool_call(update: &Value) {
    let id = update["toolCallId"].as_str().unwrap_or("");
    if id.is_empty() {
        return;
    }
    let title = update["title"].as_str().unwrap_or("");
    let kind = update["kind"].as_str().unwrap_or("other");
    let status = match update["status"].as_str() {
        Some("completed") => "done",
        Some("failed") => "error",
        _ => "running",
    };
    let path = update["locations"][0]["path"]
        .as_str()
        .or_else(|| {
            update["content"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|c| c["type"] == "diff")
                .and_then(|c| c["path"].as_str())
        })
        .or_else(|| update["rawInput"]["path"].as_str())
        .or_else(|| update["rawInput"]["file_path"].as_str());
    // A diff block on an update marks the tool as an edit whatever it was called.
    let kind = if kind == "other"
        && update["content"]
            .as_array()
            .is_some_and(|a| a.iter().any(|c| c["type"] == "diff"))
    {
        "edit"
    } else {
        kind
    };
    crate::live::tool(id, kind, title, path, status);
}

/// The Claude / Codex adapters carry a ~300MB native binary. A half-written npx
/// cache entry only shows itself here, as an executable the OS refuses to run.
fn explain(err: String) -> String {
    let broken = [
        "system error -88",
        "EBADMACHO",
        "failed to launch",
        "not found. Reinstall",
        "platform package found. Reinstall",
        "Missing optional dependency",
    ];
    // npm skips a failed optional dependency without failing the install, and
    // these CLIs keep their real binary in one - so the install "worked" and the
    // program then has nothing to run. Installing it again is the repair.
    let hint = broken
        .iter()
        .any(|m| err.contains(m))
        .then_some(BROKEN_INSTALL);
    // Adapters answer with a whole Node stack trace in one JSON-RPC message.
    // The first line is the part anyone can act on; the rest is a wall.
    let head: String = err
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect();
    match hint {
        Some(h) => format!("{head}\n\n{h}"),
        None => head,
    }
}

/// [`explain`]'s note on an install that is missing its binary. Connect reads
/// it as "needs an update", since Update installs it again.
const BROKEN_INSTALL: &str = "Its install is incomplete. Press Update to install it again.";

/// Spawn an agent and complete the ACP handshake. With `index`, the session
/// gets OpenPrompt's MCP server: the index of every folder of the project
/// `cwd` belongs to, not just `cwd`.
fn connect(command: &str, cwd: &Path, index: bool) -> Result<(Conn, i64, Value), String> {
    let mut c = spawn(command)?;
    // Send both v1 and v2 handshake fields; each side ignores the other.
    let info = json!({"name":"openprompt","title":"OpenPrompt","version":env!("APP_VERSION")});
    let init = c
        .call_within(
            "initialize",
            json!({
                "protocolVersion": 2,
                "capabilities": {},
                "clientCapabilities": {},
                "info": info,
                "clientInfo": info,
            }),
            HANDSHAKE,
            false,
        )
        .map_err(explain)?;
    let protocol = init["protocolVersion"].as_i64().unwrap_or(1);
    // ACP requires an absolute cwd, and rejects the request outright otherwise.
    let cwd = std::fs::canonicalize(cwd).map_err(|e| format!("{}: {e}", cwd.display()))?;
    let servers = if index {
        crate::mcp::acp_servers(&cwd.to_string_lossy())
    } else {
        json!([])
    };
    let session = c
        .call_within(
            "session/new",
            json!({ "cwd": cwd, "mcpServers": servers }),
            HANDSHAKE,
            false,
        )
        .map_err(explain)?;
    // v1 reports the agent under `agentInfo`, v2 under `info`.
    let agent = if init["agentInfo"].is_object() {
        init["agentInfo"].clone()
    } else {
        init["info"].clone()
    };
    let meta = json!({
        "command": command,
        "protocol": protocol,
        "agent": agent["title"].as_str().or(agent["name"].as_str()),
        "agentVersion": agent["version"].as_str(),
        "sessionId": session["sessionId"].as_str(),
        "models": session_models(&session),
    });
    Ok((c, protocol, meta))
}

/// Run the handshake for one agent and report what it offered.
pub fn check(agent_id: Option<&str>, command: Option<&str>) -> Result<Value, String> {
    // Print-mode CLI: located + `--version` is the handshake.
    if let Some(a) = agent_id.and_then(agent).filter(|a| a.print.is_some()) {
        let path = locate_cli(a).ok_or_else(|| not_on_path(a))?;
        let version = version_of(&path);
        let (models, auth_error) = a
            .list_models
            .map(|args| cli_models(&path, args))
            .unwrap_or_default();
        return Ok(json!({
            "command": path,
            "agentId": a.id,
            "label": a.label,
            "agent": a.label,
            "agentVersion": version,
            "cliVersion": version,
            "models": models,
            // Present only when the CLI told us nobody is signed in. Absent is
            // "no evidence of a problem", not "definitely signed in".
            "authError": auth_error,
            "at": crate::store::now_ms(),
        }));
    }
    let cmd = setup_command(agent_id, command)?;
    let home = crate::paths::home_dir();
    let a = agent_id.and_then(agent);
    // An adapter can refuse the session when nobody is signed in to its CLI.
    // That is the row's next step (Sign in), not a failed connect: keep the
    // binding, and the full handshake runs again once the sign-in has worked.
    let (mut meta, refused) = match connect(&cmd, &home, false) {
        Ok((_, _, meta)) => (meta, None),
        Err(e) if is_auth_error(&e) => (
            json!({ "command": cmd, "agent": a.map(|a| a.label) }),
            Some(e),
        ),
        Err(e) => return Err(explain_connect(a, &cmd, e)),
    };
    // `agent` is initialize's name; `agentId` is the AGENTS row.
    meta["agentId"] = json!(a.map(|a| a.id).unwrap_or("custom"));
    meta["label"] = json!(a.map(|a| a.label));
    let path = a.and_then(locate_cli);
    meta["cliVersion"] = json!(path.as_deref().and_then(version_of));
    // The handshake opens a session whether or not an account is behind it.
    // Claude and Codex can say up front; the rest start clear and are filled in
    // by [`note_auth_error`] the first time a prompt says nobody is signed in.
    let signed_out = a
        .zip(path)
        .and_then(|(a, path)| sign_in_status(a, &path).err())
        .filter(|e| is_auth_error(e));
    meta["authError"] = json!(signed_out.or(refused));
    meta["at"] = json!(crate::store::now_ms());
    Ok(meta)
}

/// A failed Connect in words a user can act on, the CLI's own output after a
/// blank line - the UI shows only the first part where it must not confuse.
fn explain_connect(a: Option<&'static Agent>, cmd: &str, err: String) -> String {
    if is_cancel(&err) {
        return err;
    }
    let label = a.map_or("The agent", |a| a.label);
    let lower = err.to_lowercase();
    if err.contains(BROKEN_INSTALL) {
        if let Some(a) = a {
            set_outdated(a.id, true);
        }
        return format!("{label} needs an update to connect.\n\n{err}");
    }
    let summary = if [
        "unknown flag",
        "unknown option",
        "unexpected argument",
        "unrecognized",
    ]
    .iter()
    .any(|m| lower.contains(m))
    {
        // It started, then refused the flags we connect with: the CLI predates
        // them, or it's another program with this name (AWS Copilot's `copilot`
        // answers "✘ unknown flag: --acp").
        if let Some(a) = a {
            set_outdated(a.id, true);
        }
        let program = argv(cmd).into_iter().next().unwrap_or_default();
        let cli = a.map_or("it", |a| a.cli);
        return format!(
            "{label} needs an update to connect.\n\n{program} (maybe not {label}, or an old \
             {cli}): {err}"
        );
    } else if lower.contains("timed out") {
        format!("{label} took too long to answer.")
    } else {
        format!("{label} didn't start.")
    };
    format!("{summary}\n\n{err}")
}

/// The sign-in problem recorded on this agent's binding, if any.
pub fn auth_error_of(agent_id: &str) -> Option<String> {
    binding_field(agent_id, "authError")
}

/// Why a run on this agent would fail right now: a sign-in that is gone, or a
/// CLI the last probe could not get an answer from. `None` is "no known reason".
pub fn problem_of(agent_id: &str) -> Option<String> {
    auth_error_of(agent_id).or_else(|| binding_field(agent_id, "problem"))
}

fn binding_field(agent_id: &str, key: &str) -> Option<String> {
    binding_for(agent_id)
        .and_then(|b| b[key].as_str().map(str::to_string))
        .filter(|e| !e.is_empty())
}

/// Remember (or clear) a non-sign-in reason the agent cannot run right now.
pub fn note_problem(agent_id: &str, problem: Option<&str>) -> bool {
    set_binding_field(agent_id, "problem", problem)
}

/// Remember (or clear) "this agent has nobody signed in to it".
///
/// The probe at Connect only reaches print-mode CLIs. Everything else finds out
/// the first time it is actually used, and that answer is worth keeping: without
/// it the agent sits in Settings looking connected while every prompt fails.
pub fn note_auth_error(agent_id: &str, error: Option<&str>) -> bool {
    set_binding_field(agent_id, "authError", error)
}

/// Write one field on the agent's binding; true when the value changed.
fn set_binding_field(agent_id: &str, key: &str, value: Option<&str>) -> bool {
    let mut changed = false;
    let _ = crate::store::update(|store| {
        let Some(list) = store["settings"]["agents"].as_array_mut() else {
            return Ok(());
        };
        for b in list.iter_mut() {
            if b["agentId"].as_str() != Some(agent_id) {
                continue;
            }
            let next = value.map_or(Value::Null, |e| json!(e));
            // Only write when it changes; this runs on every prompt.
            if b[key] != next {
                b[key] = next;
                changed = true;
            }
        }
        Ok(())
    });
    changed
}

/// Send one prompt in `cwd` and return everything the agent said.
pub fn prompt(cwd: &str, text: &str) -> Result<String, String> {
    // Dev / pinned override: one command, no roster.
    if let Some(cmd) = std::env::var("OPENPROMPT_ACP_CMD")
        .ok()
        .filter(|c| !c.trim().is_empty())
    {
        return acp_prompt(&cmd, cwd, text, TIMEOUT, false, None, false, false).map(|o| o.text);
    }
    // Enhance / Commit: one-shot answers via a connected CLI.
    let ids = available_agent_ids();
    if ids.is_empty() {
        return Err("No agent is connected - connect one in Settings.".into());
    }
    let cooling = crate::gateway::cooling();
    // Skip quota-over agents; exhausted CLIs hang until the timeout.
    let dead = crate::gateway::exhausted();
    let mut order: Vec<&str> = ids
        .iter()
        .copied()
        .filter(|id| !cooling.iter().any(|c| c == *id))
        .collect();
    order.extend(
        ids.iter()
            .copied()
            .filter(|id| cooling.iter().any(|c| c == *id)),
    );
    order.retain(|id| !dead.iter().any(|d| d == *id));
    if order.is_empty() {
        return Err("Every connected agent is out of quota.".into());
    }
    let mut last = String::new();
    for id in order {
        match prompt_agent(id, cwd, text) {
            Ok(out) => {
                crate::gateway::record(id, "ok");
                // It answered, so whatever we thought about its sign-in is stale.
                note_auth_error(id, None);
                return Ok(out);
            }
            // Stopped by the user: not a failure, and not a reason to try the next.
            Err(e) if is_cancel(&e) => return Err(e),
            Err(e) => {
                let limit = is_limit_error(&e);
                crate::gateway::record(id, if limit { "limit" } else { "error" });
                if is_auth_error(&e) {
                    note_auth_error(id, Some(&e));
                }
                last = e;
            }
        }
    }
    Err(last)
}

/// One-shot answer (Enhance, commit message) from whichever provider should
/// take it, continuing to the next when one is out of quota.
///
/// `cli` is the connected-CLI walk ([`prompt`], every activated CLI in turn) and
/// `api` the hosted OpenPrompt route (Bedrock on OpenPrompt's AWS account). Both
/// are activated providers, so "continue when quota runs out" covers the hop
/// between them in either direction: on Pro and Team, "Prioritize OpenPrompt"
/// puts the hosted route first unless it is cooling down after a limit;
/// otherwise the CLIs go first. With failover off, only the first side runs.
/// `use_cli` is the per-feature toggle (Enhance / commit with the agent).
pub fn oneshot(
    use_cli: bool,
    cli: &dyn Fn() -> Result<String, String>,
    api: &dyn Fn() -> Result<String, String>,
) -> Result<String, String> {
    let settings = crate::store::read_store()["settings"].clone();
    let mode = &settings["agentMode"];
    let failover = mode["failover"].as_bool().unwrap_or(true);
    let prefer_hosted = crate::account::paid_plan_cached()
        && mode["preferOpenPrompt"].as_bool().unwrap_or(true)
        && !crate::gateway::cooling().iter().any(|c| c == HOSTED_ROUTE);
    let api_recorded = || {
        let out = api();
        match &out {
            Ok(_) => crate::gateway::record(HOSTED_ROUTE, "ok"),
            Err(e) => crate::gateway::record(
                HOSTED_ROUTE,
                if is_limit_error(e) { "limit" } else { "error" },
            ),
        }
        out
    };
    if !use_cli {
        return api_recorded();
    }
    let order: [&dyn Fn() -> Result<String, String>; 2] = if prefer_hosted {
        [&api_recorded, cli]
    } else {
        [cli, &api_recorded]
    };
    let mut last = String::new();
    for (i, run) in order.iter().enumerate() {
        match run() {
            Ok(out) => return Ok(out),
            // a spent daily allowance covers the next provider too
            Err(e) if is_cancel(&e) || crate::account::is_spent(&e) => return Err(e),
            Err(e) => {
                if i == 0 && !failover {
                    return Err(e);
                }
                if !last.is_empty() {
                    last.push_str(" / ");
                }
                last.push_str(&e);
            }
        }
    }
    Err(last)
}

/// Connected agent ids in table order.
pub fn available_agent_ids() -> Vec<&'static str> {
    let connected = bindings();
    AGENTS
        .iter()
        .filter(|a| {
            connected
                .iter()
                .any(|b| b["agentId"].as_str() == Some(a.id))
        })
        .map(|a| a.id)
        .collect()
}

/// Agent ids whose CLI or adapter is on PATH.
pub fn installed_agent_ids() -> Vec<&'static str> {
    AGENTS
        .iter()
        .filter(|a| command_for(a).is_some())
        .map(|a| a.id)
        .collect()
}

/// One prompt to a specific agent; answer-sized, no file edits.
pub fn prompt_agent(agent_id: &str, cwd: &str, text: &str) -> Result<String, String> {
    prompt_agent_within(agent_id, cwd, text, TIMEOUT, false, false, "plan", None).map(|o| o.text)
}

/// Reply text plus tokens billed for the turn.
pub struct PromptOut {
    pub text: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

fn estimated_out(prompt: &str, text: String) -> PromptOut {
    PromptOut {
        input_tokens: estimate_tokens(prompt),
        output_tokens: estimate_tokens(&text),
        text,
    }
}

/// ~4 characters per token - used when a local CLI doesn't report usage.
fn estimate_tokens(s: &str) -> u64 {
    let n = s.chars().count() as u64;
    if n == 0 {
        0
    } else {
        n.div_ceil(4)
    }
}

/// `usage.inputTokens` / `outputTokens` on a prompt result or `state_update`.
fn usage_of(v: &Value) -> (u64, u64) {
    let u = if v["usage"].is_object() {
        &v["usage"]
    } else {
        v
    };
    (
        u["inputTokens"]
            .as_u64()
            .or_else(|| u["input_tokens"].as_u64())
            .unwrap_or(0),
        u["outputTokens"]
            .as_u64()
            .or_else(|| u["output_tokens"].as_u64())
            .unwrap_or(0),
    )
}

/// Agent Mode sub-task: long budget, print-mode flags that allow edits, and
/// optionally a model for this call only rather than the one the agent is
/// bound to. A team agent carries its own model the way an agent definition
/// names one in front matter, and Automatic sizes one to the step; either has
/// to win for this call only - the binding is shared by every other use of the
/// same CLI. `None` keeps the binding's model.
pub fn prompt_agent_task_on(
    agent_id: &str,
    cwd: &str,
    text: &str,
    kind: &str,
    model: Option<&str>,
) -> Result<PromptOut, String> {
    prompt_agent_within(agent_id, cwd, text, TASK_TIMEOUT, true, true, kind, model)
}

/// Agent Mode sub-task that must not change files: Plan mode, and the team
/// coordinator. Long budget, the agent may read the repo and run read-only
/// commands, but edits are neither permitted nor offered as a tool.
pub fn prompt_agent_task_readonly(
    agent_id: &str,
    cwd: &str,
    text: &str,
    kind: &str,
    model: Option<&str>,
) -> Result<PromptOut, String> {
    prompt_agent_within(agent_id, cwd, text, TASK_TIMEOUT, true, false, kind, model)
}

/// Model ids this connected agent listed at connect time (`(id, label)`),
/// in the order the CLI offered them. Empty when it offers no choice.
pub fn offered_models(agent_id: &str) -> Vec<(String, String)> {
    let bad = unusable_models(agent_id);
    binding_for(agent_id)
        .and_then(|b| b["models"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|m| {
            let id = m["id"].as_str()?.trim();
            (!id.is_empty() && !bad.iter().any(|u| u == id)).then(|| {
                (
                    id.to_string(),
                    m["label"].as_str().unwrap_or(id).to_string(),
                )
            })
        })
        .collect()
}

/// The model the user pinned on this agent's binding in Settings, if any.
/// Automatic routing never overrides an explicit pick.
pub fn bound_model(agent_id: &str) -> Option<String> {
    model_for(agent_id)
}

/// The Agent Mode building block behind both fronts above.
#[allow(clippy::too_many_arguments)]
fn prompt_agent_within(
    agent_id: &str,
    cwd: &str,
    text: &str,
    budget: Duration,
    task: bool,
    allow: bool,
    kind: &str,
    // Model for this call only, overriding the agent's binding.
    on_model: Option<&str>,
) -> Result<PromptOut, String> {
    let a = agent(agent_id).ok_or_else(|| format!("Unknown agent: {agent_id}"))?;
    // Chat and work steps wait for silence, not wall-clock; Enhance / plan stay
    // a hard ceiling so a wedged oneshot cannot pin the tray.
    let idle = task || kind == "chat";
    // Require the CLI grant here so Enhance / Agent Mode cannot bypass Connect.
    crate::permissions::require(
        &format!("cli:{}", a.id),
        "start this coding agent on your machine and give it your project folders",
    )?;
    let b = binding_for(a.id)
        .ok_or_else(|| format!("{} isn't connected - connect it in Settings.", a.label))?;
    // A caller-named model wins over the binding for this call only. A model
    // this agent already refused is not tried again.
    let model = on_model
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_string)
        .or_else(|| model_for(a.id))
        .filter(|m| !unusable_models(a.id).iter().any(|u| u == m));
    let out = prompt_agent_on_model(
        a,
        &b,
        cwd,
        text,
        budget,
        task,
        allow,
        model.as_deref(),
        idle,
    );
    let out = match (out, model) {
        // The CLI lists the model but the account cannot run it ("Cannot use this
        // model"): remember that and answer on the CLI's default instead of failing
        // the step. The failing model is skipped by Automatic from now on.
        (Err(e), Some(m)) if is_model_error(&e) => {
            note_unusable_model(a.id, &m);
            crate::commands::log_line(&format!(
                "{}: model {m} refused ({e}); retrying on the default",
                a.label
            ));
            prompt_agent_on_model(a, &b, cwd, text, budget, task, allow, None, idle)
        }
        (out, _) => out,
    };
    // Agents with no provider quota (Copilot) show what our turns spent instead.
    if let Ok(o) = &out {
        crate::gateway::record_tokens(a.id, o.input_tokens + o.output_tokens);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn prompt_agent_on_model(
    a: &Agent,
    b: &Value,
    cwd: &str,
    text: &str,
    budget: Duration,
    task: bool,
    allow: bool,
    model: Option<&str>,
    idle: bool,
) -> Result<PromptOut, String> {
    // Edit-enabling flags (`--force`) only for a task that is allowed to edit.
    let print_args = if task && allow {
        a.print_task.or(a.print)
    } else {
        a.print
    };
    if let Some(args) = print_args {
        let bin = b["command"]
            .as_str()
            .filter(|c| still_there(c))
            .map(str::to_string)
            .or_else(|| locate_cli(a))
            .ok_or_else(|| format!("{} isn't connected - connect it in Settings.", a.label))?;
        // Print-mode CLIs take `--model`; omit it to keep the CLI default. It goes
        // *first*: `agy --print` reads the next argument as the prompt, so a flag
        // appended after it would become the prompt.
        let mut argv: Vec<&str> = Vec::with_capacity(args.len() + 2);
        if let Some(m) = model {
            argv.extend_from_slice(&["--model", m]);
        }
        argv.extend_from_slice(args);
        if idle {
            argv.extend_from_slice(a.print_mcp);
        }
        return print_prompt(&bin, &argv, cwd, text, a.label, budget, idle)
            .map(|t| estimated_out(text, t));
    }
    let command = b["command"]
        .as_str()
        // A binding stored before the cache lookup existed holds an `npx` line;
        // re-resolve it rather than pay the registry round-trip on every prompt.
        .filter(|c| !c.starts_with("npx ") && still_there(c))
        .map(str::to_string)
        .or_else(|| command_for(a).map(|(_, c)| c))
        .ok_or_else(|| format!("{} isn't connected - connect it in Settings.", a.label))?;
    // Agent Mode runs (work steps and chat) search the project index; one-shot
    // Enhance and commit asks already carry the context they need.
    acp_prompt(&command, cwd, text, budget, allow, model, idle, idle)
}

/// True if the agent refused the *model*, not the task: the CLI listed it but
/// the account behind it cannot run it, or the name is unknown to this version.
pub fn is_model_error(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    [
        "cannot use this model",
        "can't use this model",
        "model not available",
        "model is not available",
        "unknown model",
        "invalid model",
        "unsupported model",
        "no such model",
        "not have access to the model",
        "does not have access to model",
        "model not found",
    ]
    .iter()
    .any(|k| e.contains(k))
}

/// Models this agent has refused; kept on its binding so Automatic skips them
/// across restarts. Connect clears the list along with the rest of the binding.
pub fn unusable_models(agent_id: &str) -> Vec<String> {
    binding_for(agent_id)
        .and_then(|b| b["unusableModels"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|m| m.as_str().map(str::to_string))
        .collect()
}

fn note_unusable_model(agent_id: &str, model: &str) {
    let _ = crate::store::update(|store| {
        let Some(list) = store["settings"]["agents"].as_array_mut() else {
            return Ok(());
        };
        for b in list.iter_mut() {
            if b["agentId"].as_str() != Some(agent_id) {
                continue;
            }
            let bad = b["unusableModels"].as_array().cloned().unwrap_or_default();
            if !bad.iter().any(|m| m.as_str() == Some(model)) {
                let mut bad = bad;
                bad.push(json!(model));
                b["unusableModels"] = Value::Array(bad);
            }
        }
        Ok(())
    });
}

/// True if the error means out of quota rather than a broken CLI.
/// True if the agent refused because nobody is signed in to it.
///
/// A CLI can be installed, on PATH, and answer `--version` while having no
/// account behind it - Connect then succeeds and every prompt afterwards fails.
/// These are the phrases the agents we drive actually use; `cursor-agent` says
/// "Authentication required. Run 'agent login'", `agy` says "Authentication
/// required. Please visit the URL to log in".
pub fn is_auth_error(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    [
        "authentication required",
        "failed to authenticate",
        "not authenticated",
        "unauthenticated",
        "oauth session expired",
        "session expired",
        "could not be refreshed",
        "sign-in expired",
        "sign in expired",
        "not logged in",
        "not signed in",
        "please sign in",
        "sign in to view",
        "sign in to continue",
        "signed out",
        "login required",
        "sign-in required",
        "sign in required",
        "token expired",
        "token has expired",
        "expired token",
        "no active session",
        "codex login",
        "copilot login",
        "please log in",
        "please login",
        "run 'agent login'",
        "login first",
        "unauthorized",
        "invalid api key",
        "missing api key",
        "no credentials",
        "credentials not found",
        "401",
    ]
    .iter()
    .any(|k| e.contains(k))
}

pub fn is_limit_error(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    [
        "rate limit",
        "rate-limit",
        "ratelimit",
        "usage limit",
        "usage_limit",
        "usage cap",
        "hit your limit",
        "spend limit",
        "plan limit",
        "out of requests",
        "resource_exhausted",
        "resource exhausted",
        "quota",
        // the hosted Enhance / commit route and the daily allowance
        "402",
        "used all of",
        "allowance",
        "insufficient_quota",
        "credit balance",
        "throttl",
        "too many concurrent",
        "server busy",
        "token limit",
        "context length",
        "context window",
        "too many requests",
        "429",
        "overloaded",
        "capacity",
        "exhausted",
        "out of credits",
        "insufficient credits",
        "limit reached",
        "limit exceeded",
        "5-hour",
        "weekly limit",
        "daily limit",
    ]
    .iter()
    .any(|needle| e.contains(needle))
}

/// Whether a wait has run out.
///
/// Handshake and `--list-models` use wall-clock (`idle = false`): a ceiling.
/// Chat and Agent Mode steps use silence (`idle = true`): as long as the agent
/// is still talking, the turn is not killed because it ran long. Stop still
/// cancels immediately.
fn wait_expired(
    start: Instant,
    last_activity: Instant,
    now: Instant,
    budget: Duration,
    idle: bool,
) -> bool {
    let deadline = if idle {
        last_activity + budget
    } else {
        start + budget
    };
    now >= deadline
}

/// ACP path: handshake, one `session/prompt`, then pump until complete.
#[allow(clippy::too_many_arguments)]
fn acp_prompt(
    command: &str,
    cwd: &str,
    text: &str,
    budget: Duration,
    allow: bool,
    model: Option<&str>,
    idle: bool,
    index: bool,
) -> Result<PromptOut, String> {
    let (mut c, protocol, meta) = connect(command, Path::new(cwd), index)?;
    let sid = meta["sessionId"]
        .as_str()
        .ok_or("The agent opened no session - sign in with `claude` first.")?
        .to_string();

    // Set the model via adapter (`set_config_option`) or v2 (`session/set_model`).
    if let Some(m) = model {
        let set = json!({ "sessionId": &sid, "configId": "model", "value": m });
        if c.call("session/set_config_option", set).is_err() {
            let _ = c.call(
                "session/set_model",
                json!({ "sessionId": &sid, "modelId": m }),
            );
        }
    }

    c.text.clear();
    c.idle = false;
    c.allow = allow;
    let done = c.call_within(
        "session/prompt",
        json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": text }] }),
        budget,
        idle,
    )?;
    // v2 returns `{}` on accept; pump until idle. v1 finishes with `stopReason`.
    if protocol >= 2 && done["stopReason"].is_null() {
        let mut deadline = Instant::now() + budget;
        while !c.idle {
            c.next(&mut deadline, idle.then_some(budget))?;
        }
    }
    if let Some(reason) = done["stopReason"].as_str() {
        if reason == "refusal" {
            return Err("The agent declined to answer.".into());
        }
    }
    let reply = c.text.trim().to_string();
    if reply.is_empty() {
        return Err("The agent returned nothing.".into());
    }
    let (mut input, mut output) = usage_of(&done);
    if input + output == 0 {
        input = c.input_tokens;
        output = c.output_tokens;
    }
    if input + output == 0 {
        return Ok(estimated_out(text, reply));
    }
    Ok(PromptOut {
        text: reply,
        input_tokens: input,
        output_tokens: output,
    })
}

/// Print-mode prompt: `<bin> <args…> <text>` in `cwd`; stdout is the answer.
/// A `Command` for `bin`, routed around `cmd.exe` when it cannot carry `argv`.
///
/// A Windows command line cannot hold a literal newline through `cmd.exe`, and a
/// `.cmd` shim is how npm and Cursor put a CLI on PATH. So a multi-line prompt -
/// an ordinary prompt - cannot reach the CLI at all: the spawn fails with
/// "batch file arguments are invalid" before the program ever runs. These shims
/// ship a PowerShell twin beside them, and `powershell.exe` is a normal
/// executable that receives its arguments as an argv, newlines and all.
///
/// Only newlines defeat `cmd.exe` here - `%`, quotes and `&` are escaped
/// correctly by std - so the direct path stays the common one.
fn spawnable(bin: &str, argv: &[String]) -> Command {
    #[cfg(windows)]
    {
        let batch = Path::new(bin)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
        // A shim `proc::command` starts without cmd.exe carries any argv already.
        if batch
            && argv.iter().any(|a| a.contains('\n'))
            && !crate::proc::skips_shell(std::ffi::OsStr::new(bin))
        {
            let ps1 = Path::new(bin).with_extension("ps1");
            if ps1.is_file() {
                let mut cmd = crate::proc::command("powershell");
                cmd.args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                ])
                .arg(&ps1)
                .args(argv);
                return with_login_path(cmd);
            }
        }
    }
    let mut cmd = crate::proc::command(bin);
    cmd.args(argv);
    with_login_path(cmd)
}

/// Give a child the user's PATH.
///
/// Something OpenPrompt installed itself - an adapter in [`adapters_dir`], a
/// CLI its own npm put under [`crate::node::npm_prefix`] - also gets a Node
/// new enough for it at the front. Those are `#!/usr/bin/env node` scripts, or
/// start ones, and "the first node on PATH" can be years older than they need.
/// Nothing else is touched: the user's own programs run on the user's Node.
fn with_login_path(mut cmd: Command) -> Command {
    let Some(path) = login_path() else {
        return cmd;
    };
    let ours = [adapters_dir(), crate::node::npm_prefix()];
    // The program, or the script a `node <script>` runs.
    let own = std::iter::once(cmd.get_program())
        .chain(cmd.get_args().take(1))
        .map(Path::new)
        .any(|p| ours.iter().any(|dir| p.starts_with(dir)));
    let node_dir = own
        .then(adapter_node)
        .flatten()
        .and_then(|node| Path::new(&node).parent().map(Path::to_path_buf));
    let fronted = node_dir.and_then(|dir| {
        std::env::join_paths(std::iter::once(dir).chain(std::env::split_paths(path))).ok()
    });
    match fronted {
        Some(fronted) => cmd.env("PATH", fronted),
        None => cmd.env("PATH", path),
    };
    cmd
}

fn print_prompt(
    bin: &str,
    args: &[&str],
    cwd: &str,
    text: &str,
    label: &str,
    budget: Duration,
    idle: bool,
) -> Result<String, String> {
    use std::io::Read;
    let mut argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    // `--list-models` takes no prompt; a real prompt is never empty.
    if !text.is_empty() {
        argv.push(text.to_string());
    }
    let mut cmd = spawnable(bin, &argv);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if !cwd.is_empty() {
        cmd.current_dir(cwd);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Couldn't start {label}: {e}"))?;
    // stderr drains off-thread so a chatty CLI can't deadlock on a full pipe;
    // stdout comes back line by line so the chat can show the work as it happens.
    let err_h = {
        let mut r: Box<dyn Read + Send> = Box::new(child.stderr.take().ok_or("no stderr")?);
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            buf
        })
    };
    let (line_tx, line_rx) = channel::<String>();
    {
        let out = child.stdout.take().ok_or("no stdout")?;
        std::thread::spawn(move || {
            for line in BufReader::new(out).split(b'\n') {
                let Ok(bytes) = line else { break };
                if line_tx
                    .send(String::from_utf8_lossy(&bytes).into_owned())
                    .is_err()
                {
                    break;
                }
            }
        });
    }
    // `stream-json` (Cursor): NDJSON events folded into text + live activity.
    // Anything else: stdout is the answer, shown line by line as it lands.
    let ndjson = args.contains(&"stream-json");
    let mut fold = PrintStream::new(ndjson);
    let start = Instant::now();
    let mut last_activity = start;
    let status = loop {
        // take what has arrived, then look at the process
        let mut got = false;
        while let Ok(line) = line_rx.try_recv() {
            fold.line(&line);
            got = true;
        }
        if got {
            last_activity = Instant::now();
        }
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break s,
            None if aborted() => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CANCELLED.into());
            }
            None if wait_expired(start, last_activity, Instant::now(), budget, idle) => {
                // Reap as well as kill: a killed child that is never waited on
                // stays a zombie for the life of the app (Unix), and here the
                // budget can expire many times a day.
                let _ = child.kill();
                let _ = child.wait();
                return Err(if idle {
                    format!("{label} went silent for {}s.", budget.as_secs())
                } else {
                    format!("{label} didn't answer within {}s.", budget.as_secs())
                });
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    // the reader thread closes the channel once the pipe is drained
    while let Ok(line) = line_rx.recv_timeout(Duration::from_secs(2)) {
        fold.line(&line);
    }
    let stdout = fold.finish();
    if !status.success() {
        let stderr = String::from_utf8_lossy(&err_h.join().unwrap_or_default())
            .trim()
            .to_string();
        let why = if stderr.is_empty() {
            stdout.clone()
        } else {
            stderr
        };
        return Err(format!(
            "{label} failed: {}",
            why.chars().take(300).collect::<String>()
        ));
    }
    if stdout.is_empty() {
        // A CLI that exits 0 with nothing on stdout has usually said why on
        // stderr ("Please sign in to view available models"): carry that, so the
        // failure can be told apart from a silent one.
        let stderr = String::from_utf8_lossy(&err_h.join().unwrap_or_default())
            .trim()
            .to_string();
        return Err(if stderr.is_empty() {
            format!("{label} returned nothing.")
        } else {
            format!(
                "{label} returned nothing: {}",
                stderr.chars().take(300).collect::<String>()
            )
        });
    }
    Ok(stdout)
}

/// Folds a print-mode CLI's stdout into the answer, streaming it to the live
/// view line by line. In NDJSON mode (Cursor's `stream-json`) the events are
/// read for text deltas, tool calls and the canonical `result`; otherwise every
/// line is answer text.
struct PrintStream {
    ndjson: bool,
    text: String,
    /// `result.result` - the deduplicated final answer, when the CLI sent one.
    result: Option<String>,
    /// Lines that were not JSON in NDJSON mode; the answer of last resort.
    raw: String,
    /// A reasoning block is open in the live view.
    thinking: bool,
}

impl PrintStream {
    fn new(ndjson: bool) -> Self {
        Self {
            ndjson,
            text: String::new(),
            result: None,
            raw: String::new(),
            thinking: false,
        }
    }

    fn line(&mut self, line: &str) {
        if !self.ndjson {
            self.text.push_str(line);
            self.text.push('\n');
            crate::live::text(&format!("{line}\n"));
            return;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        let Ok(ev) = serde_json::from_str::<Value>(trimmed) else {
            self.raw.push_str(line);
            self.raw.push('\n');
            return;
        };
        match ev["type"].as_str() {
            Some("assistant") => {
                // Deltas carry `timestamp_ms` and no `model_call_id`; the CLI
                // also flushes buffered copies before a tool call (with
                // `model_call_id`) and at the end (no timestamp) - skip those.
                let delta = ev.get("timestamp_ms").is_some() && ev.get("model_call_id").is_none();
                if !delta {
                    return;
                }
                for block in ev["message"]["content"].as_array().into_iter().flatten() {
                    if let Some(t) = block["text"].as_str() {
                        self.text.push_str(t);
                        crate::live::text(t);
                    }
                }
            }
            Some("tool_call") => cursor_tool_call(&ev),
            // Reasoning headers (`**Checking the tests**`) arrive before any
            // text; they make a good "what is it doing" line meanwhile.
            Some("thinking") => {
                let done = ev["subtype"] == "completed";
                let title = ev["text"]
                    .as_str()
                    .map(|t| t.trim().trim_matches('*').trim())
                    .unwrap_or("");
                if done && self.thinking {
                    self.thinking = false;
                    crate::live::tool("thinking", "think", "", None, "done");
                } else if !done && !title.is_empty() && title.len() <= 120 {
                    self.thinking = true;
                    crate::live::tool("thinking", "think", title, None, "running");
                }
            }
            Some("result") => {
                if let Some(r) = ev["result"].as_str() {
                    let r = r.trim();
                    if !r.is_empty() {
                        self.result = Some(r.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    /// The answer: the CLI's own final result, else the text streamed, else
    /// whatever non-JSON stdout there was.
    fn finish(self) -> String {
        if let Some(r) = self.result {
            return r;
        }
        let text = self.text.trim();
        if !text.is_empty() {
            return text.to_string();
        }
        self.raw.trim().to_string()
    }
}

/// One Cursor `tool_call` event into the live view. The tool is the single key
/// of `tool_call` (`readToolCall`, `writeToolCall`, `shellToolCall`, …).
fn cursor_tool_call(ev: &Value) {
    let id = ev["call_id"].as_str().unwrap_or("");
    let Some((name, body)) = ev["tool_call"].as_object().and_then(|o| o.iter().next()) else {
        return;
    };
    if id.is_empty() {
        return;
    }
    let args = &body["args"];
    let kind = crate::live::kind_of_tool(name);
    let path = [
        "path",
        "file_path",
        "filePath",
        "target_file",
        "relativeWorkspacePath",
    ]
    .iter()
    .find_map(|k| args[k].as_str());
    let title = match kind {
        "execute" => args["command"]
            .as_str()
            .map(|c| format!("Run `{}`", c.trim()))
            .unwrap_or_else(|| "Run a command".into()),
        "search" => {
            let what = args["pattern"]
                .as_str()
                .or_else(|| args["globPattern"].as_str())
                .or_else(|| args["query"].as_str())
                .or(path)
                .unwrap_or("");
            if what.is_empty() {
                "Search the repo".into()
            } else {
                format!("Search {what}")
            }
        }
        "think" => {
            // the agent's to-do list, when the tool is that
            let todos: Vec<Value> = args["todos"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|t| {
                    json!({
                        "text": t["content"].as_str().or(t["text"].as_str()).unwrap_or(""),
                        "status": match t["status"].as_str() {
                            Some("in_progress") | Some("running") => "running",
                            Some("completed") | Some("done") => "done",
                            _ => "pending",
                        },
                    })
                })
                .collect();
            if !todos.is_empty() {
                crate::live::todos(todos);
            }
            "Update the to-do list".into()
        }
        _ => {
            let verb = match kind {
                "edit" => "Edit",
                "delete" => "Delete",
                "move" => "Move",
                "read" => "Read",
                "fetch" => "Fetch",
                _ => "Use",
            };
            match path {
                Some(p) => format!("{verb} {p}"),
                None if kind == "other" => {
                    format!("Use {}", name.trim_end_matches("ToolCall"))
                }
                None => verb.to_string(),
            }
        }
    };
    let status = match ev["subtype"].as_str() {
        Some("completed") => {
            if body["result"].get("error").is_some() || ev["is_error"] == true {
                "error"
            } else {
                "done"
            }
        }
        _ => "running",
    };
    crate::live::tool(id, kind, &title, path, status);
}

/// Opening line of the commit-message ask.
pub const COMMIT_ASK_HEAD: &str = "Write a git commit message for the changes below.";

/// Ask the agent for a commit message covering `diff`.
pub fn commit_message(cwd: &str, diff: &str, context: &str) -> Result<(String, String), String> {
    let rules = format!(
        "{COMMIT_ASK_HEAD}\n\n\
         Rules:\n\
         - First line: imperative summary, under 72 characters, no trailing period.\n\
         - Then a blank line, then 1-4 bullet points starting with \"- \", each one \
           a concrete change. Omit the bullets entirely if the change is trivial.\n\
         - Describe only what the diff shows. Do not invent motivation.\n\
         - Output the commit message itself and nothing else: no preamble, no code fences."
    );
    let ask = if context.trim().is_empty() {
        format!("{rules}\n\n{diff}")
    } else {
        format!(
            "{rules}\n\
             - The project context below is background: use its names, conventions and any \
             commit-message rules it states. Never describe the context itself.\n\n\
             Project context:\n---\n{context}\n---\n\nDiff:\n{diff}"
        )
    };
    Ok(split_message(&prompt(cwd, &ask)?))
}

/// The diff for the hosted commit route, led by the project's own commit
/// conventions when it has any. The route takes a diff and nothing else, so the
/// rules ride along as diff comments the model reads and `git` would ignore.
pub fn diff_with_conventions(diff: &str, instructions: &str) -> String {
    let rules = instructions.trim();
    if rules.is_empty() {
        return diff.to_string();
    }
    let mut out =
        String::from("# Project instructions (follow their conventions; not part of the diff):\n");
    for line in rules.lines().take(40) {
        out.push_str("# ");
        out.push_str(line);
        out.push('\n');
    }
    out.push('\n');
    out.push_str(diff);
    out
}

/// First line is the summary; the rest is the description.
fn split_message(reply: &str) -> (String, String) {
    let mut lines: Vec<&str> = reply.lines().collect();
    // drop a leading sentence that introduces rather than *is* the message
    if lines
        .first()
        .is_some_and(|l| l.trim_end().ends_with(':') && l.len() < 80)
    {
        lines.remove(0);
    }
    let body: Vec<&str> = lines
        .iter()
        .skip_while(|l| l.trim().is_empty() || l.trim_start().starts_with("```"))
        .take_while(|l| !l.trim_start().starts_with("```"))
        .copied()
        .collect();
    let mut it = body.iter();
    let summary = it
        .next()
        .map(|l| l.trim().trim_matches(['"', '`']).trim())
        .unwrap_or("")
        .to_string();
    let description = it
        .copied()
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    (summary, description)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A CLI npm installed without its platform binary reads as "needs an
    /// update", so the row offers Update instead of a dead-end Connect.
    #[test]
    fn broken_install_needs_update() {
        let codex = agent("codex").unwrap();
        let copilot = agent("copilot").unwrap();
        for (a, raw) in [
            (
                codex,
                "Codex process has exited with code 1: Error: Missing optional dependency \
                 @openai/codex-darwin-arm64. Reinstall Codex",
            ),
            (
                copilot,
                "GitHub Copilot CLI: no platform package found. Reinstall with \
                 `npm install -g @github/copilot` to fetch the package for your platform.",
            ),
        ] {
            let msg = explain_connect(Some(a), "x", explain(raw.into()));
            assert!(
                msg.starts_with(&format!("{} needs an update", a.label)),
                "{msg}"
            );
            assert!(is_outdated(a.id));
        }
        // Anything else is still "didn't start".
        assert!(explain_connect(Some(codex), "x", "boom".into()).starts_with("Codex didn't start"));
    }

    /// A scratch directory under the system temp dir, removed on drop.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "openprompt-test-{name}-{}-{}",
                std::process::id(),
                crate::store::now_ms()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A moved npm prefix is read out of `~/.npmrc` however it is spelled.
    #[test]
    fn npmrc_prefix_is_read() {
        let home = Path::new("/Users/someone");
        for (text, want) in [
            ("prefix=~/.npm-global", "/Users/someone/.npm-global"),
            (
                "registry=https://r\nprefix = \"${HOME}/.npm\"\n",
                "/Users/someone/.npm",
            ),
            ("prefix=$HOME/x", "/Users/someone/x"),
            ("prefix=/opt/npm", "/opt/npm"),
        ] {
            assert_eq!(
                npmrc_prefix(text, home),
                Some(PathBuf::from(want)),
                "{text}"
            );
        }
        for text in [
            "",
            "; prefix=/commented",
            "# prefix=/commented",
            "cache=/c",
            "prefix=relative",
        ] {
            assert_eq!(npmrc_prefix(text, home), None, "{text}");
        }
    }

    /// The directories a GUI PATH never names are all looked in: the ones that
    /// decided whether a machine "had" Claude or Antigravity.
    #[cfg(unix)]
    #[test]
    fn unix_candidates_cover_installers() {
        let home = Scratch::new("candidates");
        std::fs::write(home.0.join(".npmrc"), "prefix=~/.my-npm\n").unwrap();
        let env = |key: &str| (key == "PNPM_HOME").then(|| "/custom/pnpm".to_string());
        let dirs = unix_candidate_dirs(&home.0, &env);
        for rel in [
            ".local/bin",
            ".claude/local",
            ".antigravity/antigravity/bin",
            ".my-npm/bin",
            ".npm-global/bin",
            ".bun/bin",
            ".volta/bin",
            ".local/share/mise/shims",
            "Library/Application Support/fnm/aliases/default/bin",
        ] {
            assert!(dirs.contains(&home.0.join(rel)), "missing ~/{rel}");
        }
        assert!(dirs.contains(&PathBuf::from("/custom/pnpm")));
        assert!(dirs.contains(&PathBuf::from("/opt/homebrew/bin")));
    }

    /// nvm's default version goes first, then newest first - never `read_dir`
    /// order, which put an arbitrary Node (and its old CLIs) in front.
    #[cfg(unix)]
    #[test]
    fn nvm_default_version_first() {
        let root = Scratch::new("nvm");
        for v in ["v18.20.4", "v20.11.0", "v22.3.0", "v9.11.2"] {
            std::fs::create_dir_all(root.0.join("versions/node").join(v).join("bin")).unwrap();
        }
        let order = |root: &Path| -> Vec<String> {
            nvm_bin_dirs(root)
                .iter()
                .map(|d| {
                    d.parent()
                        .unwrap()
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        };
        // No alias, or a named one: newest first, compared as numbers (9 < 18).
        assert_eq!(
            order(&root.0),
            ["v22.3.0", "v20.11.0", "v18.20.4", "v9.11.2"]
        );
        std::fs::create_dir_all(root.0.join("alias")).unwrap();
        std::fs::write(root.0.join("alias/default"), "lts/*\n").unwrap();
        assert_eq!(order(&root.0)[0], "v22.3.0");
        std::fs::write(root.0.join("alias/default"), "20\n").unwrap();
        assert_eq!(
            order(&root.0),
            ["v20.11.0", "v22.3.0", "v18.20.4", "v9.11.2"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn shell_answer_is_read_between_markers() {
        assert_eq!(
            marked_path(b"Welcome!\n<op>/a:/b</op>\x1b[0m"),
            Some("/a:/b".into())
        );
        assert_eq!(marked_path(b"<op>/a:/b"), None);
        assert_eq!(marked_path(b"<op></op>"), None);
        assert_eq!(marked_path(b"no markers"), None);
    }

    /// A stand-in shell: an executable named `name` running `body` under sh.
    #[cfg(unix)]
    fn fake_shell(dir: &Path, name: &str, body: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.to_string_lossy().into_owned()
    }

    /// The rc files that used to wedge the app: one that never returns, one
    /// that leaves a job holding stdout, one that floods it. None may hold the
    /// PATH lookup past its budget, and an answer already printed still counts.
    #[cfg(unix)]
    #[test]
    fn shell_query_survives_bad_rc_files() {
        let dir = Scratch::new("shell");
        let budget = Duration::from_millis(1500);
        let within = |shell: &str| {
            let started = Instant::now();
            let out = ask_shell_path(shell, true, budget);
            assert!(
                started.elapsed() < budget + Duration::from_secs(2),
                "{shell} held the lookup for {:?}",
                started.elapsed()
            );
            out
        };

        std::fs::create_dir_all(dir.0.join("hang")).unwrap();
        let hang = fake_shell(&dir.0.join("hang"), "zsh", "sleep 60");
        assert_eq!(within(&hang), None);

        // Answers, then a background job keeps stdout open and the shell waits.
        std::fs::create_dir_all(dir.0.join("job")).unwrap();
        let job = fake_shell(
            &dir.0.join("job"),
            "zsh",
            "echo motd; printf '<op>/x/bin:/usr/bin</op>'; sleep 60 & wait",
        );
        let started = Instant::now();
        assert_eq!(within(&job), Some("/x/bin:/usr/bin".into()));
        assert!(
            started.elapsed() < Duration::from_millis(1400),
            "waited for the job"
        );

        // More output than a pipe holds before the answer.
        std::fs::create_dir_all(dir.0.join("flood")).unwrap();
        let flood = fake_shell(
            &dir.0.join("flood"),
            "bash",
            "i=0; while [ $i -lt 4000 ]; do echo 'a long line of rc file chatter, repeated'; \
             i=$((i+1)); done; printf '<op>/y/bin</op>'",
        );
        assert_eq!(within(&flood), Some("/y/bin".into()));

        // A shell we can't ask is skipped, not run.
        std::fs::create_dir_all(dir.0.join("other")).unwrap();
        let other = fake_shell(&dir.0.join("other"), "nu", "printf '<op>/z</op>'");
        assert_eq!(ask_shell_path(&other, false, budget), None);
    }

    /// The real shell on this machine answers both ways, and the interactive
    /// answer is never shorter than the login one it extends.
    #[cfg(unix)]
    #[test]
    fn real_shell_reports_a_path() {
        let Some(shell) = user_shell() else { return };
        let name = Path::new(&shell)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if !matches!(name.as_str(), "zsh" | "bash" | "fish") {
            return;
        }
        let login = ask_shell_path(&shell, false, Duration::from_secs(10));
        assert!(
            login.as_deref().is_some_and(|p| p.contains("/bin")),
            "{login:?}"
        );
    }

    /// An adapter goes into OpenPrompt's own folder, never `-g`; the CLI keeps
    /// its vendor's line; and the by-hand line is every step that is missing.
    #[test]
    fn adapter_installs_into_own_prefix() {
        let claude = agent("claude").unwrap();
        let adapter = install_steps(claude, false, true);
        assert_eq!(adapter.len(), 1);
        assert!(
            adapter[0].starts_with("npm install --prefix "),
            "{adapter:?}"
        );
        assert!(adapter[0].ends_with("@agentclientprotocol/claude-agent-acp@latest"));
        assert!(!adapter[0].contains(" -g "));
        assert!(is_adapter_step(&adapter[0]));
        assert!(!is_adapter_step("npm install -g @anthropic-ai/claude-code"));
        // Without the second copy of the CLI the package would bring along:
        // on macOS and Linux the installed one can always be handed to it.
        #[cfg(unix)]
        assert!(adapter[0].contains(" --omit=optional "), "{adapter:?}");

        let both = install_steps(claude, true, true);
        assert_eq!(both[0], "npm install -g @anthropic-ai/claude-code");
        assert_eq!(both[1], adapter[0]);
        let line = manual_install_line(claude, true, true);
        assert!(
            line.contains(if cfg!(windows) { "; npm" } else { " && npm" }),
            "{line}"
        );

        // No adapter to install: just the CLI's own line.
        let cursor = agent("cursor").unwrap();
        assert_eq!(install_steps(cursor, true, true), [cursor.install.here()]);
    }

    #[test]
    fn shell_args_are_quoted_only_when_needed() {
        assert_eq!(
            shell_arg("/Users/shan/.openprompt/agents"),
            "/Users/shan/.openprompt/agents"
        );
        assert_eq!(
            shell_arg(r"C:\Users\me\.openprompt\agents"),
            r"C:\Users\me\.openprompt\agents"
        );
        let spaced = shell_arg("/Users/John Smith/.openprompt/agents");
        assert_eq!(spaced, "'/Users/John Smith/.openprompt/agents'");
        let quote = shell_arg("/Users/o'brien/x y");
        assert!(quote.starts_with('\'') && quote.ends_with('\'') && quote.len() > 20);
    }

    /// A stored command whose program is gone is not used again.
    #[test]
    fn stale_stored_command_is_noticed() {
        let dir = Scratch::new("stale");
        let here = dir.0.join("agent bin");
        std::fs::write(&here, "").unwrap();
        assert!(still_there(&format!(
            "{} --acp",
            quoted(&here.to_string_lossy())
        )));
        assert!(!still_there(&format!(
            "{} --acp",
            quoted(&dir.0.join("gone").to_string_lossy())
        )));
        // A bare name is the spawn's to resolve.
        assert!(still_there("claude-agent-acp"));
        assert!(!still_there(""));
        // `node <script>`: both halves have to be there.
        let script = dir.0.join("index.js");
        let command = format!(
            "{} {}",
            quoted(&here.to_string_lossy()),
            quoted(&script.to_string_lossy())
        );
        assert!(!still_there(&command));
        std::fs::write(&script, "").unwrap();
        assert!(still_there(&command));
    }

    /// What Claude's adapter is handed on Windows has to be an exe it can
    /// start; Codex's takes npm's shim as it is.
    #[test]
    fn windows_adapter_is_given_something_it_can_start() {
        let dir = Scratch::new("wincli");
        let (claude, codex) = (agent("claude").unwrap(), agent("codex").unwrap());
        let text = |p: &Path| p.to_string_lossy().into_owned();

        // The native installer's exe.
        let exe = dir.0.join("claude.exe");
        assert_eq!(windows_adapter_cli(claude, &exe), Some(text(&exe)));

        // npm's shim: no use by itself, the exe in the package beside it is.
        let shim = dir.0.join("claude.cmd");
        assert_eq!(windows_adapter_cli(claude, &shim), None);
        let inner = dir
            .0
            .join("node_modules/@anthropic-ai/claude-code/bin/claude.exe");
        std::fs::create_dir_all(inner.parent().unwrap()).unwrap();
        std::fs::write(&inner, "").unwrap();
        assert_eq!(
            windows_adapter_cli(claude, &shim).map(PathBuf::from),
            Some(inner)
        );

        let shim = dir.0.join("codex.cmd");
        assert_eq!(windows_adapter_cli(codex, &shim), Some(text(&shim)));
    }

    /// Only an adapter OpenPrompt installed is pointed at the installed CLI.
    #[test]
    fn someone_elses_adapter_is_left_alone() {
        let global =
            "/usr/local/lib/node_modules/@agentclientprotocol/claude-agent-acp/dist/index.js";
        assert_eq!(
            adapter_env(&["/usr/local/bin/node".to_string(), global.to_string()]),
            None
        );
        assert_eq!(adapter_env(&["claude-agent-acp".to_string()]), None);
        // Ours, for an agent that has no such variable: nothing to set either.
        let ours = adapters_dir()
            .join("node_modules")
            .join("left-pad/index.js");
        assert_eq!(
            adapter_env(&["node".to_string(), ours.to_string_lossy().into_owned()]),
            None
        );
    }
}

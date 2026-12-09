//! The AI coding tools OpenPrompt reads from, and finding programs on the
//! PATH the user's own terminal has.
//!
//! OpenPrompt sends no prompt through these tools. It reads what they write
//! (prompts, sessions, usage) and needs to know which ones are on this
//! machine. `claude` is the one it still starts, to register the MCP server
//! (`mcp/install.rs`) and to read its limits (`limits.rs`).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
#[cfg(unix)]
use std::{
    process::{Command, Stdio},
    sync::mpsc::channel,
};

/// A tool whose usage OpenPrompt reads.
pub struct Tool {
    pub id: &'static str,
    pub label: &'static str,
}

/// Top to bottom, the order every list shows them in.
pub const TOOLS: &[Tool] = &[
    Tool {
        id: "claude",
        label: "Claude",
    },
    Tool {
        id: "codex",
        label: "Codex",
    },
    Tool {
        id: "cursor",
        label: "Cursor",
    },
    Tool {
        id: "antigravity",
        label: "Antigravity",
    },
    Tool {
        id: "copilot",
        label: "Copilot",
    },
];

pub fn tool(id: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.id == id)
}

impl Tool {
    /// The name to show: [`TOOLS`]' own, but `cursor`'s is the edition installed.
    pub fn label(&self) -> &'static str {
        if self.id == "cursor" {
            cursor_edition().label
        } else {
            self.label
        }
    }
}

/// One name the Cursor editor ships under.
pub struct Edition {
    pub label: &'static str,
    /// Its bundle in `/Applications` or `~/Applications` (macOS).
    pub mac_app: &'static str,
    /// The launcher it puts on the `PATH`.
    pub cli: &'static str,
}

/// Cursor is Grok Build now (renamed November 2026): the same editor, and the
/// same `cursor` source id. Only the outside is renamed - `Grok Build.app`,
/// the `grok-build` launcher, the name macOS gives the running app. What it
/// writes keeps Cursor's names (`~/.cursor`, `Application Support/Cursor`,
/// the `Cursor` executable), so capture, usage and the notch read it as they
/// read Cursor. Both are supported; the one on this machine names the tool.
pub const GROK_BUILD: Edition = Edition {
    label: "Grok Build",
    mac_app: "Grok Build",
    cli: "grok-build",
};
pub const CURSOR: Edition = Edition {
    label: "Cursor",
    mac_app: "Cursor",
    cli: "cursor",
};
/// Newest first: with both installed, Grok Build names the tool.
pub const CURSOR_EDITIONS: [&Edition; 2] = [&GROK_BUILD, &CURSOR];

/// How long [`cursor_edition`] keeps its answer. Labels are asked for on every
/// notch repaint; an install or uninstall shows within this, or at Rescan.
const EDITION_TTL: Duration = Duration::from_secs(30);
static EDITION: Mutex<Option<(Instant, &'static Edition)>> = Mutex::new(None);

/// The Cursor edition on this machine: Grok Build or Cursor, whichever app is
/// installed, else whichever launcher is on the `PATH`; Cursor when neither
/// is found (a `~/.cursor` alone, or `cursor-agent` only).
pub fn cursor_edition() -> &'static Edition {
    let cached = *EDITION.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, edition)) = cached {
        if at.elapsed() < EDITION_TTL {
            return edition;
        }
    }
    // Apps first: two `stat`s each, where the `PATH` may need a login shell.
    // No lock held while looking, so a slow first `PATH` read holds up no one.
    let app = |e: &&&Edition| crate::commands::system::mac_app_installed(e.mac_app);
    let cli = |e: &&&Edition| locate(e.cli).is_some();
    let edition = CURSOR_EDITIONS
        .iter()
        .find(app)
        .or_else(|| CURSOR_EDITIONS.iter().find(cli))
        .copied()
        .unwrap_or(&CURSOR);
    *EDITION.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), edition));
    edition
}

/// Every tool whose name depends on what is installed, by source id: for the
/// app's labels, which otherwise name each tool from a fixed table.
pub fn installed_labels() -> serde_json::Value {
    serde_json::json!({ "cursor": cursor_edition().label })
}

/// Where a tool keeps its files, under the home folder: its sessions, and the
/// sign-in its limits are read with. No folder means there is nothing of its
/// to read yet, whether or not the program is installed.
fn data_dirs(id: &str) -> &'static [&'static str] {
    match id {
        "claude" => &[".claude"],
        "codex" => &[".codex"],
        "cursor" => &[".cursor"],
        "antigravity" => &[".gemini/antigravity", ".antigravity"],
        "copilot" => &[".copilot"],
        _ => &[],
    }
}

/// Tools that have been used on this machine. A handful of `stat` calls, so
/// the notch can ask on every repaint.
pub fn present_ids() -> Vec<&'static str> {
    let home = crate::paths::home_dir();
    TOOLS
        .iter()
        .filter(|t| data_dirs(t.id).iter().any(|d| home.join(d).is_dir()))
        .map(|t| t.id)
        .collect()
}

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
    unix_candidate_dirs(&crate::paths::home_dir(), &|key| std::env::var(key).ok())
        .into_iter()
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
    for dir in extra_unix_path_dirs() {
        push(&mut merged, dir.to_string_lossy().into_owned());
    }
    merged.join(":")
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
    let known: Vec<String> =
        windows_candidate_dirs(&crate::paths::home_dir(), &|key| std::env::var(key).ok())
            .into_iter()
            .filter(|d| d.is_dir())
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
fn registry_string(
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
    // ponytail: leaks one PATH string per reload (a few KB per Refresh),
    // which keeps every `&'static str` caller as it was.
    *cached.get_or_insert_with(|| compute_login_path().map(|p| &*Box::leak(p.into_boxed_str())))
}

/// Forget the cached PATH, so a tool installed while OpenPrompt is open is
/// found without a restart.
pub(crate) fn reload_login_path() {
    *LOGIN_PATH.lock().unwrap_or_else(|e| e.into_inner()) = None;
    // Which Cursor edition is installed is read from the same places.
    *EDITION.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Find an executable on the user's `PATH`: the first match, as a shell would.
pub(crate) fn locate(bin: &str) -> Option<String> {
    let path = login_path()
        .map(str::to_string)
        .or_else(|| std::env::var("PATH").ok())?;
    programs_on(std::env::split_paths(&path), bin)
        .into_iter()
        .next()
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

#[cfg(test)]
mod tests {
    use super::*;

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

    /// Every tool has a ring in the notch and a name to show.
    #[test]
    fn every_tool_is_named_once() {
        for t in TOOLS {
            assert_eq!(tool(t.id).map(|x| x.label), Some(t.label));
            assert!(!data_dirs(t.id).is_empty(), "{} has no data folder", t.id);
        }
        assert!(tool("agent").is_none());
    }

    /// The first match in PATH order is the one a shell would run.
    #[cfg(unix)]
    #[test]
    fn programs_are_found_in_path_order() {
        use std::os::unix::fs::PermissionsExt;
        let root = Scratch::new("programs");
        let (a, b) = (root.0.join("a"), root.0.join("b"));
        for dir in [&a, &b] {
            std::fs::create_dir_all(dir).unwrap();
            let bin = dir.join("tool");
            std::fs::write(&bin, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let found = programs_on([b.clone(), a.clone(), b.clone()].into_iter(), "tool");
        assert_eq!(
            found,
            [
                b.join("tool").to_string_lossy().into_owned(),
                a.join("tool").to_string_lossy().into_owned()
            ]
        );
        assert!(programs_on([a].into_iter(), "missing").is_empty());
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
}

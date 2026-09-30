//! Child processes that don't flash a console window.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

/// `CREATE_NO_WINDOW` — the child gets no console of its own.
///
/// That is only a fallback. A child started this way has nothing for *its*
/// children to inherit, so Windows opens a new console for those (the window
/// that appears and then closes). [`prepare_hidden_console`] avoids that.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Children attach to this process's console instead of getting `CREATE_NO_WINDOW`.
#[cfg(windows)]
static SHARE_CONSOLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The shared console is one we allocated, so it has to stay hidden.
#[cfg(windows)]
static KEEP_CONSOLE_HIDDEN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// One hidden console for the GUI process, shared with every program it starts.
///
/// OpenPrompt is a GUI process, so it starts with no console. `agy models`
/// (Connect, and the health check that runs again about once a minute while
/// the window is open) and git then start their own programs. Windows gives
/// each of those a console window and closes it when the program exits.
/// Attaching one hidden console here lets those programs use it, and no window
/// is created.
///
/// Call this only from the GUI entry. The same binary is also the Claude hook
/// and the MCP server; allocating a console there would flash on every run.
pub(crate) fn prepare_hidden_console() {
    #[cfg(windows)]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(attach_hidden_console);
    }
}

#[cfg(windows)]
fn attach_hidden_console() {
    use std::sync::atomic::Ordering;
    use windows::core::BOOL;
    use windows::Win32::System::Console::{
        AllocConsole, GetConsoleWindow, GetStdHandle, SetConsoleCtrlHandler, SetStdHandle,
        STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, HWND_BOTTOM,
        SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOSIZE, WS_EX_TOOLWINDOW,
    };

    unsafe extern "system" fn ignore_console_ctrl(_ctrl: u32) -> BOOL {
        // The hidden console is ours for the life of the process. A Ctrl+C
        // aimed at a child sharing it must not tear the app down.
        BOOL(1)
    }

    unsafe {
        if !GetConsoleWindow().is_invalid() || stdio_is_console() {
            // Started from a terminal (or a host that already attached one).
            // Children inherit that console; hiding it would hide the user's.
            SHARE_CONSOLE.store(true, Ordering::Release);
            return;
        }
        let saved = [
            GetStdHandle(STD_INPUT_HANDLE).ok(),
            GetStdHandle(STD_OUTPUT_HANDLE).ok(),
            GetStdHandle(STD_ERROR_HANDLE).ok(),
        ];
        if AllocConsole().is_err() {
            if stdio_is_console() {
                SHARE_CONSOLE.store(true, Ordering::Release);
            }
            return;
        }
        // AllocConsole points the process std handles at the new console.
        // Put back whatever the process had, so logs and pipes stay put.
        // Children still inherit the console itself.
        for (slot, handle) in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .into_iter()
            .zip(saved)
        {
            if let Some(handle) = handle {
                let _ = SetStdHandle(slot, handle);
            }
        }
        let hwnd = GetConsoleWindow();
        if !hwnd.is_invalid() {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_TOOLWINDOW.0 as isize);
            // Off-screen as well as hidden: AllocConsole has already shown it.
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_BOTTOM),
                -32_000,
                -32_000,
                0,
                0,
                SWP_HIDEWINDOW | SWP_NOACTIVATE | SWP_NOSIZE,
            );
            hide_console_window();
        }
        let _ = SetConsoleCtrlHandler(Some(ignore_console_ctrl), true);
        KEEP_CONSOLE_HIDDEN.store(true, Ordering::Release);
        SHARE_CONSOLE.store(true, Ordering::Release);
        std::thread::spawn(|| loop {
            std::thread::sleep(std::time::Duration::from_millis(30));
            if KEEP_CONSOLE_HIDDEN.load(Ordering::Relaxed) {
                hide_console_window();
            }
        });
    }
}

/// True when a std handle is already a console, even if it has no window.
#[cfg(windows)]
fn stdio_is_console() -> bool {
    use windows::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, CONSOLE_MODE, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE,
    };
    unsafe {
        for slot in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            let Ok(handle) = GetStdHandle(slot) else {
                continue;
            };
            let mut mode = CONSOLE_MODE(0);
            if GetConsoleMode(handle, &mut mode).is_ok() {
                return true;
            }
        }
        false
    }
}

#[cfg(windows)]
fn hide_console_window() {
    use windows::Win32::System::Console::GetConsoleWindow;
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    unsafe {
        let hwnd = GetConsoleWindow();
        if !hwnd.is_invalid() {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// A [`Command`] that runs without opening a console window.
///
/// Off Windows it is a plain `Command::new`. On Windows, stdin starts as null
/// so a missing console handle is not inherited. Stdout and stderr stay as the
/// caller sets them, so `output()` still captures both.
///
/// Use this instead of `Command::new` for anything that can run on Windows.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let launch = launch(program);
    #[allow(unused_mut)]
    let mut cmd = Command::new(launch.program);
    cmd.args(launch.args);
    for (key, value) in launch.env {
        cmd.env(key, value);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        use std::sync::atomic::Ordering;
        cmd.stdin(Stdio::null());
        if SHARE_CONSOLE.load(Ordering::Acquire) {
            // Inherit the hidden console. `CREATE_NO_WINDOW` would detach this
            // process, and the program it starts would open a visible one.
            if KEEP_CONSOLE_HIDDEN.load(Ordering::Acquire) {
                hide_console_window();
            }
        } else {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
    }
    cmd
}

/// What [`command`] starts for a program: the executable, the arguments that go
/// before the caller's, and the environment its launcher would have set.
pub(crate) struct Launch {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub env: Vec<(&'static str, OsString)>,
}

/// [`command`]'s choice of what to run, for a spawner that is not a
/// [`Command`] - the agent terminal's pseudo console.
pub(crate) fn launch(program: impl AsRef<OsStr>) -> Launch {
    let program = launch_program(program.as_ref());
    // A `.cmd` shim is cmd.exe. Connecting an agent runs several of them
    // (`--version`, then the adapter), and each one paints a console for a
    // frame even with CREATE_NO_WINDOW. The shim's only job is to run node
    // on a script, so do that directly and cmd.exe never starts.
    match direct(Path::new(&program)) {
        Some(d) => Launch {
            program: d.program,
            args: vec![d.script],
            env: d.env,
        },
        None => Launch {
            program,
            args: vec![],
            env: vec![],
        },
    }
}

/// Program to actually spawn. On Windows, npm and nvm lay a Unix script with
/// no extension next to `name.cmd`. CreateProcess on that script fails with
/// os error 193 (`%1 is not a valid Win32 application`). The `.cmd` sibling
/// is the launcher.
///
/// `git` on Windows is `cmd\git.exe`, a console wrapper that starts the real
/// git without `CREATE_NO_WINDOW`. That child is the window that flashes open
/// and then vanishes, and a burst of them (one snapshot is several git
/// processes) is what freezes the desktop. Spawn `git-core\git.exe` directly.
fn launch_program(program: &OsStr) -> OsString {
    #[cfg(windows)]
    {
        let program = runnable(program);
        return prefer_git_core(&program).unwrap_or(program);
    }
    #[cfg(not(windows))]
    {
        program.to_os_string()
    }
}

/// The real git binary next to a Git for Windows install, if `program` is git.
#[cfg(windows)]
fn prefer_git_core(program: &OsStr) -> Option<OsString> {
    if !is_git_name(program) {
        return None;
    }
    let path = Path::new(program);
    if path.components().count() > 1 {
        return git_core_beside(path).map(PathBuf::into_os_string);
    }
    cached_git_core()
}

#[cfg(windows)]
fn is_git_name(program: &OsStr) -> bool {
    Path::new(program)
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("git"))
}

#[cfg(windows)]
fn cached_git_core() -> Option<OsString> {
    static FOUND: std::sync::Mutex<Option<Option<OsString>>> = std::sync::Mutex::new(None);
    let mut slot = FOUND.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = slot.as_ref() {
        return hit.clone();
    }
    let found = find_git_core();
    *slot = Some(found.clone());
    found
}

#[cfg(windows)]
fn find_git_core() -> Option<OsString> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for name in ["git.exe", "git.cmd", "git"] {
            let candidate = dir.join(name);
            if !candidate.is_file() {
                continue;
            }
            if let Some(core) = git_core_beside(&candidate) {
                return Some(core.into_os_string());
            }
            if candidate.components().any(|c| c.as_os_str() == "git-core") {
                return Some(candidate.into_os_string());
            }
        }
    }
    None
}

/// `…/cmd/git.exe` → `…/mingw64/libexec/git-core/git.exe`, when that file exists.
fn git_core_beside(installed: &Path) -> Option<PathBuf> {
    let parent = installed.parent()?;
    let candidates = [
        parent.join("../mingw64/libexec/git-core/git.exe"),
        parent.join("../libexec/git-core/git.exe"),
        parent.join("../../mingw64/libexec/git-core/git.exe"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

/// If `program` is an extensionless file and a `.cmd` / `.bat` / `.exe`
/// sibling exists, return that sibling. Otherwise return `program`.
pub(crate) fn runnable(program: &OsStr) -> OsString {
    let path = Path::new(program);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if ext.eq_ignore_ascii_case("exe")
        || ext.eq_ignore_ascii_case("cmd")
        || ext.eq_ignore_ascii_case("bat")
        || !path.is_file()
    {
        return program.to_os_string();
    }
    for ext in ["cmd", "bat", "exe"] {
        let sibling = path.with_extension(ext);
        if sibling.is_file() {
            return sibling.into_os_string();
        }
    }
    program.to_os_string()
}

/// What a launcher shim ends up running, to start without the shim.
struct Direct {
    program: OsString,
    script: OsString,
    env: Vec<(&'static str, OsString)>,
}

fn direct(program: &Path) -> Option<Direct> {
    if let Some((node, script)) = node_from_shim(program) {
        return Some(Direct {
            program: node,
            script,
            env: vec![],
        });
    }
    node_from_cursor_launcher(program)
}

/// True when [`command`] starts `program` without cmd.exe, so an argv with a
/// newline in it reaches the CLI as it is.
#[cfg(windows)]
pub(crate) fn skips_shell(program: &OsStr) -> bool {
    direct(Path::new(&launch_program(program))).is_some()
}

/// Cursor's CLI (`cursor-agent.cmd`, `agent.cmd`) is cmd.exe starting
/// powershell.exe on `cursor-agent.ps1`, which picks the newest `versions\<v>`
/// folder and runs the node.exe bundled there on its `index.js`. That is three
/// programs and two consoles for one node process, on every run and on every
/// sign-in check. Start that node the way the script would.
fn node_from_cursor_launcher(program: &Path) -> Option<Direct> {
    let ext = program.extension().and_then(|e| e.to_str()).unwrap_or("");
    if !ext.eq_ignore_ascii_case("cmd") {
        return None;
    }
    let text = String::from_utf8_lossy(&std::fs::read(program).ok()?).to_ascii_lowercase();
    if !text.contains("powershell") || !text.contains("cursor-agent.ps1") {
        return None;
    }
    let dir = program.parent()?;
    // The script runs a node.exe beside it when there is one.
    let root = if dir.join("node.exe").is_file() {
        dir.to_path_buf()
    } else {
        newest_cursor_version(&dir.join("versions"))?
    };
    let (node, script) = (root.join("node.exe"), root.join("index.js"));
    if !node.is_file() || !script.is_file() {
        return None;
    }
    // Both set by the launcher before node starts.
    let mut env = vec![("CURSOR_INVOKED_AS", program.file_name()?.to_os_string())];
    if std::env::var_os("NODE_COMPILE_CACHE").is_none() {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let cache = Path::new(&local).join("cursor-compile-cache");
            env.push(("NODE_COMPILE_CACHE", cache.into_os_string()));
        }
    }
    Some(Direct {
        program: node.into_os_string(),
        script: script.into_os_string(),
        env,
    })
}

/// The `versions` folder the launcher script would pick: the latest date in
/// `YYYY.MM.DD[-HH-MM-SS]-commit`.
fn newest_cursor_version(versions: &Path) -> Option<PathBuf> {
    std::fs::read_dir(versions)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            Some((cursor_version_date(&name)?, name, e.path()))
        })
        .max_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)))
        .map(|(_, _, path)| path)
}

/// `2026.9.18-9a7762b` → `20260918`; `None` for a name that isn't a version.
fn cursor_version_date(name: &str) -> Option<u32> {
    let (date, rest) = name.split_once('-')?;
    if rest.is_empty() {
        return None;
    }
    let num = |s: &str, width: std::ops::RangeInclusive<usize>| {
        (width.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    let mut parts = date.split('.');
    let year = num(parts.next()?, 4..=4)?;
    let month = num(parts.next()?, 1..=2)?;
    let day = num(parts.next()?, 1..=2)?;
    if parts.next().is_some() {
        return None;
    }
    Some(year * 10_000 + month * 100 + day)
}

/// npm / nvm `.cmd` shims are a few lines of cmd that run `node.exe` on a
/// `.js` file. Returns `(node, script)` when that is what the file does.
fn node_from_shim(program: &Path) -> Option<(OsString, OsString)> {
    let ext = program.extension().and_then(|e| e.to_str()).unwrap_or("");
    if !ext.eq_ignore_ascii_case("cmd") && !ext.eq_ignore_ascii_case("bat") {
        return None;
    }
    let dir = program.parent()?;
    let text = String::from_utf8_lossy(&std::fs::read(program).ok()?).into_owned();
    let mut dp0 = dir.to_string_lossy().into_owned();
    if !dp0.ends_with(std::path::MAIN_SEPARATOR) {
        dp0.push(std::path::MAIN_SEPARATOR);
    }
    let script = quoted_js(&text)?;
    let script = script
        .replace("%~dp0%", &dp0)
        .replace("%~dp0", &dp0)
        .replace("%dp0%", &dp0);
    let script = collapse_seps(&script.replace('\\', std::path::MAIN_SEPARATOR_STR));
    let script = Path::new(&script);
    if !script.is_file() {
        return None;
    }
    let node = dir.join("node.exe");
    let node = if node.is_file() {
        node.into_os_string()
    } else {
        OsString::from("node")
    };
    Some((node, script.as_os_str().to_os_string()))
}

/// Last quoted path ending in `.js` — the line the shim actually runs.
fn quoted_js(text: &str) -> Option<String> {
    let mut last = None;
    let mut rest = text;
    while let Some(start) = rest.find('"') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find('"') else { break };
        let inner = &rest[..end];
        if inner.len() > 3 && inner.to_ascii_lowercase().ends_with(".js") {
            last = Some(inner.to_string());
        }
        rest = &rest[end + 1..];
    }
    last
}

fn collapse_seps(path: &str) -> String {
    let sep = std::path::MAIN_SEPARATOR;
    let mut out = String::with_capacity(path.len());
    let mut prev = false;
    for c in path.chars() {
        if c == '/' || c == '\\' {
            if !prev {
                out.push(sep);
            }
            prev = true;
        } else {
            out.push(c);
            prev = false;
        }
    }
    out
}

#[cfg(test)]
mod runnable_tests {
    use super::runnable;
    use std::ffi::OsStr;

    /// nvm-windows installs `claude-agent-acp` (a shell script) beside
    /// `claude-agent-acp.cmd`. Spawning the script is os error 193.
    #[test]
    fn an_extensionless_shim_uses_its_cmd_sibling() {
        let dir = std::env::temp_dir().join(format!("op-shim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("claude-agent-acp");
        let cmd = dir.join("claude-agent-acp.cmd");
        std::fs::write(&script, "#!/usr/bin/env node\n").unwrap();
        std::fs::write(&cmd, "@echo off\r\n").unwrap();
        assert_eq!(runnable(script.as_os_str()), OsStr::new(&cmd));
        assert_eq!(runnable(cmd.as_os_str()), OsStr::new(&cmd));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The shim OpenPrompt used to hand to CreateProcess, which opens cmd.exe.
    #[test]
    fn a_cmd_shim_is_node_and_its_script() {
        let dir = std::env::temp_dir().join(format!("op-cmd-shim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let js = dir.join("node_modules").join("pkg").join("bin.js");
        std::fs::create_dir_all(js.parent().unwrap()).unwrap();
        std::fs::write(&js, "console.log(1)\n").unwrap();
        std::fs::write(dir.join("node.exe"), "").unwrap();
        let cmd = dir.join("claude-agent-acp.cmd");
        std::fs::write(
            &cmd,
            "@ECHO off\r\n\"%_prog%\" \"%dp0%\\node_modules\\pkg\\bin.js\" %*\r\n",
        )
        .unwrap();
        let (node, script) = super::node_from_shim(&cmd).unwrap();
        assert_eq!(node, dir.join("node.exe").as_os_str());
        assert_eq!(script, js.as_os_str());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cursor's `cursor-agent.cmd` is cmd.exe → powershell.exe → node.exe. The
    /// newest `versions` folder's node starts directly instead.
    #[test]
    fn cursor_launcher_is_its_newest_node() {
        let dir = std::env::temp_dir().join(format!("op-cursor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for v in [
            "2026.9.2-aaaa111",
            "2026.09.18-9a7762b",
            "2026.09.10-12-00-00-bbbb222",
        ] {
            let root = dir.join("versions").join(v);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join("node.exe"), "").unwrap();
            std::fs::write(root.join("index.js"), "").unwrap();
        }
        std::fs::create_dir_all(dir.join("versions").join("not-a-version")).unwrap();
        let cmd = dir.join("cursor-agent.cmd");
        std::fs::write(
            &cmd,
            "@echo off\r\n%SystemRoot%\\System32\\WindowsPowerShell\\v1.0\\powershell.exe \
             -NoProfile -File \"%SCRIPT_DIR%\\cursor-agent.ps1\" %*\r\n",
        )
        .unwrap();

        let d = super::direct(&cmd).expect("the launcher resolves to node");
        let newest = dir.join("versions").join("2026.09.18-9a7762b");
        assert_eq!(d.program, newest.join("node.exe").as_os_str());
        assert_eq!(d.script, newest.join("index.js").as_os_str());
        assert!(d
            .env
            .iter()
            .any(|(k, v)| *k == "CURSOR_INVOKED_AS" && v == "cursor-agent.cmd"));

        // any other .cmd is left alone
        let other = dir.join("tool.cmd");
        std::fs::write(&other, "@echo off\r\necho hi\r\n").unwrap();
        assert!(super::direct(&other).is_none());
        assert_eq!(super::cursor_version_date("2026.9.18-abc"), Some(20260918));
        assert_eq!(super::cursor_version_date("2026.9.18"), None);
        assert_eq!(super::cursor_version_date("26.9.18-abc"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The console wrapper is not what we spawn. The real git lives beside it.
    #[test]
    fn git_cmd_wrapper_resolves_to_git_core() {
        let root = std::env::temp_dir().join(format!("op-git-core-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cmd = root.join("cmd");
        let core = root.join("mingw64").join("libexec").join("git-core");
        std::fs::create_dir_all(&cmd).unwrap();
        std::fs::create_dir_all(&core).unwrap();
        std::fs::write(cmd.join("git.exe"), "").unwrap();
        std::fs::write(core.join("git.exe"), "").unwrap();
        let found = super::git_core_beside(&cmd.join("git.exe")).unwrap();
        assert_eq!(
            found.canonicalize().unwrap(),
            core.join("git.exe").canonicalize().unwrap()
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::process::Stdio;

    /// The flag must not disturb stdio: these processes are spawned for their
    /// output, and a silent regression here would be worse than the flashing.
    #[test]
    fn output_is_still_captured() {
        let out = super::command("cmd")
            .args(["/C", "echo", "hello"])
            .stdin(Stdio::null())
            .output()
            .expect("spawns");
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hello");
    }

    /// And a failure still reports through stderr and the exit status.
    #[test]
    fn failures_still_surface() {
        let out = super::command("cmd")
            .args(["/C", "exit", "3"])
            .stdin(Stdio::null())
            .output()
            .expect("spawns");
        assert_eq!(out.status.code(), Some(3));
    }
}

//! Child processes that don't flash a console window.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

/// `CREATE_NO_WINDOW` — the child gets no console of its own.
///
/// That is only a fallback. A child started this way has nothing for *its*
/// children to inherit, so Windows opens a new console for those (the window
/// that appears and then closes). [`prepare_hidden_console`] avoids that, and
/// [`watch_child_consoles`] hides one that still gets created.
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
/// Hiding consoles those processes' children open is safe, and [`command`]
/// starts that on its own.
pub(crate) fn prepare_hidden_console() {
    #[cfg(windows)]
    {
        watch_child_consoles();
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
        if !GetConsoleWindow().is_invalid() {
            // Started from a terminal. Children inherit that console; hiding
            // it would hide the user's. A std handle that merely looks like a
            // console is not enough: a GUI process can inherit one without a
            // window, and then every child opens a visible console of its own.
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
        hide_console_window();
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
    unsafe {
        let hwnd = GetConsoleWindow();
        if !hwnd.is_invalid() {
            conceal(hwnd);
        }
    }
}

/// Hide every console window that belongs to a process this one started.
///
/// The shared console stops most of them. It does not stop a program that
/// asks for its own (`cmd.exe`, and `agy` starting something under it). That
/// window is a different one from this process's own console, so hiding ours leaves
/// it on screen until the program exits. Walk the process tree and conceal
/// those too. A console that was already open (the user's terminal, VS Code's)
/// is not a child of this process, so it stays.
#[cfg(windows)]
fn watch_child_consoles() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::thread::Builder::new()
            .name("console-hide".into())
            .spawn(|| unsafe { console_hide_loop() })
            .ok();
    });
}

#[cfg(windows)]
unsafe fn console_hide_loop() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };
    use windows::Win32::UI::Accessibility::SetWinEventHook;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MsgWaitForMultipleObjects, PeekMessageW, TranslateMessage, MSG,
        PM_REMOVE, QS_ALLINPUT,
    };

    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    // A console window is created already visible, then shown again.
    const EVENT_OBJECT_CREATE: u32 = 0x8000;
    const EVENT_OBJECT_SHOW: u32 = 0x8002;
    const WINEVENT_OUTOFCONTEXT: u32 = 0;
    let _hook = SetWinEventHook(
        EVENT_OBJECT_CREATE,
        EVENT_OBJECT_SHOW,
        None,
        Some(on_console_event),
        0,
        0,
        WINEVENT_OUTOFCONTEXT,
    );
    let mut msg = MSG::default();
    loop {
        hide_owned_consoles();
        let _ = MsgWaitForMultipleObjects(None, false, 30, QS_ALLINPUT);
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }
}

#[cfg(windows)]
unsafe extern "system" fn on_console_event(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    event: u32,
    hwnd: windows::Win32::Foundation::HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    const EVENT_OBJECT_DESTROY: u32 = 0x8001;
    // `OBJID_WINDOW` / `CHILDID_SELF`. Anything else is a caret, menu, or
    // tooltip, and looking those up is wasted work on every window in the session.
    if event == EVENT_OBJECT_DESTROY || id_object != 0 || id_child != 0 {
        return;
    }
    conceal_if_ours(hwnd);
}

#[cfg(windows)]
fn hide_owned_consoles() {
    use std::sync::atomic::Ordering;
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::EnumWindows;

    if KEEP_CONSOLE_HIDDEN.load(Ordering::Relaxed) {
        hide_console_window();
    }
    let parents = process_parents();
    let ours = descendant_pids(std::process::id(), &parents);
    if ours.is_empty() {
        return;
    }
    let sweep = Sweep {
        ours,
        start: our_start(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(on_console_window),
            LPARAM(&sweep as *const Sweep as isize),
        );
    }
}

#[cfg(windows)]
struct Sweep {
    ours: std::collections::HashSet<u32>,
    start: u64,
}

#[cfg(windows)]
unsafe extern "system" fn on_console_window(
    hwnd: windows::Win32::Foundation::HWND,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::core::BOOL {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindowVisible};

    let sweep = &*(lparam.0 as *const Sweep);
    if hwnd.is_invalid() || !IsWindowVisible(hwnd).as_bool() || !is_console_hwnd(hwnd) {
        return windows::core::BOOL(1);
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid != 0 && sweep.ours.contains(&pid) && !started_before(pid, sweep.start) {
        conceal(hwnd);
    }
    windows::core::BOOL(1)
}

/// Hide `hwnd` when it is a console one of our children opened.
#[cfg(windows)]
fn conceal_if_ours(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};

    unsafe {
        if hwnd.is_invalid() || !IsWindow(Some(hwnd)).as_bool() || !is_console_hwnd(hwnd) {
            return;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return;
        }
        let parents = process_parents();
        if !descendant_pids(std::process::id(), &parents).contains(&pid) {
            return;
        }
        if started_before(pid, our_start()) {
            return;
        }
        conceal(hwnd);
    }
}

#[cfg(windows)]
fn conceal(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, ShowWindowAsync, HWND_BOTTOM, SWP_ASYNCWINDOWPOS, SWP_HIDEWINDOW,
        SWP_NOACTIVATE, SWP_NOSIZE, SW_HIDE,
    };
    unsafe {
        // Async: a hung console must not stall this thread, or the next
        // window stays up. Off-screen as well as hidden, so a later
        // ShowWindow(SW_SHOW) from cmd.exe does not put it back on the desktop.
        let _ = ShowWindowAsync(hwnd, SW_HIDE);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_BOTTOM),
            -32_000,
            -32_000,
            0,
            0,
            SWP_ASYNCWINDOWPOS | SWP_HIDEWINDOW | SWP_NOACTIVATE | SWP_NOSIZE,
        );
    }
}

#[cfg(windows)]
fn is_console_hwnd(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut buf = [0u16; 48];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    if n <= 0 {
        return false;
    }
    let name = &buf[..n as usize];
    wide_eq(name, "ConsoleWindowClass") || wide_eq(name, "CASCADIA_HOSTING_WINDOW_CLASS")
}

#[cfg(windows)]
fn wide_eq(buf: &[u16], ascii: &str) -> bool {
    let bytes = ascii.as_bytes();
    buf.len() == bytes.len() && buf.iter().zip(bytes).all(|(&c, &a)| c == a as u16)
}

#[cfg(windows)]
fn process_parents() -> std::collections::HashMap<u32, u32> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let mut parents = std::collections::HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return parents;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..PROCESSENTRY32W::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    parents
}

/// Process ids started (directly or further down) by `us`.
#[cfg(windows)]
fn descendant_pids(
    us: u32,
    parents: &std::collections::HashMap<u32, u32>,
) -> std::collections::HashSet<u32> {
    let mut kids: std::collections::HashMap<u32, Vec<u32>> = std::collections::HashMap::new();
    for (&pid, &parent) in parents {
        if pid != 0 && pid != parent {
            kids.entry(parent).or_default().push(pid);
        }
    }
    let mut out = std::collections::HashSet::new();
    let mut stack = vec![us];
    while let Some(id) = stack.pop() {
        let Some(children) = kids.get(&id) else {
            continue;
        };
        for &child in children {
            if out.insert(child) {
                stack.push(child);
            }
        }
    }
    out
}

#[cfg(windows)]
fn our_start() -> u64 {
    static START: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *START.get_or_init(|| unsafe {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let mut created = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut exit = created;
        let mut kernel = created;
        let mut user = created;
        if GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exit,
            &mut kernel,
            &mut user,
        )
        .is_ok()
        {
            filetime_ticks(created)
        } else {
            0
        }
    })
}

/// True when `pid` was already running before this process. A recycled parent
/// id can make an old console look like our child; its start time does not.
#[cfg(windows)]
fn started_before(pid: u32, ours: u64) -> bool {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if ours == 0 || pid == 0 {
        return false;
    }
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut created = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut exit = created;
        let mut kernel = created;
        let mut user = created;
        let ok = GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user).is_ok();
        let _ = CloseHandle(handle);
        ok && filetime_ticks(created) < ours
    }
}

#[cfg(windows)]
fn filetime_ticks(t: windows::Win32::Foundation::FILETIME) -> u64 {
    ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64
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
        // The hook and the MCP server never allocate a console. They still
        // start programs, and those programs' consoles get hidden here.
        watch_child_consoles();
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

    #[test]
    fn descendants_are_children_not_unrelated_processes() {
        let mut parents = std::collections::HashMap::new();
        parents.insert(2, 1);
        parents.insert(3, 2);
        parents.insert(9, 8);
        parents.insert(4, 4);
        let found = super::descendant_pids(1, &parents);
        assert!(found.contains(&2) && found.contains(&3));
        assert!(!found.contains(&1));
        assert!(!found.contains(&9));
        assert!(!found.contains(&4));
    }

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

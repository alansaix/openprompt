//! Child processes that don't flash a console window.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

/// `CREATE_NO_WINDOW` — do not hand this child a console window.
///
/// With Windows Terminal as the default host, that flag is not enough: a
/// console program started from this GUI still gets a Terminal window, and
/// the window belongs to Terminal, not to the child, so hiding our own
/// process's windows never sees it. [`install_conpty_hook`] gives those
/// children a pseudoconsole instead, which has no window for Terminal to open.
/// [`watch_child_consoles`] is the backstop for a window that still appears.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// CreateProcess flag: `STARTUPINFOEX` carries a pseudoconsole.
#[cfg(windows)]
const EXTENDED_STARTUPINFO_PRESENT: u32 = 0x0008_0000;

/// `STARTF_FORCEOFFFEEDBACK`. Without it, every child this window starts
/// flips the pointer to the busy cursor (arrow plus the spinning circle)
/// until that child settles. A tab that starts a few programs makes the
/// pointer flicker.
#[cfg(windows)]
const STARTF_FORCEOFFFEEDBACK: u32 = 0x0000_0080;

/// Start watching for console windows our children open.
///
/// Call this from the GUI entry, before the first spawn. The same binary is
/// also the Claude hook and the MCP server; [`command`] starts the watch on
/// its own there, so a hook does not sit on a thread it never needs.
pub(crate) fn prepare_hidden_console() {
    #[cfg(windows)]
    {
        watch_child_consoles();
        // A tab switch starts git or a CLI. [`quiet_starting_cursor`] turns off
        // the busy pointer for those children, but each one also gets a
        // pseudoconsole, and the `conhost.exe` that backs it is a separate
        // process we do not spawn - its own app-starting feedback still spins
        // the pointer, and the startup flag cannot reach it. While programs are
        // starting, point the system "app starting" cursor at the plain arrow
        // instead, and restore it once the burst is over.
        install_appstarting_cursor_suppressor();
    }
}

/// Hide every console window that belongs to a process this one started.
///
/// `CREATE_NO_WINDOW` covers the program we start. A program *it* starts
/// (`cmd.exe`, and `agy` launching something under it) still gets a console
/// of its own, and that window stays up until the program exits. Walk the
/// process tree and conceal those. A console that was already open (the
/// user's terminal, VS Code's) is not a child of this process, so it stays.
#[cfg(windows)]
fn watch_child_consoles() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        install_conpty_hook();
        remember_open_consoles();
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
        let _ = MsgWaitForMultipleObjects(None, false, 8, QS_ALLINPUT);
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
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::EnumWindows;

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
    if console_is_ours(hwnd, pid, &sweep.ours, sweep.start) {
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
        let parents = process_parents();
        let ours = descendant_pids(std::process::id(), &parents);
        if console_is_ours(hwnd, pid, &ours, our_start()) {
            conceal(hwnd);
        }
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

/// Console windows already on screen when the hider starts. A Terminal window
/// the user had open is in this set; one created for a child of ours is not.
#[cfg(windows)]
fn open_consoles() -> &'static std::sync::Mutex<std::collections::HashSet<isize>> {
    static OPEN: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<isize>>> =
        std::sync::OnceLock::new();
    OPEN.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}

#[cfg(windows)]
fn remember_open_consoles() {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::EnumWindows;
    unsafe {
        let _ = EnumWindows(Some(remember_console), LPARAM(0));
    }
}

#[cfg(windows)]
unsafe extern "system" fn remember_console(
    hwnd: windows::Win32::Foundation::HWND,
    _lparam: windows::Win32::Foundation::LPARAM,
) -> windows::core::BOOL {
    if is_console_hwnd(hwnd) {
        if let Ok(mut set) = open_consoles().lock() {
            set.insert(hwnd.0 as isize);
        }
    }
    windows::core::BOOL(1)
}

#[cfg(windows)]
fn console_was_already_open(hwnd: windows::Win32::Foundation::HWND) -> bool {
    open_consoles()
        .lock()
        .map(|set| set.contains(&(hwnd.0 as isize)))
        .unwrap_or(false)
}

/// A console window this process caused.
///
/// The window's own process is ours when it is conhost. Windows Terminal is
/// not: it owns the window and is not a child of this process, so the title
/// (the program it was opened for) is what ties it back.
#[cfg(windows)]
fn console_is_ours(
    hwnd: windows::Win32::Foundation::HWND,
    pid: u32,
    ours: &std::collections::HashSet<u32>,
    start: u64,
) -> bool {
    if pid != 0 && ours.contains(&pid) && !started_before(pid, start) {
        return true;
    }
    if console_was_already_open(hwnd) {
        return false;
    }
    let title = window_text(hwnd);
    if title.is_empty() {
        return false;
    }
    ours.iter().any(|&child| {
        !started_before(child, start)
            && image_path(child).is_some_and(|path| wide_path_eq(&title, &path))
    })
}

#[cfg(windows)]
fn window_text(hwnd: windows::Win32::Foundation::HWND) -> Vec<u16> {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;
    let mut buf = [0u16; 520];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if n <= 0 {
        Vec::new()
    } else {
        buf[..n as usize].to_vec()
    }
}

#[cfg(windows)]
fn image_path(pid: u32) -> Option<Vec<u16>> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle.0, 0, buf.as_mut_ptr(), &mut len) != 0;
        let _ = CloseHandle(handle);
        (ok && len > 0).then(|| buf[..len as usize].to_vec())
    }
}

#[cfg(windows)]
fn wide_path_eq(title: &[u16], path: &[u16]) -> bool {
    if title.len() < path.len() {
        return false;
    }
    title[..path.len()]
        .iter()
        .zip(path)
        .all(|(&t, &p)| fold_ascii(t) == fold_ascii(p))
        && (title.len() == path.len()
            || title[path.len()] == ' ' as u16
            || title[path.len()] == '-' as u16)
}

#[cfg(windows)]
fn fold_ascii(c: u16) -> u16 {
    if c < 128 {
        (c as u8).to_ascii_lowercase() as u16
    } else {
        c
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn QueryFullProcessImageNameW(
        process: *mut core::ffi::c_void,
        flags: u32,
        name: *mut u16,
        size: *mut u32,
    ) -> i32;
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
/// Off Windows it is a plain `Command::new`. On Windows, stdin starts at NUL
/// so a missing console is not inherited, and [`install_conpty_hook`] attaches
/// a pseudoconsole at `CreateProcess` time. Stdout and stderr are left for the
/// caller: `output()` only captures them when they have not been set already.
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
        // The hook and the MCP server never reach `prepare_hidden_console`.
        // They still start programs, and those programs' consoles get hidden here.
        watch_child_consoles();
        cmd.stdin(Stdio::null());
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Point this process's `CreateProcessW` at [`create_process_hook`].
///
/// Only the calls this exe makes. WebView's own DLL keeps its import, so a
/// browser it starts is untouched.
#[cfg(windows)]
fn install_conpty_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let ok = unsafe { patch_create_process() };
        crate::paths::log_line(if ok {
            "child consoles go to a pseudoconsole"
        } else {
            "could not hook CreateProcessW; a console window may still appear"
        });
    });
}

#[cfg(windows)]
unsafe fn patch_create_process() -> bool {
    let module = GetModuleHandleW(std::ptr::null());
    let base = module.0 as *const u8;
    if base.is_null() {
        return false;
    }
    let e_lfanew = *(base.add(0x3C) as *const i32);
    if e_lfanew <= 0 {
        return false;
    }
    let optional = base.offset(e_lfanew as isize).add(24);
    if *(optional as *const u16) != 0x20B {
        return false;
    }
    let import_rva = *(optional.add(120) as *const u32);
    if import_rva == 0 {
        return false;
    }
    allow_cfg_target(create_process_hook as *const ());
    let mut desc = base.add(import_rva as usize) as *const ImageImport;
    while (*desc).name != 0 {
        let mut i = 0usize;
        loop {
            let ilt = base.add((*desc).original_first_thunk as usize) as *const u64;
            let thunk = *ilt.add(i);
            if thunk == 0 {
                break;
            }
            // High bit set: import by ordinal, no name.
            if thunk & (1 << 63) == 0 {
                let name = base.add((thunk as u32) as usize).add(2);
                if cstr_eq(name, b"CreateProcessW") {
                    let slot = base.add((*desc).first_thunk as usize) as *mut u64;
                    let slot = slot.add(i);
                    ORIG_CREATE_PROCESS
                        .store(*slot as *mut (), std::sync::atomic::Ordering::Relaxed);
                    if rewrite_iat(slot, create_process_hook as *const () as usize as u64) {
                        return true;
                    }
                }
            }
            i += 1;
        }
        desc = desc.add(1);
    }
    false
}

#[cfg(windows)]
#[repr(C)]
struct ImageImport {
    original_first_thunk: u32,
    time_date_stamp: u32,
    forwarder_chain: u32,
    name: u32,
    first_thunk: u32,
}

#[cfg(windows)]
fn cstr_eq(ptr: *const u8, ascii: &[u8]) -> bool {
    unsafe {
        for (i, &b) in ascii.iter().enumerate() {
            if *ptr.add(i) != b {
                return false;
            }
        }
        *ptr.add(ascii.len()) == 0
    }
}

#[cfg(windows)]
unsafe fn rewrite_iat(slot: *mut u64, value: u64) -> bool {
    let mut old = 0u32;
    if VirtualProtect(slot as *mut _, 8, 0x04, &mut old) == 0 {
        return false;
    }
    *slot = value;
    let mut now = 0u32;
    VirtualProtect(slot as *mut _, 8, old, &mut now);
    true
}

/// `SetProcessValidCallTargets`, so the indirect call through the patched
/// import is a legal CFG target.
#[cfg(windows)]
unsafe fn allow_cfg_target(func: *const ()) {
    type SetTargets = unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const core::ffi::c_void,
        usize,
        u32,
        *mut CfgTarget,
    ) -> i32;
    let name: Vec<u16> = "kernelbase.dll".encode_utf16().chain([0]).collect();
    let module = GetModuleHandleW(name.as_ptr());
    if module.is_invalid() {
        return;
    }
    let Some(set) = GetProcAddress(module, b"SetProcessValidCallTargets\0".as_ptr()) else {
        return;
    };
    let set: SetTargets = std::mem::transmute(set);
    let page = (func as usize) & !0xFFF;
    let mut info = CfgTarget {
        offset: func as usize - page,
        flags: 1,
    };
    let _ = set(GetCurrentProcess(), page as *const _, 0x1000, 1, &mut info);
}

#[cfg(windows)]
#[repr(C)]
struct CfgTarget {
    offset: usize,
    flags: usize,
}

#[cfg(windows)]
static ORIG_CREATE_PROCESS: std::sync::atomic::AtomicPtr<()> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

#[cfg(windows)]
type CreateProcessWFn = unsafe extern "system" fn(
    *const u16,
    *mut u16,
    *mut core::ffi::c_void,
    *mut core::ffi::c_void,
    i32,
    u32,
    *mut core::ffi::c_void,
    *const u16,
    *mut core::ffi::c_void,
    *mut windows::Win32::System::Threading::PROCESS_INFORMATION,
) -> i32;

#[cfg(windows)]
std::thread_local! {
    static IN_CREATE_PROCESS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `CreateProcessW` for this exe. A child that asked for no window is started
/// on a pseudoconsole instead, so it and anything it starts already have a
/// console and Windows Terminal is not opened.
#[cfg(windows)]
unsafe extern "system" fn create_process_hook(
    app: *const u16,
    cmdline: *mut u16,
    process_attrs: *mut core::ffi::c_void,
    thread_attrs: *mut core::ffi::c_void,
    inherit: i32,
    mut flags: u32,
    env: *mut core::ffi::c_void,
    cwd: *const u16,
    startup: *mut core::ffi::c_void,
    info: *mut windows::Win32::System::Threading::PROCESS_INFORMATION,
) -> i32 {
    let orig = ORIG_CREATE_PROCESS.load(std::sync::atomic::Ordering::Relaxed);
    if orig.is_null() {
        return 0;
    }
    let orig: CreateProcessWFn = std::mem::transmute(orig);
    let reentered = IN_CREATE_PROCESS.with(|c| c.replace(true));
    if reentered {
        IN_CREATE_PROCESS.with(|c| c.set(true));
        quiet_starting_cursor(startup);
        return orig(
            app,
            cmdline,
            process_attrs,
            thread_attrs,
            inherit,
            flags,
            env,
            cwd,
            startup,
            info,
        );
    }
    // Before the pseudoconsole: opening it starts a `conhost.exe`, and that is
    // what spins the pointer. Put the arrow in place of the busy cursor first.
    note_spawn();
    let mut pty = if flags & CREATE_NO_WINDOW != 0 && flags & EXTENDED_STARTUPINFO_PRESENT == 0 {
        ConPty::open()
    } else {
        None
    };
    let mut ex;
    let startup_ptr = if let Some(pty) = pty.as_mut() {
        flags = (flags & !CREATE_NO_WINDOW) | EXTENDED_STARTUPINFO_PRESENT;
        ex = pty.startup(startup);
        &mut ex.StartupInfo as *mut _ as *mut _
    } else {
        ex = windows::Win32::System::Threading::STARTUPINFOEXW::default();
        startup
    };
    // `ex` has to stay alive through the call: its attribute-list pointer is
    // what the extended startup info refers to.
    let _keep = &ex;
    quiet_starting_cursor(startup_ptr);
    let code = orig(
        app,
        cmdline,
        process_attrs,
        thread_attrs,
        inherit,
        flags,
        env,
        cwd,
        startup_ptr,
        info,
    );
    if let Some(pty) = pty {
        if code != 0 && !info.is_null() {
            pty.keep_until((*info).hProcess.0 as isize);
        }
    }
    IN_CREATE_PROCESS.with(|c| c.set(false));
    code
}

/// Keep the foreground pointer as it is while `startup`'s process starts.
#[cfg(windows)]
unsafe fn quiet_starting_cursor(startup: *mut core::ffi::c_void) {
    if startup.is_null() {
        return;
    }
    let info = &mut *(startup as *mut windows::Win32::System::Threading::STARTUPINFOW);
    // `cb == 0` means Windows ignores `dwFlags` and shows the busy pointer.
    if info.cb == 0 {
        info.cb = std::mem::size_of::<windows::Win32::System::Threading::STARTUPINFOW>() as u32;
    }
    info.dwFlags |= windows::Win32::System::Threading::STARTUPINFOW_FLAGS(STARTF_FORCEOFFFEEDBACK);
}

/// Put the system app-starting cursor back if it is currently standing in as
/// the arrow. The watcher restores it whenever spawns go quiet, so on a normal
/// exit there is nothing to undo; this covers quitting mid-burst.
pub(crate) fn restore_appstarting_cursor() {
    #[cfg(windows)]
    set_appstarting_arrow(false);
}

/// How long after a spawn the pseudoconsole's `conhost.exe` can still show its
/// app-starting feedback. The arrow stays swapped in for this long past the
/// last spawn, then the real cursor is put back.
#[cfg(windows)]
const APPSTARTING_TAIL_MS: u64 = 2500;

#[cfg(windows)]
static APPSTARTING_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(windows)]
static APPSTARTING_LAST_SPAWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// `true` while the arrow is standing in for the system app-starting cursor.
#[cfg(windows)]
static APPSTARTING_SWAPPED: std::sync::Mutex<bool> = std::sync::Mutex::new(false);

#[cfg(windows)]
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Note that a program is starting, and put the arrow in for the busy cursor.
///
/// A no-op until [`install_appstarting_cursor_suppressor`] has run, so the hook
/// and the MCP server - which spawn too, but have no window and never restore
/// the cursor - leave the system setting alone.
#[cfg(windows)]
fn note_spawn() {
    use std::sync::atomic::Ordering;
    if !APPSTARTING_ENABLED.load(Ordering::Relaxed) {
        return;
    }
    APPSTARTING_LAST_SPAWN.store(now_ms(), Ordering::Relaxed);
    set_appstarting_arrow(true);
}

/// Swap the system app-starting cursor for the arrow, or restore it. Only the
/// first swap and the matching restore touch the system; repeats are cheap.
#[cfg(windows)]
fn set_appstarting_arrow(on: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{
        CopyIcon, LoadCursorW, SetSystemCursor, SystemParametersInfoW, HCURSOR, HICON,
        IDC_ARROW, OCR_APPSTARTING, SPI_SETCURSORS, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };
    let Ok(mut swapped) = APPSTARTING_SWAPPED.lock() else {
        return;
    };
    if on == *swapped {
        return;
    }
    unsafe {
        if on {
            // SetSystemCursor consumes the handle it is given, so hand it a copy
            // of the shared arrow rather than the arrow itself.
            if let Ok(arrow) = LoadCursorW(None, IDC_ARROW) {
                if let Ok(copy) = CopyIcon(HICON(arrow.0)) {
                    if SetSystemCursor(HCURSOR(copy.0), OCR_APPSTARTING).is_ok() {
                        *swapped = true;
                    }
                }
            }
        } else {
            // Reload every system cursor from the user's settings, which puts
            // the real app-starting cursor back.
            let _ = SystemParametersInfoW(
                SPI_SETCURSORS,
                0,
                None,
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
            *swapped = false;
        }
    }
}

/// Keep the arrow in place of the busy cursor while programs are starting.
///
/// [`note_spawn`] swaps the arrow in the moment a spawn begins; this thread is
/// what swaps the real cursor back once nothing has started for a short while.
/// Restoring only when idle means an unexpected exit mid-burst self-heals: the
/// next time any app reloads the cursors (a theme or DPI change, the next sign
/// in) the setting returns, and in the common case the app is idle at exit and
/// the cursor is already back.
#[cfg(windows)]
fn install_appstarting_cursor_suppressor() {
    use std::sync::atomic::Ordering;
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        APPSTARTING_ENABLED.store(true, Ordering::Relaxed);
        std::thread::Builder::new()
            .name("appstarting-cursor".into())
            .spawn(|| loop {
                std::thread::sleep(std::time::Duration::from_millis(150));
                let idle = now_ms().saturating_sub(APPSTARTING_LAST_SPAWN.load(Ordering::Relaxed));
                if idle >= APPSTARTING_TAIL_MS {
                    set_appstarting_arrow(false);
                }
            })
            .ok();
    });
}

/// Pipes and the pseudoconsole a child is attached to.
#[cfg(windows)]
struct ConPty {
    hpc: isize,
    input_read: isize,
    input_write: isize,
    output_read: isize,
    output_write: isize,
    list: Vec<u8>,
}

#[cfg(windows)]
impl ConPty {
    unsafe fn open() -> Option<Self> {
        use windows::Win32::System::Console::{ClosePseudoConsole, CreatePseudoConsole, COORD};
        let mut input_read = std::ptr::null_mut();
        let mut input_write = std::ptr::null_mut();
        let mut output_read = std::ptr::null_mut();
        let mut output_write = std::ptr::null_mut();
        if CreatePipe(&mut input_read, &mut input_write, std::ptr::null(), 0) == 0
            || CreatePipe(&mut output_read, &mut output_write, std::ptr::null(), 0) == 0
        {
            close_raw(input_read);
            close_raw(input_write);
            close_raw(output_read);
            close_raw(output_write);
            return None;
        }
        let hpc = CreatePseudoConsole(
            COORD { X: 80, Y: 24 },
            windows::Win32::Foundation::HANDLE(input_read),
            windows::Win32::Foundation::HANDLE(output_write),
            0,
        );
        let Ok(hpc) = hpc else {
            close_raw(input_read);
            close_raw(input_write);
            close_raw(output_read);
            close_raw(output_write);
            return None;
        };
        let mut bytes = 0usize;
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut bytes);
        if bytes == 0 {
            let _ = ClosePseudoConsole(hpc);
            close_raw(input_read);
            close_raw(input_write);
            close_raw(output_read);
            close_raw(output_write);
            return None;
        }
        let mut list = vec![0u8; bytes];
        if InitializeProcThreadAttributeList(list.as_mut_ptr() as *mut _, 1, 0, &mut bytes) == 0 {
            let _ = ClosePseudoConsole(hpc);
            close_raw(input_read);
            close_raw(input_write);
            close_raw(output_read);
            close_raw(output_write);
            return None;
        }
        // The value is the handle itself. A pointer to the handle fails the
        // new process with STATUS_DLL_INIT_FAILED.
        let handle_bits = hpc.0 as *const core::ffi::c_void;
        if UpdateProcThreadAttribute(
            list.as_mut_ptr() as *mut _,
            0,
            0x0002_0016,
            handle_bits,
            std::mem::size_of::<isize>(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ) == 0
        {
            DeleteProcThreadAttributeList(list.as_mut_ptr() as *mut _);
            let _ = ClosePseudoConsole(hpc);
            close_raw(input_read);
            close_raw(input_write);
            close_raw(output_read);
            close_raw(output_write);
            return None;
        }
        Some(Self {
            hpc: hpc.0,
            input_read: input_read as isize,
            input_write: input_write as isize,
            output_read: output_read as isize,
            output_write: output_write as isize,
            list,
        })
    }

    unsafe fn startup(
        &mut self,
        original: *mut core::ffi::c_void,
    ) -> windows::Win32::System::Threading::STARTUPINFOEXW {
        use windows::Win32::System::Threading::{STARTUPINFOEXW, STARTUPINFOW};
        let mut ex = STARTUPINFOEXW::default();
        if !original.is_null() {
            ex.StartupInfo = *(original as *const STARTUPINFOW);
        }
        ex.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        ex.lpAttributeList = windows::Win32::System::Threading::LPPROC_THREAD_ATTRIBUTE_LIST(
            self.list.as_mut_ptr() as *mut _,
        );
        ex
    }

    /// Close the attribute list now, and the pseudoconsole once `process` exits.
    ///
    /// The output pipe is drained on the side. Waiting first fills that pipe
    /// and the child never reaches its exit.
    unsafe fn keep_until(mut self, process: isize) {
        DeleteProcThreadAttributeList(self.list.as_mut_ptr() as *mut _);
        self.list.clear();
        let hpc = std::mem::replace(&mut self.hpc, 0);
        let input_read = std::mem::replace(&mut self.input_read, 0);
        let input_write = std::mem::replace(&mut self.input_write, 0);
        let output_read = std::mem::replace(&mut self.output_read, 0);
        let output_write = std::mem::replace(&mut self.output_write, 0);
        drop(self);
        let mut dup = std::ptr::null_mut();
        let duplicated = DuplicateHandle(
            GetCurrentProcess(),
            process as *mut _,
            GetCurrentProcess(),
            &mut dup,
            0,
            0,
            0x2,
        ) != 0;
        if !duplicated {
            close_pty(hpc, input_read, input_write, output_read, output_write);
            return;
        }
        let dup = dup as isize;
        std::thread::spawn(move || {
            let dup = dup as *mut core::ffi::c_void;
            let reader = std::thread::spawn(move || drain_output(output_read));
            WaitForSingleObject(dup, 0xFFFF_FFFF);
            close_raw(dup);
            if hpc != 0 {
                windows::Win32::System::Console::ClosePseudoConsole(
                    windows::Win32::System::Console::HPCON(hpc),
                );
            }
            // Our copy of the write end keeps the drain blocked after the
            // pseudoconsole's copy is closed.
            close_raw(output_write as *mut _);
            let _ = reader.join();
            close_raw(input_read as *mut _);
            close_raw(input_write as *mut _);
            close_raw(output_read as *mut _);
        });
    }
}

#[cfg(windows)]
impl Drop for ConPty {
    fn drop(&mut self) {
        unsafe {
            if !self.list.is_empty() {
                DeleteProcThreadAttributeList(self.list.as_mut_ptr() as *mut _);
            }
            close_pty(
                self.hpc,
                self.input_read,
                self.input_write,
                self.output_read,
                self.output_write,
            );
            self.hpc = 0;
            self.list.clear();
        }
    }
}

#[cfg(windows)]
fn drain_output(output_read: isize) {
    let handle = output_read as *mut core::ffi::c_void;
    if handle.is_null() {
        return;
    }
    let mut buf = [0u8; 1024];
    loop {
        let mut n = 0u32;
        if unsafe {
            ReadFile(
                handle,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut n,
                std::ptr::null_mut(),
            )
        } == 0
            || n == 0
        {
            break;
        }
    }
}

#[cfg(windows)]
unsafe fn close_pty(
    hpc: isize,
    input_read: isize,
    input_write: isize,
    output_read: isize,
    output_write: isize,
) {
    use windows::Win32::System::Console::{ClosePseudoConsole, HPCON};
    if hpc != 0 {
        ClosePseudoConsole(HPCON(hpc));
    }
    close_raw(input_read as *mut _);
    close_raw(input_write as *mut _);
    close_raw(output_read as *mut _);
    close_raw(output_write as *mut _);
}

#[cfg(windows)]
unsafe fn close_raw(handle: *mut core::ffi::c_void) {
    if !handle.is_null() && handle as isize != -1 {
        CloseHandle(handle);
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn CreatePipe(
        read: *mut *mut core::ffi::c_void,
        write: *mut *mut core::ffi::c_void,
        attrs: *const core::ffi::c_void,
        size: u32,
    ) -> i32;
    fn ReadFile(
        file: *mut core::ffi::c_void,
        buf: *mut u8,
        len: u32,
        read: *mut u32,
        overlapped: *mut core::ffi::c_void,
    ) -> i32;
    fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
    fn DuplicateHandle(
        from: *mut core::ffi::c_void,
        source: *mut core::ffi::c_void,
        to: *mut core::ffi::c_void,
        target: *mut *mut core::ffi::c_void,
        access: u32,
        inherit: i32,
        options: u32,
    ) -> i32;
    fn WaitForSingleObject(handle: *mut core::ffi::c_void, millis: u32) -> u32;
    fn GetCurrentProcess() -> *mut core::ffi::c_void;
    fn VirtualProtect(addr: *mut core::ffi::c_void, size: usize, prot: u32, old: *mut u32) -> i32;
    fn GetModuleHandleW(name: *const u16) -> windows::Win32::Foundation::HMODULE;
    fn GetProcAddress(
        module: windows::Win32::Foundation::HMODULE,
        name: *const u8,
    ) -> Option<unsafe extern "system" fn()>;
    fn InitializeProcThreadAttributeList(
        list: *mut core::ffi::c_void,
        count: u32,
        flags: u32,
        size: *mut usize,
    ) -> i32;
    fn UpdateProcThreadAttribute(
        list: *mut core::ffi::c_void,
        flags: u32,
        attribute: usize,
        value: *const core::ffi::c_void,
        size: usize,
        previous: *mut core::ffi::c_void,
        returned: *mut usize,
    ) -> i32;
    fn DeleteProcThreadAttributeList(list: *mut core::ffi::c_void);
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

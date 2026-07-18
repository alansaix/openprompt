use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tauri::Manager;

// ponytail: single JSON file, last-writer-wins.
// Move to SQLite if concurrent writes ever become a real problem.
fn store_path() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
        .join(".aipub-agent")
        .join("store.json")
}

fn read_store() -> Value {
    std::fs::read_to_string(store_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({ "projects": [] }))
}

fn write_store(v: &Value) -> Result<(), String> {
    let p = store_path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let body = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    // atomic: write to a temp file then rename over the real one, so a process
    // killed mid-write can never truncate the store into an empty/corrupt file
    // (which read_store's fallback would then persist as data loss).
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, &body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn append_prompt(store: &mut Value, project_id: &str, text: &str, source: &str) -> Result<(), String> {
    let projects = store["projects"].as_array_mut().ok_or("corrupt store")?;
    let proj = projects
        .iter_mut()
        .find(|p| p["id"].as_str() == Some(project_id))
        .ok_or("Project not found")?;
    proj["prompts"]
        .as_array_mut()
        .ok_or("corrupt store")?
        .push(json!({
            "id": now_ms().to_string(),
            "text": text,
            "source": source,
            "at": now_ms()
        }));
    Ok(())
}

#[tauri::command]
fn get_store() -> Value {
    read_store()
}

#[tauri::command]
fn create_project(name: String) -> Result<Value, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("Project name is empty".into());
    }
    let mut store = read_store();
    let projects = store["projects"].as_array_mut().ok_or("corrupt store")?;
    if projects
        .iter()
        .any(|p| p["name"].as_str() == Some(name.as_str()))
    {
        return Err(format!("Project \"{name}\" already exists"));
    }
    projects.push(json!({
        "id": now_ms().to_string(),
        "name": name,
        "createdAt": now_ms(),
        "prompts": []
    }));
    write_store(&store)?;
    Ok(store)
}

#[tauri::command]
fn delete_project(id: String) -> Result<Value, String> {
    let mut store = read_store();
    store["projects"]
        .as_array_mut()
        .ok_or("corrupt store")?
        .retain(|p| p["id"].as_str() != Some(id.as_str()));
    if store["activeProjectId"].as_str() == Some(id.as_str()) {
        store["activeProjectId"] = Value::Null;
    }
    write_store(&store)?;
    Ok(store)
}

#[tauri::command]
fn set_active_project(id: String) -> Result<Value, String> {
    let mut store = read_store();
    store["activeProjectId"] = json!(id);
    write_store(&store)?;
    Ok(store)
}

#[tauri::command]
fn set_settings(
    app: tauri::AppHandle,
    autostart: bool,
    background: bool,
    sources: Option<std::collections::HashMap<String, bool>>,
) -> Result<Value, String> {
    let mut store = read_store();
    store["settings"] = json!({
        "autostart": autostart,
        "background": background,
        // per-IDE capture toggles; a missing key means "on"
        "sources": sources.unwrap_or_default()
    });
    write_store(&store)?;
    use tauri_plugin_autostart::ManagerExt;
    let launcher = app.autolaunch();
    if autostart {
        launcher.enable().map_err(|e| e.to_string())?;
    } else {
        let _ = launcher.disable(); // fine if it was never registered
    }
    Ok(store)
}

/// Whether the app has the macOS Accessibility permission prompt capture needs.
#[tauri::command]
fn ax_trusted() -> bool {
    #[cfg(target_os = "macos")]
    {
        mac::ax::is_trusted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Opens Privacy & Security → Accessibility (the app-toggle list), and prompts
/// macOS so this process can appear in that list.
#[tauri::command]
fn open_accessibility_settings(app: tauri::AppHandle) {
    show_main_window(&app);
    #[cfg(target_os = "macos")]
    {
        // Shows the system sheet ("Open System Settings") and registers us with TCC.
        mac::ax::prompt_for_trust();
        // macOS 13+ / Tahoe: must use PrivacySecurity.extension — the old
        // preference.security URL can land on the wrong page with no app list.
        // Opening twice is a known workaround when the first navigation sticks
        // on the Privacy & Security root.
        std::thread::spawn(|| {
            const URL: &str =
                "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Accessibility";
            let open = || {
                let _ = std::process::Command::new("open").arg(URL).status();
            };
            open();
            std::thread::sleep(std::time::Duration::from_millis(900));
            open();
        });
    }
}

/// Fallback for when the silent auto-restart didn't kick in (e.g. dev builds).
#[tauri::command]
fn restart_app(app: tauri::AppHandle) {
    app.restart();
}

fn show_main_window(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::process::Command;
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::Mutex;

    use super::{append_prompt, read_store, store_path, write_store};

    /// (frontmost app name, prompt source tag)
    const WATCHED: [(&str, &str); 3] = [
        ("Claude", "claude"),
        ("Cursor", "cursor"),
        ("Antigravity", "antigravity"),
    ];
    /// Cursor/Antigravity: capture only from the chat/composer box, never the
    /// code editor — accept the focused field only when its AX label/placeholder/
    /// DOM classes match one of these. "aislash" is the DOM class of Cursor's
    /// chat box, its only AX marker: description/title/placeholder are all
    /// empty. "message input" is Antigravity's chat box AXDescription. ponytail:
    /// string hints against current UIs; extend when an update renames a chat
    /// input.
    const CHAT_HINTS: [&str; 8] = [
        "chat", "ask", "plan", "composer", "agent", "prompt", "aislash", "message input",
    ];

    /// Shared with the CGEventTap callback thread.
    /// 0 = unwatched app frontmost, else index into WATCHED + 1.
    static FRONT: AtomicU8 = AtomicU8::new(0);
    static LAST_TEXT: Mutex<String> = Mutex::new(String::new());

    pub mod ax {
        use core_foundation::base::{CFType, CFTypeRef, TCFType};
        use core_foundation::boolean::CFBoolean;
        use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
        use core_foundation::string::{CFString, CFStringRef};

        enum Opaque {}
        type AXUIElementRef = *const Opaque;

        #[link(name = "ApplicationServices", kind = "framework")]
        extern "C" {
            fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
            fn AXUIElementCopyAttributeValue(
                element: AXUIElementRef,
                attribute: CFStringRef,
                value: *mut CFTypeRef,
            ) -> i32;
            fn AXUIElementSetAttributeValue(
                element: AXUIElementRef,
                attribute: CFStringRef,
                value: CFTypeRef,
            ) -> i32;
            fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> u8;
        }

        fn app_element(pid: i32) -> Option<CFType> {
            let el = unsafe { AXUIElementCreateApplication(pid) };
            if el.is_null() {
                None
            } else {
                Some(unsafe { CFType::wrap_under_create_rule(el as CFTypeRef) })
            }
        }

        fn attr(el: &CFType, name: &str) -> Option<CFType> {
            let key = CFString::new(name);
            let mut out: CFTypeRef = std::ptr::null();
            let err = unsafe {
                AXUIElementCopyAttributeValue(
                    el.as_CFTypeRef() as AXUIElementRef,
                    key.as_concrete_TypeRef(),
                    &mut out,
                )
            };
            if err == 0 && !out.is_null() {
                Some(unsafe { CFType::wrap_under_create_rule(out) })
            } else {
                None
            }
        }

        fn attr_string(el: &CFType, name: &str) -> Option<String> {
            attr(el, name)?.downcast::<CFString>().map(|s| s.to_string())
        }

        /// AXDOMClassList (Chromium apps only) joined to one string.
        fn attr_classes(el: &CFType) -> Option<String> {
            use core_foundation::array::{CFArray, CFArrayRef};
            let v = attr(el, "AXDOMClassList")?;
            if !v.instance_of::<CFArray>() {
                return None;
            }
            let arr: CFArray<CFString> =
                unsafe { CFArray::wrap_under_get_rule(v.as_CFTypeRef() as CFArrayRef) };
            Some(arr.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(" "))
        }

        pub fn is_trusted() -> bool {
            unsafe { AXIsProcessTrustedWithOptions(std::ptr::null()) != 0 }
        }

        /// Prompts the user for Accessibility permission if not yet granted.
        pub fn prompt_for_trust() {
            let key = CFString::from_static_string("AXTrustedCheckOptionPrompt");
            let dict = CFDictionary::from_CFType_pairs(&[(
                key.as_CFType(),
                CFBoolean::true_value().as_CFType(),
            )]);
            unsafe { AXIsProcessTrustedWithOptions(dict.as_concrete_TypeRef()) };
        }

        /// Electron apps hide their web-content AX tree until this is set.
        pub fn enable_electron_ax(pid: i32) {
            if let Some(app) = app_element(pid) {
                let key = CFString::new("AXManualAccessibility");
                unsafe {
                    AXUIElementSetAttributeValue(
                        app.as_CFTypeRef() as AXUIElementRef,
                        key.as_concrete_TypeRef(),
                        CFBoolean::true_value().as_CFTypeRef(),
                    );
                }
            }
        }

        /// (text, lowercased label) of the app's focused text field, or None if
        /// focus is elsewhere. The label joins description/title/placeholder so
        /// callers can tell a chat box from a code editor or search field.
        pub fn focused_input(pid: i32) -> Option<(String, String)> {
            let app = app_element(pid)?;
            let focused = attr(&app, "AXFocusedUIElement")?;
            match attr_string(&focused, "AXRole").as_deref() {
                Some("AXTextArea") | Some("AXTextField") => {
                    let text = attr_string(&focused, "AXValue")?;
                    // include DOM classes: Cursor's chat box has empty
                    // description/title/placeholder, only its class identifies it
                    let label = ["AXDescription", "AXTitle", "AXPlaceholderValue"]
                        .iter()
                        .filter_map(|a| attr_string(&focused, a))
                        .chain(attr_classes(&focused))
                        .collect::<Vec<_>>()
                        .join(" ")
                        .to_lowercase();
                    Some((text, label))
                }
                _ => None,
            }
        }
    }

    /// Antigravity's Chromium ignores AXManualAccessibility, but the app always
    /// runs with a DevTools port (it appends remote-debugging-port=0 itself);
    /// sending Accessibility.enable over it switches on the native AX tree, and
    /// the tree stays on after the socket closes. ponytail: hand-rolled minimal
    /// WebSocket write (one masked text frame, localhost, fixed key/zero mask)
    /// to avoid a ws dependency.
    mod cdp {
        use std::io::{Read, Write};
        use std::net::TcpStream;
        use std::path::PathBuf;
        use std::time::Duration;

        fn connect(port: u16) -> Option<TcpStream> {
            let s = TcpStream::connect_timeout(
                &([127, 0, 0, 1], port).into(),
                Duration::from_secs(2),
            )
            .ok()?;
            s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
            s.set_write_timeout(Some(Duration::from_secs(2))).ok()?;
            Some(s)
        }

        fn devtools_port(app_support_dir: &str) -> Option<u16> {
            let p = PathBuf::from(std::env::var("HOME").ok()?)
                .join("Library/Application Support")
                .join(app_support_dir)
                .join("DevToolsActivePort");
            std::fs::read_to_string(p).ok()?.lines().next()?.trim().parse().ok()
        }

        fn ws_send_once(port: u16, path: &str, payload: &str) -> Option<()> {
            let mut s = connect(port)?;
            write!(
                s,
                "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n\
                 Connection: Upgrade\r\nSec-WebSocket-Key: x3JJHMbDL1EzLkh9GBhXDw==\r\n\
                 Sec-WebSocket-Version: 13\r\n\r\n"
            )
            .ok()?;
            // read the 101 handshake up to the blank line
            let mut hdr = Vec::new();
            let mut b = [0u8; 1];
            while !hdr.ends_with(b"\r\n\r\n") && hdr.len() < 4096 {
                s.read_exact(&mut b).ok()?;
                hdr.push(b[0]);
            }
            // one masked text frame (zero mask key leaves the payload as-is)
            let mut frame = vec![0x81u8];
            match payload.len() {
                n if n < 126 => frame.push(0x80 | n as u8),
                n => {
                    frame.push(0x80 | 126);
                    frame.extend((n as u16).to_be_bytes());
                }
            }
            frame.extend([0u8; 4]);
            frame.extend(payload.as_bytes());
            s.write_all(&frame).ok()?;
            // wait for any reply frame so the command is processed before close
            let mut buf = [0u8; 256];
            let _ = s.read(&mut buf);
            Some(())
        }

        /// Best-effort: enable Chromium accessibility on every page target.
        pub fn enable_accessibility(app_support_dir: &str) {
            let Some(port) = devtools_port(app_support_dir) else { return };
            let Some(mut s) = connect(port) else { return };
            let mut list = String::new();
            if write!(
                s,
                "GET /json/list HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n"
            )
            .is_err()
                || s.read_to_string(&mut list).is_err()
            {
                return;
            }
            let Some(json_start) = list.find("\r\n\r\n") else { return };
            let Ok(targets) = serde_json::from_str::<serde_json::Value>(
                list[json_start..].trim_start_matches(|c: char| c != '['),
            ) else {
                return;
            };
            for t in targets.as_array().into_iter().flatten() {
                if t["type"] == "page" {
                    if let Some(ws_path) = t["webSocketDebuggerUrl"]
                        .as_str()
                        .and_then(|u| u.find("/devtools").map(|i| &u[i..]))
                    {
                        let _ = ws_send_once(
                            port,
                            ws_path,
                            r#"{"id":1,"method":"Accessibility.enable"}"#,
                        );
                    }
                }
            }
        }
    }

    /// Listen-only key tap: logging fires only on a real Enter press in Claude,
    /// so switching chats or clearing the input never records a prompt.
    pub mod tap {
        use std::ffi::c_void;
        use std::sync::atomic::{AtomicPtr, Ordering};

        use super::{log_to_active, FRONT, LAST_TEXT, WATCHED};
        use core_foundation::runloop::kCFRunLoopCommonModes;

        type Callback =
            extern "C" fn(*const c_void, u32, *const c_void, *mut c_void) -> *const c_void;

        const KEY_DOWN: u32 = 10; // kCGEventKeyDown
        const FIELD_KEYCODE: u32 = 9; // kCGKeyboardEventKeycode
        const SHIFT_MASK: u64 = 1 << 17; // kCGEventFlagMaskShift
        // the system disables a tap whose callback runs too long / on user input
        const TAP_DISABLED_TIMEOUT: u32 = 0xFFFF_FFFE;
        const TAP_DISABLED_USER_INPUT: u32 = 0xFFFF_FFFF;

        // so the callback can re-enable the tap if macOS disables it
        static TAP_PORT: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

        #[link(name = "ApplicationServices", kind = "framework")]
        extern "C" {
            fn CGEventTapCreate(
                tap: u32,
                place: u32,
                options: u32,
                events_of_interest: u64,
                callback: Callback,
                user_info: *mut c_void,
            ) -> *mut c_void;
            fn CGEventTapEnable(tap: *mut c_void, enable: bool);
            fn CGEventGetIntegerValueField(event: *const c_void, field: u32) -> i64;
            fn CGEventGetFlags(event: *const c_void) -> u64;
            fn CFMachPortCreateRunLoopSource(
                allocator: *const c_void,
                port: *mut c_void,
                order: isize,
            ) -> *mut c_void;
            fn CFRunLoopGetCurrent() -> *mut c_void;
            fn CFRunLoopAddSource(rl: *mut c_void, source: *mut c_void, mode: *const c_void);
            fn CFRunLoopRun();
        }

        // ponytail: this runs on the event-tap watchdog's clock — it MUST be
        // fast. No subprocesses, no cross-process AX calls here, or macOS
        // disables the tap and capture dies. All the slow work (frontmost
        // detection, reading Claude's input) is done by the watcher thread,
        // which feeds IS_CLAUDE + LAST_TEXT.
        extern "C" fn on_event(
            _proxy: *const c_void,
            etype: u32,
            event: *const c_void,
            _user_info: *mut c_void,
        ) -> *const c_void {
            if etype == TAP_DISABLED_TIMEOUT || etype == TAP_DISABLED_USER_INPUT {
                let port = TAP_PORT.load(Ordering::Relaxed);
                if !port.is_null() {
                    unsafe { CGEventTapEnable(port, true) };
                }
                return event;
            }
            let front = FRONT.load(Ordering::Relaxed) as usize;
            if etype == KEY_DOWN && front > 0 {
                let keycode = unsafe { CGEventGetIntegerValueField(event, FIELD_KEYCODE) };
                let shift = unsafe { CGEventGetFlags(event) } & SHIFT_MASK != 0;
                // 36 = Return, 76 = keypad Enter; Shift+Enter is a newline
                if (keycode == 36 || keycode == 76) && !shift {
                    // take LAST_TEXT (kept fresh by the watcher's 200ms AX poll)
                    // and clear it so key-repeat can't log the same prompt twice
                    let text = LAST_TEXT
                        .lock()
                        .map(|mut t| std::mem::take(&mut *t))
                        .unwrap_or_default();
                    // "/" drafts are command-palette picks (/goal, /loop …):
                    // Enter selects the command, it isn't a sent prompt
                    if !text.is_empty() && !text.starts_with('/') {
                        log_to_active(&text, WATCHED[front - 1].1);
                    }
                }
            }
            event
        }

        /// Requires Accessibility trust; silently does nothing without it.
        pub fn spawn() {
            std::thread::spawn(|| unsafe {
                let tap = CGEventTapCreate(
                    1, // kCGSessionEventTap
                    0, // kCGHeadInsertEventTap
                    1, // kCGEventTapOptionListenOnly
                    1u64 << KEY_DOWN,
                    on_event,
                    std::ptr::null_mut(),
                );
                if tap.is_null() {
                    return;
                }
                TAP_PORT.store(tap, Ordering::Relaxed);
                let src = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
                CFRunLoopAddSource(CFRunLoopGetCurrent(), src, kCFRunLoopCommonModes as *const c_void);
                CGEventTapEnable(tap, true);
                CFRunLoopRun();
            });
        }
    }

    fn log_to_active(text: &str, source: &str) {
        let mut store = read_store();
        // per-IDE capture toggle from Settings; absent means on
        if store["settings"]["sources"][source].as_bool() == Some(false) {
            return;
        }
        let active = store["activeProjectId"].as_str().unwrap_or("").to_string();
        let active_ok = store["projects"]
            .as_array()
            .is_some_and(|a| a.iter().any(|p| p["id"].as_str() == Some(active.as_str())));
        if active_ok && append_prompt(&mut store, &active, text, source).is_ok() {
            let _ = write_store(&store);
        }
    }

    /// Frontmost app name via `lsappinfo` (built-in, needs no permissions).
    fn frontmost_app_name() -> Option<String> {
        let front = Command::new("lsappinfo").arg("front").output().ok()?;
        let asn = String::from_utf8_lossy(&front.stdout).trim().to_string();
        if asn.is_empty() {
            return None;
        }
        let info = Command::new("lsappinfo")
            .args(["info", "-only", "name", &asn])
            .output()
            .ok()?;
        let s = String::from_utf8_lossy(&info.stdout).to_string();
        s.split('=')
            .nth(1)
            .map(|v| v.trim().trim_matches('"').to_string())
    }

    fn pid_of(app_name: &str) -> Option<i32> {
        // -a: BSD pgrep excludes its own ancestors by default — when the app is
        // launched from Cursor's integrated terminal, Cursor IS an ancestor and
        // would never be found without it
        let out = Command::new("pgrep").args(["-a", "-x", app_name]).output().ok()?;
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()?
            .trim()
            .parse()
            .ok()
    }

    pub fn build_tray_menu(
        app: &tauri::AppHandle,
    ) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
        use tauri::menu::{CheckMenuItemBuilder, MenuBuilder};
        let store = read_store();
        let active = store["activeProjectId"].as_str().unwrap_or("").to_string();
        let projects = store["projects"].as_array().cloned().unwrap_or_default();
        let mut b = MenuBuilder::new(app)
            .text("open", "Open AIPUB Agent")
            .separator();
        if projects.is_empty() {
            b = b.text("noproj", "No projects yet — create one in the app");
        }
        for p in &projects {
            let (Some(id), Some(name)) = (p["id"].as_str(), p["name"].as_str()) else {
                continue;
            };
            let item = CheckMenuItemBuilder::with_id(id, name)
                .checked(id == active)
                .build(app)?;
            b = b.item(&item);
        }
        b.separator().text("quit", "Quit AIPUB Agent").build()
    }

    /// Rebuild the tray menu + menu-bar title from the store (main thread).
    pub fn refresh_tray(handle: &tauri::AppHandle) {
        let h = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            if let Some(tray) = h.tray_by_id("tray") {
                if let Ok(menu) = build_tray_menu(&h) {
                    let _ = tray.set_menu(Some(menu));
                }
                let store = read_store();
                let name = store["projects"]
                    .as_array()
                    .and_then(|a| a.iter().find(|p| p["id"] == store["activeProjectId"]))
                    .and_then(|p| p["name"].as_str())
                    .map(|n| format!("📁 {n}"));
                let _ = tray.set_title(name.as_deref().or(Some("📁")));
            }
        });
    }

    /// Tracks which watched app (Claude/Cursor) is frontmost + its prompt-box
    /// text for the Enter tap, and keeps the tray menu in sync with the store.
    pub fn spawn_watcher(handle: tauri::AppHandle) {
        std::thread::spawn(move || {
            let mut front: usize = 0;
            let mut pid: Option<i32> = None;
            let mut ax_ready = false;
            let mut tick: u32 = 0;
            let mut last_mtime: Option<std::time::SystemTime> = None;
            let launched_trusted = ax::is_trusted();
            let mut tap_spawned = false;
            loop {
                // ponytail: 200ms AX poll, frontmost check every 1s
                std::thread::sleep(std::time::Duration::from_millis(200));
                tick = tick.wrapping_add(1);
                if tick % 5 == 1 {
                    if !tap_spawned && ax::is_trusted() {
                        tap::spawn();
                        tap_spawned = true;
                        // a tap created in a process launched WITHOUT trust never
                        // receives events — silently relaunch so capture works.
                        // Dev builds skip this: tauri dev kills vite on restart
                        // (white screen); restart `tauri dev` by hand instead.
                        if !launched_trusted && !cfg!(debug_assertions) {
                            let h = handle.clone();
                            let _ = handle.run_on_main_thread(move || h.restart());
                        }
                    }
                    let name = frontmost_app_name();
                    let new_front = WATCHED
                        .iter()
                        .position(|(n, _)| Some(*n) == name.as_deref())
                        .map_or(0, |i| i + 1);
                    if new_front != front {
                        front = new_front;
                        pid = None;
                        ax_ready = false;
                        // never let a draft from one app be logged as another's
                        if let Ok(mut t) = LAST_TEXT.lock() {
                            t.clear();
                        }
                    }
                    FRONT.store(front as u8, Ordering::Relaxed);
                    // keep the tray menu in sync with whoever wrote the store
                    let mtime = std::fs::metadata(store_path())
                        .ok()
                        .and_then(|m| m.modified().ok());
                    if mtime != last_mtime {
                        last_mtime = mtime;
                        refresh_tray(&handle);
                    }
                }
                if front == 0 {
                    continue;
                }
                let app_name = WATCHED[front - 1].0;
                if pid.is_none() {
                    pid = pid_of(app_name);
                    ax_ready = false;
                }
                let Some(p) = pid else { continue };
                if !ax_ready {
                    ax::enable_electron_ax(p);
                    if app_name == "Antigravity" {
                        cdp::enable_accessibility("Antigravity");
                    }
                    ax_ready = true;
                }
                match ax::focused_input(p) {
                    Some((text, label)) => {
                        // Claude's only text field is the prompt box; Cursor has
                        // many (code editor, search, terminal) — accept only its
                        // chat/composer input, or Enter would log code lines
                        let is_prompt_box =
                            app_name == "Claude" || CHAT_HINTS.iter().any(|k| label.contains(k));
                        let text = if is_prompt_box { text.trim() } else { "" };
                        if let Ok(mut t) = LAST_TEXT.lock() {
                            if *t != text {
                                *t = text.to_string();
                            }
                        }
                    }
                    None => {
                        // no text field focused — drop the draft, or Enter
                        // pressed elsewhere would log a stale prompt
                        if let Ok(mut t) = LAST_TEXT.lock() {
                            t.clear();
                        }
                        if pid_of(app_name) != Some(p) {
                            pid = None; // app restarted
                        }
                    }
                }
            }
        });
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .invoke_handler(tauri::generate_handler![
            get_store,
            create_project,
            delete_project,
            set_active_project,
            set_settings,
            ax_trusted,
            open_accessibility_settings,
            restart_app
        ])
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    let background = read_store()["settings"]["background"]
                        .as_bool()
                        .unwrap_or(true);
                    if background {
                        // keep capturing; the app lives in the menu bar (quit there)
                        api.prevent_close();
                        let _ = window.hide();
                    } else {
                        window.app_handle().exit(0);
                    }
                }
            }
        })
        .setup(|app| {
            #[cfg(target_os = "macos")]
            {
                // Don't auto-prompt here — the system sheet often opens behind other
                // windows at launch. The in-app banner CTA calls prompt_for_trust.

                let menu = mac::build_tray_menu(app.handle())?;
                let mut tray = tauri::tray::TrayIconBuilder::with_id("tray")
                    .menu(&menu)
                    .show_menu_on_left_click(true)
                    .on_menu_event(|app, event| match event.id().as_ref() {
                        "open" => show_main_window(app),
                        "quit" => app.exit(0),
                        "noproj" => {}
                        id => {
                            let mut store = read_store();
                            store["activeProjectId"] = json!(id);
                            let _ = write_store(&store);
                            mac::refresh_tray(app);
                        }
                    });
                if let Some(icon) = app.default_window_icon() {
                    tray = tray.icon(icon.clone());
                }
                tray.build(app)?;
                mac::refresh_tray(app.handle());

                mac::spawn_watcher(app.handle().clone());
            }

            // honor the saved run-on-boot setting
            {
                use tauri_plugin_autostart::ManagerExt;
                let launcher = app.autolaunch();
                if read_store()["settings"]["autostart"].as_bool().unwrap_or(false) {
                    let _ = launcher.enable();
                } else {
                    let _ = launcher.disable();
                }
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            // dock icon click while the window is hidden (background mode)
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen {
                has_visible_windows: false,
                ..
            } = event
            {
                show_main_window(app);
            }
        });
}

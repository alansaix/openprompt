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
fn set_settings(app: tauri::AppHandle, autostart: bool, background: bool) -> Result<Value, String> {
    let mut store = read_store();
    store["settings"] = json!({ "autostart": autostart, "background": background });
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
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    use super::{append_prompt, read_store, store_path, write_store};

    /// Shared with the CGEventTap callback thread.
    static IS_CLAUDE: AtomicBool = AtomicBool::new(false);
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

        /// Text of the app's focused text field, or None if focus is elsewhere.
        pub fn focused_input_text(pid: i32) -> Option<String> {
            let app = app_element(pid)?;
            let focused = attr(&app, "AXFocusedUIElement")?;
            match attr_string(&focused, "AXRole").as_deref() {
                Some("AXTextArea") | Some("AXTextField") => attr_string(&focused, "AXValue"),
                _ => None,
            }
        }
    }

    /// Listen-only key tap: logging fires only on a real Enter press in Claude,
    /// so switching chats or clearing the input never records a prompt.
    pub mod tap {
        use std::ffi::c_void;
        use std::sync::atomic::{AtomicPtr, Ordering};

        use super::{log_to_active, IS_CLAUDE, LAST_TEXT};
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
            if etype == KEY_DOWN && IS_CLAUDE.load(Ordering::Relaxed) {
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
                        log_to_active(&text);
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

    fn log_to_active(text: &str) {
        let mut store = read_store();
        let active = store["activeProjectId"].as_str().unwrap_or("").to_string();
        let active_ok = store["projects"]
            .as_array()
            .is_some_and(|a| a.iter().any(|p| p["id"].as_str() == Some(active.as_str())));
        if active_ok && append_prompt(&mut store, &active, text, "claude").is_ok() {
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

    fn claude_pid() -> Option<i32> {
        let out = Command::new("pgrep").args(["-x", "Claude"]).output().ok()?;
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

    /// Tracks Claude's frontmost state + input text for the Enter tap, and keeps
    /// the tray menu in sync with the store.
    pub fn spawn_watcher(handle: tauri::AppHandle) {
        std::thread::spawn(move || {
            let mut is_claude = false;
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
                    is_claude = frontmost_app_name().as_deref() == Some("Claude");
                    IS_CLAUDE.store(is_claude, Ordering::Relaxed);
                    // keep the tray menu in sync with whoever wrote the store
                    let mtime = std::fs::metadata(store_path())
                        .ok()
                        .and_then(|m| m.modified().ok());
                    if mtime != last_mtime {
                        last_mtime = mtime;
                        refresh_tray(&handle);
                    }
                }
                if !is_claude {
                    continue;
                }
                if pid.is_none() {
                    pid = claude_pid();
                    ax_ready = false;
                }
                let Some(p) = pid else { continue };
                if !ax_ready {
                    ax::enable_electron_ax(p);
                    ax_ready = true;
                }
                match ax::focused_input_text(p) {
                    Some(text) => {
                        let text = text.trim();
                        if let Ok(mut t) = LAST_TEXT.lock() {
                            if *t != text {
                                *t = text.to_string();
                            }
                        }
                    }
                    None => {
                        if claude_pid() != Some(p) {
                            pid = None; // Claude restarted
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

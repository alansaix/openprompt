//! macOS Enhance: Accessibility draft tracking and write-back (`engines.ax`),
//! and the two AppKit calls the overlay windows need.

use std::process::Command;

use crate::platform::shared::{disarm, report_draft, watched_front, FrontApp, TICK};

/// AppKit through the `objc`/`cocoa` crates tauri-nspanel re-exports: the
/// frontmost app, app activation, and a panel class that never takes focus.
// The plugin re-exports the old cocoa crate, whose macros carry a clippy cfg.
#[allow(deprecated, unexpected_cfgs)]
pub mod appkit {
    use std::ffi::CStr;
    use std::sync::OnceLock;

    use tauri_nspanel::cocoa::base::{id, BOOL, NO, YES};
    use tauri_nspanel::objc::declare::ClassDecl;
    use tauri_nspanel::objc::runtime::{Class, Object, Sel};
    use tauri_nspanel::objc::{class, msg_send, sel, sel_impl};
    use tauri_nspanel::raw_nspanel::object_setClass;

    /// `NSApplicationActivateIgnoringOtherApps`
    const ACTIVATE_IGNORING_OTHER_APPS: u64 = 1 << 1;

    /// (pid, localized name) of the frontmost app - `NSWorkspace`, in-process.
    /// The `lsappinfo` route this replaces spawned three processes per poll,
    /// fifteen a second while the watcher ran.
    pub fn frontmost_app() -> Option<(i32, String)> {
        unsafe {
            let workspace: id = msg_send![class!(NSWorkspace), sharedWorkspace];
            let app: id = msg_send![workspace, frontmostApplication];
            if app.is_null() {
                return None;
            }
            let pid: i32 = msg_send![app, processIdentifier];
            let name: id = msg_send![app, localizedName];
            if name.is_null() {
                return None;
            }
            let utf8: *const std::os::raw::c_char = msg_send![name, UTF8String];
            if utf8.is_null() {
                return None;
            }
            let name = CStr::from_ptr(utf8).to_string_lossy().into_owned();
            (!name.is_empty()).then_some((pid, name))
        }
    }

    /// Bring `pid`'s app forward. `NSRunningApplication`, not `osascript`:
    /// System Events needs an Automation grant the user was never asked for,
    /// and a denied or pending prompt left the write-back pasting into whatever
    /// happened to be in front.
    pub fn activate(pid: i32) {
        unsafe {
            let app: id = msg_send![
                class!(NSRunningApplication),
                runningApplicationWithProcessIdentifier: pid
            ];
            if !app.is_null() {
                let _: BOOL = msg_send![app, activateWithOptions: ACTIVATE_IGNORING_OTHER_APPS];
            }
        }
    }

    /// The fallback when [`activate`] is refused: System Events, which needs
    /// the user's Automation grant and a process spawn - so not the first try.
    pub fn activate_via_system_events(pid: i32) {
        let _ = std::process::Command::new("osascript")
            .args([
                "-e",
                &format!(
                    "tell application \"System Events\" to set frontmost of \
                     (first process whose unix id is {pid}) to true"
                ),
            ])
            .status();
    }

    extern "C" fn never(_: &Object, _: Sel) -> BOOL {
        NO
    }

    /// Make a click on this panel leave the user's app in front.
    ///
    /// The non-activating style only works when a window is created with it;
    /// set later, as tauri-nspanel does, AppKit keeps the window's
    /// `_preventsActivation` flag off. So a click on the notch activated
    /// OpenPrompt, and activation brings every one of its windows forward:
    /// the main window jumped over whatever the user was working in. This sets
    /// the flag the init-time style would have (private, so only if present).
    pub fn prevent_activation(window: &tauri::WebviewWindow) {
        let Ok(ns_window) = window.ns_window() else {
            return;
        };
        let ns_window = ns_window as id;
        unsafe {
            let known: BOOL =
                msg_send![ns_window, respondsToSelector: sel!(_setPreventsActivation:)];
            if known == YES {
                let _: () = msg_send![ns_window, _setPreventsActivation: YES];
            }
        }
    }

    /// Turn a tauri-nspanel panel into one that can never become key or main.
    ///
    /// `RawNSPanel` answers YES to `canBecomeKeyWindow`, so a click on the notch
    /// took keyboard focus off the IDE: the IDE stayed the active app, but the
    /// ⌘A/⌘V of the Enhance write-back went to the notch's own webview and the
    /// draft never changed - "Enhanced", nothing enhanced. Codenotch's panel is
    /// `canBecomeKey = false` for the same reason.
    ///
    /// Two things follow for the page. Clicks still arrive, but as first
    /// clicks on an inactive window, so the webview must accept first mouse.
    /// Mouse moves do not: WKWebView's tracking area is active in a key window
    /// only, so hover has to be fed from outside (`notch::feed_pointer`).
    pub fn deny_key_window(window: &tauri::WebviewWindow) {
        static CLASS: OnceLock<&'static Class> = OnceLock::new();
        let cls = CLASS.get_or_init(|| {
            let base = Class::get("RawNSPanel").expect("to_panel() registers RawNSPanel");
            let mut decl =
                ClassDecl::new("OpenPromptOverlayPanel", base).expect("class name is free");
            unsafe {
                decl.add_method(
                    sel!(canBecomeKeyWindow),
                    never as extern "C" fn(&Object, Sel) -> BOOL,
                );
                decl.add_method(
                    sel!(canBecomeMainWindow),
                    never as extern "C" fn(&Object, Sel) -> BOOL,
                );
            }
            decl.register()
        });
        let Ok(ns_window) = window.ns_window() else {
            return;
        };
        unsafe {
            object_setClass(ns_window as id, *cls as *const Class as id);
        }
    }
}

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
        attr(el, name)?
            .downcast::<CFString>()
            .map(|s| s.to_string())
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
        Some(
            arr.iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
                .join(" "),
        )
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
            for key in ["AXManualAccessibility", "AXEnhancedUserInterface"] {
                let key = CFString::new(key);
                unsafe {
                    AXUIElementSetAttributeValue(
                        app.as_CFTypeRef() as AXUIElementRef,
                        key.as_concrete_TypeRef(),
                        CFBoolean::true_value().as_CFTypeRef(),
                    );
                }
            }
        }
    }

    fn element_label(el: &CFType) -> String {
        [
            "AXDescription",
            "AXTitle",
            "AXPlaceholderValue",
            "AXRoleDescription",
            "AXIdentifier",
        ]
        .iter()
        .filter_map(|a| attr_string(el, a))
        .chain(attr_classes(el))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
    }

    fn input_from_element(el: &CFType) -> Option<(String, String)> {
        let role = attr_string(el, "AXRole").unwrap_or_default();
        // Missing AXValue until first keystroke: treat as empty, not a failed read.
        let text = attr_string(el, "AXValue").unwrap_or_default();
        let label = element_label(el);
        let role_ok = matches!(role.as_str(), "AXTextArea" | "AXTextField" | "AXComboBox");
        // Contenteditable may report a generic role but still expose AXValue.
        // An empty one still counts: that is the box after a send, and reading
        // it as "no field" kept the sent draft armed (Antigravity).
        let soft_ok = label.contains("text entry")
            || label.contains("textarea")
            || label.contains("text field")
            || label.contains("message")
            || label.contains("prosemirror")
            || label.contains("tiptap");
        if role_ok || soft_ok {
            Some((text, label))
        } else {
            None
        }
    }

    /// (text, lowercased label) of the focused text field.
    pub fn focused_input(pid: i32) -> Option<(String, String)> {
        let app = app_element(pid)?;
        let mut el = attr(&app, "AXFocusedUIElement")?;
        for _ in 0..5 {
            if let Some(hit) = input_from_element(&el) {
                return Some(hit);
            }
            el = attr(&el, "AXParent")?;
        }
        None
    }

    /// Try to replace the focused field's value via the AX API.
    ///
    /// Not for Monaco / ProseMirror / TipTap composers: SetValue lands on a
    /// hidden or inner node, reads back as set, and the chat box still shows
    /// the old prompt. Those go through select-all + paste.
    pub fn set_focused_value(pid: i32, text: &str) -> bool {
        let Some(app) = app_element(pid) else {
            return false;
        };
        let Some(focused) = attr(&app, "AXFocusedUIElement") else {
            return false;
        };
        if crate::platform::shared::skip_ax_set(&element_label(&focused)) {
            return false;
        }
        let value = CFString::new(text);
        let key = CFString::new("AXValue");
        let err = unsafe {
            AXUIElementSetAttributeValue(
                focused.as_CFTypeRef() as AXUIElementRef,
                key.as_concrete_TypeRef(),
                value.as_CFTypeRef(),
            )
        };
        err == 0 && attr_string(&focused, "AXValue").as_deref() == Some(text)
    }
}

/// Antigravity Chromium ignores AXManualAccessibility; try CDP instead.
mod cdp {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::path::PathBuf;
    use std::time::Duration;

    fn connect(port: u16) -> Option<TcpStream> {
        // Localhost answers in milliseconds. At 2 s, one stuck page target
        // held up every 200 ms watcher tick, so Enhance lagged the typing.
        let t = Duration::from_millis(300);
        let s = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), t).ok()?;
        s.set_read_timeout(Some(t)).ok()?;
        s.set_write_timeout(Some(t)).ok()?;
        Some(s)
    }

    fn devtools_port(app_support_dir: &str) -> Option<u16> {
        let p = PathBuf::from(std::env::var("HOME").ok()?)
            .join("Library/Application Support")
            .join(app_support_dir)
            .join("DevToolsActivePort");
        std::fs::read_to_string(p)
            .ok()?
            .lines()
            .next()?
            .trim()
            .parse()
            .ok()
    }

    fn ws_handshake(port: u16, path: &str) -> Option<TcpStream> {
        let mut s = connect(port)?;
        write!(
            s,
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: x3JJHMbDL1EzLkh9GBhXDw==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        )
        .ok()?;
        let mut hdr = Vec::new();
        let mut b = [0u8; 1];
        while !hdr.ends_with(b"\r\n\r\n") && hdr.len() < 4096 {
            s.read_exact(&mut b).ok()?;
            hdr.push(b[0]);
        }
        Some(s)
    }

    fn ws_send_text(s: &mut TcpStream, payload: &str) -> Option<()> {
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
        s.write_all(&frame).ok()
    }

    /// Read one unmasked server text frame (best-effort, small payloads).
    fn ws_read_text(s: &mut TcpStream) -> Option<String> {
        let mut hdr = [0u8; 2];
        s.read_exact(&mut hdr).ok()?;
        let opcode = hdr[0] & 0x0f;
        let mut len = (hdr[1] & 0x7f) as usize;
        if len == 126 {
            let mut ext = [0u8; 2];
            s.read_exact(&mut ext).ok()?;
            len = u16::from_be_bytes(ext) as usize;
        } else if len == 127 {
            return None; // too large for our use
        }
        if hdr[1] & 0x80 != 0 {
            let mut mask = [0u8; 4];
            s.read_exact(&mut mask).ok()?;
            let mut data = vec![0u8; len.min(1 << 20)];
            s.read_exact(&mut data).ok()?;
            for (i, b) in data.iter_mut().enumerate() {
                *b ^= mask[i % 4];
            }
            if opcode == 1 {
                return String::from_utf8(data).ok();
            }
            return None;
        }
        let mut data = vec![0u8; len.min(1 << 20)];
        s.read_exact(&mut data).ok()?;
        if opcode == 1 {
            String::from_utf8(data).ok()
        } else {
            None
        }
    }

    fn ws_send_once(port: u16, path: &str, payload: &str) -> Option<()> {
        let mut s = ws_handshake(port, path)?;
        ws_send_text(&mut s, payload)?;
        let _ = ws_read_text(&mut s);
        Some(())
    }

    fn page_targets(app_support_dir: &str) -> Option<(u16, Vec<String>)> {
        let port = devtools_port(app_support_dir)?;
        let mut s = connect(port)?;
        let mut list = String::new();
        write!(
            s,
            "GET /json/list HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n"
        )
        .ok()?;
        s.read_to_string(&mut list).ok()?;
        let json_start = list.find("\r\n\r\n")?;
        let targets: serde_json::Value =
            serde_json::from_str(list[json_start..].trim_start_matches(|c: char| c != '[')).ok()?;
        let paths = targets
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| t["type"] == "page")
            .filter_map(|t| {
                t["webSocketDebuggerUrl"]
                    .as_str()
                    .and_then(|u| u.find("/devtools").map(|i| u[i..].to_string()))
            })
            .collect::<Vec<_>>();
        Some((port, paths))
    }

    /// Best-effort: enable Chromium accessibility on every page target.
    pub fn enable_accessibility(app_support_dir: &str) {
        let Some((port, paths)) = page_targets(app_support_dir) else {
            return;
        };
        for ws_path in paths {
            let _ = ws_send_once(
                port,
                &ws_path,
                r#"{"id":1,"method":"Accessibility.enable"}"#,
            );
        }
    }

    /// Read the focused chat draft via CDP when AX is blind.
    pub fn focused_chat_draft(app_support_dir: &str) -> Option<(String, String)> {
        let (port, paths) = page_targets(app_support_dir)?;
        // Exclude monaco/terminal; prefer contenteditable chat composers.
        let expr = r#"(() => {
  const e = document.activeElement;
  if (!e) return null;
  if (e.closest && e.closest('.monaco-editor, .xterm, .terminal')) return null;
  const label = [
    e.getAttribute('aria-label') || '',
    e.getAttribute('placeholder') || '',
    e.getAttribute('data-placeholder') || '',
    e.className || '',
    e.getAttribute('role') || '',
  ].join(' ').toLowerCase();
  if (/monaco|minimap|terminal|codemirror/.test(label)) return null;
  // Empty is an answer too: the box after a send, which disarms the old draft.
  const text = (e.innerText || e.textContent || e.value || '').trim();
  const chat = e.isContentEditable
    || /message|chat|composer|prompt|aislash|tiptap|prosemirror|editor-content|ask|input/.test(label);
  if (!chat) return null;
  return JSON.stringify({ text, label });
})()"#;
        let payload = serde_json::json!({
            "id": 1,
            "method": "Runtime.evaluate",
            "params": { "expression": expr, "returnByValue": true }
        })
        .to_string();
        for ws_path in paths {
            let mut s = match ws_handshake(port, &ws_path) {
                Some(s) => s,
                None => continue,
            };
            if ws_send_text(&mut s, &payload).is_none() {
                continue;
            }
            // a few frames: runtime may emit events before the result
            for _ in 0..6 {
                let Some(msg) = ws_read_text(&mut s) else {
                    break;
                };
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&msg) else {
                    continue;
                };
                if v["id"] != 1 {
                    continue;
                }
                let Some(raw) = v["result"]["result"]["value"].as_str() else {
                    break;
                };
                let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw) else {
                    break;
                };
                let text = parsed["text"].as_str().unwrap_or("").to_string();
                let label = parsed["label"].as_str().unwrap_or("").to_string();
                return Some((text, label));
            }
        }
        None
    }
}

/// Chromium renderer pids of the front app. An AX connection is per process,
/// and an Electron chat box lives in a `Helper (Renderer)`, not the main pid.
///
/// One `pgrep` per call, so the watcher asks only when it re-asserts AX -
/// every five seconds - and keeps the answer for the probes in between.
fn renderer_pids(app_name: &str, main_pid: i32) -> Vec<i32> {
    // pgrep uses regex: escape parens so "Helper (Renderer)" matches literally.
    // Grok Build is Cursor renamed, and its helpers kept the old name.
    let helper = if app_name.eq_ignore_ascii_case(crate::tools::GROK_BUILD.mac_app) {
        crate::tools::CURSOR.mac_app
    } else {
        app_name
    };
    let mut patterns = vec![format!(r"{helper} Helper \(Renderer\)")];
    // ChatGPT.app (bundle com.openai.codex) names Chromium helpers
    // "Codex (Renderer)", not "ChatGPT Helper (Renderer)".
    if app_name.eq_ignore_ascii_case("ChatGPT") || app_name.eq_ignore_ascii_case("Codex") {
        patterns.push(r"Codex \(Renderer\)".into());
    }
    let mut pids = Vec::new();
    for pat in patterns {
        let Ok(out) = Command::new("pgrep").args(["-f", &pat]).output() else {
            continue;
        };
        for pid in String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| line.trim().parse::<i32>().ok())
            .filter(|pid| *pid != main_pid)
        {
            if !pids.contains(&pid) {
                pids.push(pid);
            }
        }
    }
    pids
}

/// The focused text field of the front app: its main pid first, then each
/// renderer, then - for Antigravity, whose Chromium ignores the AX switch - the
/// DevTools route.
fn focused_draft(app: FrontApp, renderers: &[i32]) -> Option<(String, String)> {
    ax::focused_input(app.pid)
        .or_else(|| renderers.iter().find_map(|pid| ax::focused_input(*pid)))
        .or_else(|| {
            // rare: CDP when DevTools actually exposes the workbench
            (app.name() == "Antigravity")
                .then(|| cdp::focused_chat_draft("Antigravity"))
                .flatten()
                .map(|(t, l)| (t, format!("message input {l}")))
        })
}

/// Track the frontmost watched app and whether its draft can be enhanced.
pub fn spawn_watcher() {
    std::thread::spawn(move || {
        // The front app's own pid: a new one is a relaunch, which needs AX
        // switched on again.
        let mut pid: i32 = 0;
        let mut renderers: Vec<i32> = Vec::new();
        let mut ax_ready = false;
        let mut tick: u32 = 0;
        loop {
            std::thread::sleep(TICK);
            tick = tick.wrapping_add(1);
            // The notch is in front while its card is open: keep the armed draft.
            let Some(app) = watched_front(appkit::frontmost_app()) else {
                continue;
            };
            if app.pid != pid {
                pid = app.pid;
                ax_ready = false;
            }
            if !crate::store::engine_on("ax") {
                disarm();
                continue;
            }
            // Re-assert Electron AX periodically; a one-shot enable often races page load.
            if !ax_ready || tick.is_multiple_of(25) {
                renderers = renderer_pids(app.name(), app.pid);
                for p in std::iter::once(app.pid).chain(renderers.iter().copied()) {
                    ax::enable_electron_ax(p);
                }
                if app.name() == "Antigravity" {
                    // best-effort only (DevTools often lists a status page)
                    cdp::enable_accessibility("Antigravity");
                }
                // warm up: first probes after ManualAccessibility often fail
                if !ax_ready {
                    for _ in 0..6 {
                        if focused_draft(app, &renderers).is_some() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
                ax_ready = true;
            }

            // No focused field (a brief AX blip, or the caret is in the code
            // editor): keep the last armed draft rather than flicker.
            if let Some((text, label)) = focused_draft(app, &renderers) {
                report_draft(app, &text, &label);
            }
        }
    });
}

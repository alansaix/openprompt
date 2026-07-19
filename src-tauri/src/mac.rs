//! macOS Enhance UI: tracks the frontmost IDE chat draft via Accessibility so
//! the tray "Enhance prompt" action can rewrite it. Prompt *capture* is owned
//! by disk.rs (transcript FSEvents) — this module no longer logs on Enter.
//! Toggled by Settings `engines.ax` (Enhance only when on).

use std::process::Command;
use std::sync::Mutex;

use crate::store::read_store;

/// (frontmost app name, prompt source tag)
const WATCHED: [(&str, &str); 3] = [
    ("Claude", "claude"),
    ("Cursor", "cursor"),
    ("Antigravity", "antigravity"),
];
/// Cursor/Antigravity: capture only from the chat/composer box, never the
/// code editor - accept the focused field only when its AX label/placeholder/
/// DOM classes match one of these. "aislash" is the DOM class of Cursor's
/// chat box. Antigravity's label varies by version ("message input", tiptap,
/// proseMirror, …). ponytail: string hints against current UIs.
const CHAT_HINTS: [&str; 16] = [
    "chat",
    "ask",
    "plan",
    "composer",
    "agent",
    "prompt",
    "aislash",
    "message input",
    "message",
    "tiptap",
    "prosemirror",
    "editor-content",
    "chatinput",
    "chat-input",
    "text entry",
    "textarea",
];
/// Reject these so Antigravity/Cursor code editors never arm Enhance.
const EDITOR_HINTS: [&str; 6] = [
    "monaco",
    "minimap",
    "terminal",
    "codemirror",
    "suggest-widget",
    "code editor",
];

/// Last prompt-box text for Enhance eligibility (not used for capture).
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
        ["AXDescription", "AXTitle", "AXPlaceholderValue", "AXRoleDescription", "AXIdentifier"]
            .iter()
            .filter_map(|a| attr_string(el, a))
            .chain(attr_classes(el))
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    }

    fn input_from_element(el: &CFType) -> Option<(String, String)> {
        let role = attr_string(el, "AXRole").unwrap_or_default();
        // rich editors sometimes omit AXValue until first keystroke - treat
        // missing as empty instead of failing the whole read
        let text = attr_string(el, "AXValue").unwrap_or_default();
        let label = element_label(el);
        let role_ok = matches!(
            role.as_str(),
            "AXTextArea" | "AXTextField" | "AXComboBox"
        );
        // Claude/Antigravity contenteditable sometimes reports a generic role
        // but still exposes AXValue / text-entry role description
        let soft_ok = !text.is_empty()
            && (label.contains("text entry")
                || label.contains("textarea")
                || label.contains("text field")
                || label.contains("message")
                || label.contains("prosemirror")
                || label.contains("tiptap"));
        if role_ok || soft_ok {
            Some((text, label))
        } else {
            None
        }
    }

    /// (text, lowercased label) of the app's focused text field, or None if
    /// focus is elsewhere. Walks AXParent a few steps - Claude/Antigravity
    /// often focus an inner node of the composer.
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

    /// Try to replace the focused field's value via the AX API. Returns true
    /// only if a read-back confirms it stuck - rich editors (ProseMirror in
    /// Claude/Cursor) accept the set call but ignore it, so the caller needs
    /// the confirmation to decide whether to fall back to paste synthesis.
    pub fn set_focused_value(pid: i32, text: &str) -> bool {
        let Some(app) = app_element(pid) else { return false };
        let Some(focused) = attr(&app, "AXFocusedUIElement") else { return false };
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
        let targets: serde_json::Value = serde_json::from_str(
            list[json_start..].trim_start_matches(|c: char| c != '['),
        )
        .ok()?;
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

    /// Read the focused chat draft via CDP when AX is blind (Antigravity).
    /// Returns (text, label) or None if focus isn't a chat composer.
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
  const text = (e.innerText || e.textContent || e.value || '').trim();
  if (!text) return null;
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
                let Some(msg) = ws_read_text(&mut s) else { break };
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
                if !text.is_empty() {
                    return Some((text, label));
                }
                break;
            }
        }
        None
    }
}

/// Prompt-enhancement: when a watched chat box holds a long-enough draft, a
/// "✨ Enhance prompt" tray item appears; clicking it rewrites the draft in
/// place via the AIPub enhance API. Reuses the same endpoint the browser
/// extension and web dashboard use, so no new backend.
pub mod enhance {
    use std::process::Command;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::Mutex;

    use super::ax;

    /// Show the tray item once a draft reaches this many chars (matches the
    /// browser extension's threshold within a couple of chars).
    pub const MIN_CHARS: usize = 15;

    /// pid of the app whose chat box held an enhanceable draft, or 0 for none.
    /// Sticky across tray-menu focus loss so the item doesn't flicker away.
    static ENHANCE_PID: AtomicI32 = AtomicI32::new(0);
    /// Snapshot of the draft at arm time - used on click because the chat box
    /// is no longer focused once the tray menu is open.
    static DRAFT: Mutex<String> = Mutex::new(String::new());
    /// Guards against a second click while an enhance request is in flight.
    static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Remember an enhanceable draft. Returns true when availability flipped
    /// (tray menu needs a rebuild).
    pub fn arm(pid: i32, draft: &str) -> bool {
        let was = ENHANCE_PID.swap(pid, Ordering::Relaxed) == 0;
        if let Ok(mut d) = DRAFT.lock() {
            *d = draft.to_string();
        }
        was
    }

    /// Drop the sticky draft. Returns true when availability flipped.
    pub fn disarm() -> bool {
        let was = ENHANCE_PID.swap(0, Ordering::Relaxed) != 0;
        if was {
            if let Ok(mut d) = DRAFT.lock() {
                d.clear();
            }
        }
        was
    }

    /// True when the tray should offer "Enhance prompt".
    pub fn available() -> bool {
        ENHANCE_PID.load(Ordering::Relaxed) != 0
    }

    /// aipub.io (apex) 302-redirects to www; -L follows it across the POST.
    /// Override with AIPUB_API_BASE for local testing.
    fn api_base() -> String {
        std::env::var("AIPUB_API_BASE").unwrap_or_else(|_| "https://www.aipub.io".into())
    }

    /// POST the draft to /api/enhance and return the rewritten text. ponytail:
    /// shell out to the system `curl` - std has no TLS and the alternative is
    /// pulling in reqwest+rustls for one request.
    fn call_api(prompt: &str) -> Result<String, String> {
        let body = serde_json::json!({
            "prompt": prompt,
            "category": "General",
            "language": "English",
            "targetWords": 100
        })
        .to_string();
        let out = Command::new("curl")
            .args([
                "-sSL",
                "--max-time",
                "45",
                "-X",
                "POST",
                &format!("{}/api/enhance", api_base()),
                "-H",
                "Content-Type: application/json",
                "-d",
                &body,
            ])
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err("Couldn't reach the enhancement service.".into());
        }
        let v: serde_json::Value =
            serde_json::from_slice(&out.stdout).map_err(|_| "Bad response from server.")?;
        if let Some(e) = v["error"].as_str() {
            return Err(e.to_string());
        }
        let enhanced = v["enhanced"].as_str().unwrap_or("").trim().to_string();
        if enhanced.is_empty() {
            return Err("The model returned an empty result.".into());
        }
        Ok(enhanced)
    }

    fn pbpaste() -> String {
        Command::new("pbpaste")
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    }

    fn pbcopy(text: &str) {
        use std::io::Write;
        if let Ok(mut child) = Command::new("pbcopy").stdin(std::process::Stdio::piped()).spawn() {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            let _ = child.wait();
        }
    }

    /// Fallback when AXValue can't be set (rich editors): select-all + paste
    /// the enhanced text, then restore the user's original clipboard. Needs
    /// the app frontmost so the synthesized keys land in it.
    fn paste_replace(pid: i32, text: &str) {
        let saved = pbpaste();
        pbcopy(text);
        // bring the target app forward so ⌘A/⌘V go to its chat box
        activate_pid(pid);
        std::thread::sleep(std::time::Duration::from_millis(150));
        key_with_cmd(0); // ⌘A  (kVK_ANSI_A = 0)
        std::thread::sleep(std::time::Duration::from_millis(40));
        key_with_cmd(9); // ⌘V  (kVK_ANSI_V = 9)
        std::thread::sleep(std::time::Duration::from_millis(120));
        // restore the clipboard once the paste has been consumed
        pbcopy(&saved);
    }

    /// Enhance the sticky draft and write it back. Runs on its own thread
    /// (network + key synthesis must never block the main/UI thread). Reports
    /// progress by mutating the tray title through `refresh`.
    pub fn run(handle: tauri::AppHandle) {
        if BUSY.swap(true, Ordering::AcqRel) {
            return; // already enhancing
        }
        std::thread::spawn(move || {
            // use the sticky snapshot - focused_input is empty while the tray
            // menu holds focus
            let pid = ENHANCE_PID.load(Ordering::Relaxed);
            let draft = DRAFT.lock().ok().map(|d| d.clone()).unwrap_or_default();
            let result = if pid == 0 || draft.len() < MIN_CHARS {
                Err("The draft is no longer available.".to_string())
            } else {
                call_api(&draft)
            };

            match result {
                Ok(enhanced) => {
                    // bring the IDE forward first; AX set usually fails on
                    // ProseMirror, paste_replace is the reliable path
                    activate_pid(pid);
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    if !ax::set_focused_value(pid, &enhanced) {
                        paste_replace(pid, &enhanced);
                    }
                    if disarm() {
                        crate::tray::refresh(&handle);
                    }
                    crate::tray::flash(&handle, "Enhanced");
                }
                Err(e) => {
                    super::log_enhance_err(&e);
                    crate::tray::flash(&handle, "Enhance failed");
                }
            }
            BUSY.store(false, Ordering::Release);
        });
    }

    // --- key synthesis (⌘-modified single keystroke) ---

    use std::ffi::c_void;
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn CGEventCreateKeyboardEvent(source: *const c_void, keycode: u16, keydown: bool)
            -> *mut c_void;
        fn CGEventSetFlags(event: *mut c_void, flags: u64);
        fn CGEventPost(tap: u32, event: *mut c_void);
        fn CFRelease(cf: *const c_void);
    }
    const CMD_FLAG: u64 = 1 << 20; // kCGEventFlagMaskCommand

    fn key_with_cmd(keycode: u16) {
        unsafe {
            for down in [true, false] {
                let ev = CGEventCreateKeyboardEvent(std::ptr::null(), keycode, down);
                if ev.is_null() {
                    continue;
                }
                CGEventSetFlags(ev, CMD_FLAG);
                CGEventPost(0, ev); // kCGHIDEventTap
                CFRelease(ev);
            }
        }
    }

    fn activate_pid(pid: i32) {
        // AppleScript is the reliable "bring this pid to front" without extra
        // frameworks; the app must be frontmost for ⌘V to reach its input.
        let _ = Command::new("osascript")
            .args([
                "-e",
                &format!("tell application \"System Events\" to set frontmost of (first process whose unix id is {pid}) to true"),
            ])
            .status();
    }
}

/// One line into ~/.aipub-agent/mcp.log so enhance failures are diagnosable.
fn log_line(msg: &str) {
    use std::io::Write;
    let p = crate::store::store_path().with_file_name("mcp.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{} {msg}", crate::store::now_ms());
    }
}

fn log_enhance_err(msg: &str) {
    log_line(&format!("enhance error: {msg}"));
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
    // -a: BSD pgrep excludes its own ancestors by default - when the app is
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

/// Probe Helper (Renderer) when the main app pid has no focused input.
/// Cursor has many Plugin/GPU helpers — only touch Renderer pids so Enter
/// capture stays fast enough that macOS won't disable the event tap.
fn focused_input_helpers(app_name: &str, main_pid: i32) -> Option<(String, String)> {
    for pid in renderer_pids(app_name, main_pid) {
        ax::enable_electron_ax(pid);
        if let Some(hit) = ax::focused_input(pid) {
            return Some(hit);
        }
    }
    None
}

fn renderer_pids(app_name: &str, main_pid: i32) -> Vec<i32> {
    // pgrep uses regex: escape parens so "Helper (Renderer)" matches literally
    let out = Command::new("pgrep")
        .args(["-f", &format!(r"{app_name} Helper \(Renderer\)")])
        .output()
        .ok();
    let Some(out) = out else { return Vec::new() };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.trim().parse::<i32>().ok())
        .filter(|pid| *pid != main_pid)
        .collect()
}

fn enable_helper_ax(app_name: &str, main_pid: i32) {
    for pid in renderer_pids(app_name, main_pid) {
        ax::enable_electron_ax(pid);
    }
}

/// Tracks frontmost watched app + Enhance eligibility. Prompt capture is in
/// disk.rs — this loop only feeds the tray Enhance action.
pub fn spawn_watcher(handle: tauri::AppHandle) {
    // Rebuild the tray only when Enhance appears/disappears - never on every
    // 200ms poll, and never when the tray itself steals focus (that flicker
    // made the item unclickable).
    fn refresh_if(changed: bool, handle: &tauri::AppHandle) {
        if changed {
            crate::tray::refresh(handle);
        }
    }
    std::thread::spawn(move || {
        let mut front: usize = 0;
        let mut pid: Option<i32> = None;
        let mut ax_ready = false;
        let mut tick: u32 = 0;
        let mut miss_streak: u8 = 0;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(200));
            tick = tick.wrapping_add(1);
            let name = frontmost_app_name();
            let new_front = WATCHED
                .iter()
                .position(|(n, _)| Some(*n) == name.as_deref())
                .map_or(0, |i| i + 1);
            if new_front != front {
                front = new_front;
                pid = None;
                ax_ready = false;
                miss_streak = 0;
                if let Ok(mut t) = LAST_TEXT.lock() {
                    t.clear();
                }
            }
            // tray/menu is frontmost - keep sticky Enhance so the item stays
            // clickable; do not disarm or refresh here
            if front == 0 {
                continue;
            }
            let app_name = WATCHED[front - 1].0;
            if pid.is_none() {
                pid = pid_of(app_name);
                ax_ready = false;
                miss_streak = 0;
            }
            let Some(p) = pid else {
                continue;
            };
            // re-assert Electron AX periodically - a one-shot enable often
            // races the page load and stays blind. Chat focus is in
            // Helper (Renderer) for all three apps; warm those pids too.
            if !ax_ready || tick % 25 == 0 {
                ax::enable_electron_ax(p);
                enable_helper_ax(app_name, p);
                if app_name == "Antigravity" {
                    // best-effort only (DevTools often lists a status page)
                    cdp::enable_accessibility("Antigravity");
                }
                // warm up: first probes after ManualAccessibility often fail
                if !ax_ready {
                    for _ in 0..6 {
                        let hit = ax::focused_input(p)
                            .or_else(|| focused_input_helpers(app_name, p));
                        if hit.is_some() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
                ax_ready = true;
            }

            // Claude = chat-only app. Cursor/Antigravity = chat-hint filter.
            let is_prompt_box = |label: &str| -> bool {
                if EDITOR_HINTS.iter().any(|k| label.contains(k)) {
                    return false;
                }
                app_name == "Claude" || CHAT_HINTS.iter().any(|k| label.contains(k))
            };

            let draft = ax::focused_input(p)
                .or_else(|| focused_input_helpers(app_name, p))
                .or_else(|| {
                    // rare: CDP when DevTools actually exposes the workbench
                    if app_name == "Antigravity" {
                        cdp::focused_chat_draft("Antigravity")
                            .map(|(t, l)| (t, format!("message input {l}")))
                    } else {
                        None
                    }
                });

            match draft {
                Some((text, label)) => {
                    miss_streak = 0;
                    let text = if is_prompt_box(&label) {
                        text.trim()
                    } else {
                        ""
                    };
                    if let Ok(mut t) = LAST_TEXT.lock() {
                        if *t != text {
                            *t = text.to_string();
                        }
                    }
                    // offer enhancement once the draft is long enough (skip
                    // "/" command-palette drafts, same as the Enter tap). Gated
                    // on the AX engine toggle so turning it off stops all AX UI.
                    let ax_on =
                        read_store()["settings"]["engines"]["ax"].as_bool() != Some(false);
                    let eligible =
                        ax_on && text.len() >= enhance::MIN_CHARS && !text.starts_with('/');
                    if eligible {
                        // arm updates the draft snapshot; refresh only on first show
                        refresh_if(enhance::arm(p, text), &handle);
                    } else {
                        // positively in a short/non-prompt field → hide Enhance
                        refresh_if(enhance::disarm(), &handle);
                    }
                }
                None => {
                    miss_streak = miss_streak.saturating_add(1);
                    // keep the last known draft through brief AX blips so the
                    // first Enter after startup/focus still has text to save
                    if miss_streak >= 3 {
                        if let Ok(mut t) = LAST_TEXT.lock() {
                            t.clear();
                        }
                    }
                    if pid_of(app_name) != Some(p) {
                        pid = None; // app restarted
                    }
                }
            }
        }
    });
}

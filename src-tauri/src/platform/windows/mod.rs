//! Windows Enhance: UI Automation draft tracking + tray rewrite (`engines.ax`).
//!
//! The Windows half of `platform::macos`, section for section: `uia` stands in
//! for its `ax`, `foreground_app` for its `lsappinfo`/`pgrep` pair, and
//! `spawn_watcher` keeps the same shape so the two behave alike.
//!
//! Two things macOS needs have no counterpart here. It probes each
//! `Helper (Renderer)` pid separately because an AX connection is per-process;
//! the UI Automation tree spans processes, so the focused element already comes
//! back from whichever renderer owns it. And its CDP fallback existed because
//! Antigravity ignores `AXManualAccessibility` - the Windows trigger
//! (`WM_GETOBJECT`) is the same for every Chromium build, so there is nothing
//! left for DevTools to rescue.

use crate::enhance;
use crate::platform::shared::{is_prompt_box, match_watched, WATCHED};
use crate::store::read_store;

/// How far up the ancestors to look for the text element, as macOS walks
/// `AXParent`: the focused node is often an inner span of the real input.
const PARENT_WALK: usize = 5;

/// Contenteditable chat boxes report a generic control type but still carry
/// text. Mirrors the macOS `soft_ok` list.
const SOFT_HINTS: [&str; 6] = [
    "text entry",
    "textarea",
    "text field",
    "message",
    "prosemirror",
    "tiptap",
];

pub mod uia {
    use uiautomation::controls::ControlType;
    use uiautomation::patterns::{UITextPattern, UIValuePattern};
    use uiautomation::{UIAutomation, UIElement, UITreeWalker};

    use super::{PARENT_WALK, SOFT_HINTS};

    /// Everything macOS reads off an element as one lowercased blob:
    /// name and automation id are its `AXTitle`/`AXIdentifier`, and the class
    /// name is where Chromium puts what macOS exposes as `AXDOMClassList`.
    fn element_label(el: &UIElement) -> String {
        let mut label = String::new();
        for part in [
            el.get_name().ok(),
            el.get_automation_id().ok(),
            el.get_classname().ok(),
            el.get_localized_control_type().ok(),
            el.get_control_type().ok().map(|ct| format!("{ct:?}")),
        ]
        .into_iter()
        .flatten()
        {
            if !part.is_empty() {
                label.push_str(&part);
                label.push(' ');
            }
        }
        label.to_lowercase()
    }

    /// The element's text, however this control chooses to expose it.
    ///
    /// ValuePattern covers plain edits. Chromium contenteditables - every chat
    /// box we care about - implement TextPattern instead and return nothing at
    /// all for the value, which is what made a focused Claude prompt read as an
    /// empty field.
    fn element_text(el: &UIElement) -> String {
        if let Ok(value) = el.get_pattern::<UIValuePattern>() {
            let text = value.get_value().unwrap_or_default();
            if !text.is_empty() {
                return text;
            }
        }
        if let Ok(text_pattern) = el.get_pattern::<UITextPattern>() {
            if let Ok(range) = text_pattern.get_document_range() {
                // -1: the whole range, not a prefix.
                let text = range.get_text(-1).unwrap_or_default();
                if !text.is_empty() {
                    return text;
                }
            }
        }
        String::new()
    }

    /// (text, lowercased label) if this element is a text input. The macOS
    /// `input_from_element`, with UIA control types for its AX roles.
    fn input_from_element(el: &UIElement) -> Option<(String, String)> {
        let text = element_text(el);
        let label = element_label(el);
        let role_ok = matches!(
            el.get_control_type().ok(),
            Some(ControlType::Edit) | Some(ControlType::Document) | Some(ControlType::Text)
        );
        let soft_ok = !text.is_empty() && SOFT_HINTS.iter().any(|k| label.contains(k));
        (role_ok || soft_ok).then_some((text, label))
    }

    /// (text, lowercased label) of the focused text field.
    ///
    /// No pid comes back with it on purpose. The focused element belongs to
    /// whichever renderer process owns that part of the window, and the write
    /// back has to raise the app's main window - so the watcher arms with the
    /// foreground pid, the same one macOS gets from `pid_of`.
    pub fn focused_input(
        automation: &UIAutomation,
        walker: &UITreeWalker,
    ) -> Option<(String, String)> {
        let mut el = automation.get_focused_element().ok()?;
        for _ in 0..PARENT_WALK {
            if let Some(hit) = input_from_element(&el) {
                return Some(hit);
            }
            el = walker.get_parent(&el).ok()?;
        }
        None
    }

    /// Try to replace the focused field's value through UI Automation.
    pub fn set_focused_value(text: &str) -> bool {
        let Ok(automation) = UIAutomation::new() else {
            return false;
        };
        let Ok(el) = automation.get_focused_element() else {
            return false;
        };
        let Ok(value) = el.get_pattern::<UIValuePattern>() else {
            return false;
        };
        if value.set_value(text).is_err() {
            return false;
        }
        // Read it back like the macOS side does: a contenteditable accepts
        // SetValue and quietly keeps its old text, and reporting that as a
        // success would skip the paste fallback that actually works.
        value.get_value().is_ok_and(|v| v == text)
    }
}

/// Try to set the focused element's value via UI Automation.
pub fn set_focused_value(text: &str) -> bool {
    uia::set_focused_value(text)
}

// -- who is in front ----------------------------------------------------------

/// (pid, process name) of the foreground window - `lsappinfo front` and
/// `pgrep`, in one call and without spawning anything.
fn foreground_app() -> Option<(i32, String)> {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    let mut pid = 0u32;
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return None;
    }
    Some((pid as i32, process_name(pid)?))
}

/// The executable's base name, so `...\Claude.exe` matches `WATCHED`.
fn process_name(pid: u32) -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, MAX_PATH};
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    unsafe {
        // LIMITED_INFORMATION rather than QUERY_INFORMATION: the watched IDEs
        // run at the same integrity level as us, but this is the right that
        // survives them being elevated.
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; MAX_PATH as usize];
        let mut len = buf.len() as u32;
        let read = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(handle);
        read.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        Some(
            std::path::Path::new(&path)
                .file_stem()?
                .to_string_lossy()
                .into_owned(),
        )
    }
}

/// Wake up an Electron app's accessibility tree.
///
/// The counterpart to macOS `AXManualAccessibility`: Chromium builds no
/// accessibility tree until a client asks for one, and answers a first probe
/// with an empty document while it does. Asking costs nothing once the tree is
/// up, so the watcher re-asserts it the way the macOS side does.
fn enable_electron_ax() {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::Accessibility::UiaRootObjectId;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_GETOBJECT,
    };

    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return;
        }
        // Timeout, and ABORTIFHUNG: this runs on the watcher thread, and a busy
        // renderer must not be able to stall the poll loop.
        let _ = SendMessageTimeoutW(
            hwnd,
            WM_GETOBJECT,
            WPARAM(0),
            LPARAM(UiaRootObjectId as isize),
            SMTO_ABORTIFHUNG,
            200,
            None,
        );
    }
}

// -- the watcher --------------------------------------------------------------

/// Track the frontmost watched app and Enhance eligibility for the tray.
pub fn spawn_watcher(handle: tauri::AppHandle) {
    // Rebuild the tray only when Enhance appears or disappears.
    fn refresh_if(changed: bool, handle: &tauri::AppHandle) {
        if changed {
            crate::tray::refresh(handle);
        }
    }
    std::thread::spawn(move || {
        // Built once and kept: these are COM objects bound to this thread's
        // apartment, and rebuilding them every 200ms was most of the cost.
        let Ok(automation) = uiautomation::UIAutomation::new() else {
            log_line("enhance windows: UI Automation is unavailable");
            return;
        };
        let Ok(walker) = automation.get_control_view_walker() else {
            log_line("enhance windows: no UI Automation tree walker");
            return;
        };

        let mut front: usize = 0;
        let mut pid: Option<i32> = None;
        let mut ax_ready = false;
        let mut tick: u32 = 0;
        let mut miss_streak: u8 = 0;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(200));
            tick = tick.wrapping_add(1);

            let foreground = foreground_app();
            let new_front = foreground
                .as_ref()
                .and_then(|(_, name)| match_watched(name))
                .and_then(|matched| WATCHED.iter().position(|(n, _)| *n == matched))
                .map_or(0, |i| i + 1);
            if new_front != front {
                front = new_front;
                pid = None;
                ax_ready = false;
                miss_streak = 0;
            }
            // Our own tray is frontmost: keep Enhance armed so the item stays
            // clickable. Disarming here is what made the menu item vanish
            // between opening the menu and reaching it.
            if front == 0 {
                continue;
            }
            let app_name = WATCHED[front - 1].0;
            // The app's own pid, not the focused element's: an Electron chat box
            // lives in a renderer process, and that process has no window for
            // `apply_enhanced` to bring forward.
            pid = pid.or(foreground.map(|(p, _)| p));
            let Some(p) = pid else {
                continue;
            };

            let ax_on = read_store()["settings"]["engines"]["ax"].as_bool() != Some(false);
            if !ax_on {
                refresh_if(enhance::disarm(), &handle);
                continue;
            }

            // Re-assert accessibility periodically; a one-shot enable races the
            // renderer's page load exactly as it does on macOS.
            if !ax_ready || tick.is_multiple_of(25) {
                enable_electron_ax();
                // Warm up: the first probes after enabling usually come back empty.
                if !ax_ready {
                    for _ in 0..6 {
                        if uia::focused_input(&automation, &walker).is_some() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
                ax_ready = true;
            }

            match uia::focused_input(&automation, &walker) {
                Some((text, label)) => {
                    miss_streak = 0;
                    let text = if is_prompt_box(app_name, &label) {
                        text.trim()
                    } else {
                        ""
                    };
                    // Arm Enhance once the draft is long enough; skip "/" palettes.
                    let eligible = text.len() >= enhance::MIN_CHARS && !text.starts_with('/');
                    if eligible {
                        refresh_if(enhance::arm(p, WATCHED[front - 1].1, text), &handle);
                    } else {
                        refresh_if(enhance::disarm(), &handle);
                    }
                }
                None => {
                    // Keep the last draft through brief focus blips, as macOS does.
                    miss_streak = miss_streak.saturating_add(1);
                    if miss_streak == 20 {
                        log_line(&format!(
                            "enhance windows: {app_name} is frontmost but exposes no focused text"
                        ));
                    }
                }
            }
        }
    });
}

/// One line in the app log, for the case that leaves no other trace: the
/// watcher running against an app whose accessibility tree never came up.
fn log_line(message: &str) {
    let path = crate::paths::app_data_dir().join("openprompt.log");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        use std::io::Write;
        let _ = writeln!(file, "{} {message}", crate::store::now_ms());
    }
}

// -- bringing the app forward -------------------------------------------------

/// Raise the app's main window, the counterpart to the macOS `osascript`
/// activate in `platform::activate_pid`.
///
/// This used to be a PowerShell one-liner, but it carried an `Add-Type`, so
/// every Enhance write-back paid for a C# compile - seconds, right at the point
/// where the user is watching for their text to change. `EnumWindows` asks the
/// same question of the same API without leaving the process.
pub fn activate_pid(pid: i32) {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow,
        ShowWindow, SW_RESTORE,
    };

    struct Search {
        pid: u32,
        found: HWND,
    }

    /// `EnumWindows` walks top-level windows in Z-order, so the first visible
    /// one owned by the process is the window `MainWindowHandle` would name.
    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let search = &mut *(lparam.0 as *mut Search);
        let mut owner = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
        if owner == search.pid && IsWindowVisible(hwnd).as_bool() {
            search.found = hwnd;
            return BOOL(0); // stop enumerating
        }
        BOOL(1)
    }

    let mut search = Search {
        pid: pid as u32,
        found: HWND(std::ptr::null_mut()),
    };
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&mut search as *mut Search as isize));
        if search.found.0.is_null() {
            return;
        }
        // Only un-minimize when it is actually minimized: SW_RESTORE on a
        // maximized window un-maximizes it, which is not what "come forward" means.
        if IsIconic(search.found).as_bool() {
            let _ = ShowWindow(search.found, SW_RESTORE);
        }
        let _ = SetForegroundWindow(search.found);
    }
}

/// Give the main window exact-size icons instead of one stretched bitmap.
///
/// Tauri builds `default_window_icon` from a single entry of `icon.ico` -
/// `entries()[0]`, whatever size that happens to be - and Windows then scales
/// that one bitmap into the title bar (16px) and the alt-tab/taskbar slot
/// (32px), which is exactly what makes a small icon look soft. The .ico we
/// ship already holds both sizes drawn for their own pixel grid, so load each
/// from the executable's icon group (resource 32512, set by tauri-build) at
/// the size the shell asks for and hand them over directly.
pub fn apply_window_icons(window: &tauri::WebviewWindow) {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, LoadImageW, SendMessageW, ICON_BIG, ICON_SMALL, IMAGE_ICON,
        LR_DEFAULTCOLOR, SM_CXICON, SM_CXSMICON, WM_SETICON,
    };

    let Ok(hwnd) = window.hwnd() else { return };
    unsafe {
        let Ok(instance) = GetModuleHandleW(PCWSTR::null()) else {
            return;
        };
        // 32512 is IDI_APPLICATION - the id tauri-build embeds the .ico under.
        let id = PCWSTR(32512 as *const u16);
        for (slot, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            let px = GetSystemMetrics(metric);
            // LoadImageW picks the closest entry in the group for the size
            // asked for, so an exact match is used as-is.
            let Ok(icon) =
                LoadImageW(Some(instance.into()), id, IMAGE_ICON, px, px, LR_DEFAULTCOLOR)
            else {
                continue;
            };
            // The window does not own these; they live for the process, and
            // the icon group is freed with the module.
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(slot as usize)),
                Some(LPARAM(icon.0 as isize)),
            );
        }
    }
}

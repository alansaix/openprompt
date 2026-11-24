//! Windows Enhance: UI Automation draft tracking and write-back (`engines.ax`).
//!
//! The Windows half of `platform::macos`, section for section: `uia` stands in
//! for its `ax`, `foreground_app` for its `appkit::frontmost_app`, and
//! `spawn_watcher` keeps the same shape so the two behave alike.
//!
//! Two things macOS needs have no counterpart here. It probes each
//! `Helper (Renderer)` pid separately because an AX connection is per-process;
//! the UI Automation tree spans processes, so the focused element already comes
//! back from whichever renderer owns it. And its CDP fallback existed because
//! Antigravity ignores `AXManualAccessibility` - the Windows trigger
//! (`WM_GETOBJECT`) is the same for every Chromium build, so there is nothing
//! left for DevTools to rescue.

use crate::paths::log_line;
use crate::platform::shared::{disarm, report_draft, watched_front, TICK};
use crate::platform::vscode;

#[link(name = "uxtheme")]
extern "system" {
    fn SetWindowThemeAttribute(
        hwnd: windows::Win32::Foundation::HWND,
        attribute: i32,
        data: *const core::ffi::c_void,
        size: u32,
    ) -> i32;
}

/// The window's `HWND`, as our `windows` release spells it.
///
/// `WebviewWindow::hwnd` returns the type from whichever `windows` release tao
/// builds against, and that moves on its own schedule: tauri 2.12 went to 0.62
/// while uiautomation keeps this crate on 0.61. Both are a newtype over the
/// same raw handle, so rewrap the pointer instead of tying the two together.
fn hwnd_of(window: &tauri::WebviewWindow) -> Option<windows::Win32::Foundation::HWND> {
    window
        .hwnd()
        .ok()
        .map(|h| windows::Win32::Foundation::HWND(h.0))
}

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
    /// Walks ancestors the way `focused_input` does: Chromium focuses an inner
    /// span that has no ValuePattern, and reporting that as failure used to
    /// skip a write that the real edit control would have taken.
    ///
    /// Not for Monaco boxes, for the reason `macos::ax::set_focused_value`
    /// gives: SetValue fills their hidden textarea, not the editor.
    pub fn set_focused_value(text: &str) -> bool {
        let Ok(automation) = UIAutomation::new() else {
            return false;
        };
        let Ok(walker) = automation.get_control_view_walker() else {
            return false;
        };
        let Ok(mut el) = automation.get_focused_element() else {
            return false;
        };
        let label = element_label(&el);
        if crate::platform::shared::skip_ax_set(&label) {
            return false;
        }
        for _ in 0..PARENT_WALK {
            if let Ok(value) = el.get_pattern::<UIValuePattern>() {
                if value.set_value(text).is_ok() && value.get_value().is_ok_and(|v| v == text) {
                    return true;
                }
            }
            match walker.get_parent(&el) {
                Ok(parent) => el = parent,
                Err(_) => break,
            }
        }
        false
    }
}

/// Try to set the focused element's value via UI Automation.
pub fn set_focused_value(text: &str) -> bool {
    uia::set_focused_value(text)
}

// -- who is in front ----------------------------------------------------------

/// (pid, process name) of the foreground window, without spawning anything.
pub fn foreground_app() -> Option<(i32, String)> {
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

/// Track the frontmost watched app and whether its draft can be enhanced.
pub fn spawn_watcher() {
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

        // The app's own pid, not the focused element's: an Electron chat box
        // lives in a renderer process, and that process has no window for
        // `apply_enhanced` to bring forward. A new pid is a relaunch.
        let mut pid: i32 = 0;
        let mut ax_ready = false;
        let mut tick: u32 = 0;
        let mut miss_streak: u8 = 0;
        loop {
            std::thread::sleep(TICK);
            tick = tick.wrapping_add(1);

            // OpenPrompt itself is frontmost: keep the armed draft. Disarming
            // here cleared it between opening the notch and using it.
            let Some(app) = watched_front(foreground_app()) else {
                continue;
            };
            if app.pid != pid {
                pid = app.pid;
                ax_ready = false;
                miss_streak = 0;
            }
            if !crate::store::engine_on("ax") {
                disarm();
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
                // VS Code with screen reader optimized mode off: what reads
                // as the text is its "not accessible" notice, not a draft.
                Some((_, label))
                    if app.source() == "vscode" && label.contains(vscode::INACCESSIBLE) =>
                {
                    miss_streak = 0;
                    if vscode::note_blocked() {
                        let said = match vscode::enable() {
                            Ok(true) => {
                                "turned on its screen reader optimized mode, as a Mac does".into()
                            }
                            Ok(false) => {
                                "turned on screen reader optimized mode; a build still has it off"
                                    .into()
                            }
                            Err(e) => {
                                format!("could not turn on screen reader optimized mode: {e}")
                            }
                        };
                        log_line(&format!(
                            "enhance windows: VS Code hid its chat box; {said}"
                        ));
                    }
                    report_draft(app, "", &label);
                }
                Some((text, label)) => {
                    miss_streak = 0;
                    if app.source() == "vscode" {
                        vscode::note_readable();
                    }
                    report_draft(app, &text, &label);
                }
                None => {
                    // Keep the last draft through brief focus blips, as macOS does.
                    miss_streak = miss_streak.saturating_add(1);
                    if miss_streak == 20 {
                        log_line(&format!(
                            "enhance windows: {} is frontmost but exposes no focused text",
                            app.name()
                        ));
                    }
                }
            }
        }
    });
}

// -- bringing the app forward -------------------------------------------------

/// Raise the app's main window, the counterpart to the macOS
/// `appkit::activate` in `platform::activate_pid`.
///
/// This used to be a PowerShell one-liner, but it carried an `Add-Type`, so
/// every Enhance write-back paid for a C# compile - seconds, right at the point
/// where the user is watching for their text to change. `EnumWindows` asks the
/// same question of the same API without leaving the process.
pub fn activate_pid(pid: i32) {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        SetForegroundWindow, ShowWindow, SW_RESTORE,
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
        if SetForegroundWindow(search.found).as_bool() {
            return;
        }
        // Refused: only the foreground thread may hand the foreground over,
        // and the notch never takes focus, so that is not us. Attaching our
        // input queue to that thread
        // makes us count as it for one more try; `wait_front` judges the result.
        let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let me = GetCurrentThreadId();
        if fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool() {
            let _ = SetForegroundWindow(search.found);
            let _ = AttachThreadInput(me, fg_thread, false);
        }
    }
}

// -- the notch overlay --------------------------------------------------------

/// Hide the notch the moment it exists.
///
/// WebView2 shows a window while it is being created, before Tauri's
/// `visible(false)` applies, so Windows flashes a white screen and only then
/// the pill. A layered alpha of 0 keeps that frame invisible. [`reveal_notch`]
/// raises it once the page has painted and the window is on the edge.
pub fn conceal_notch(window: &tauri::WebviewWindow) {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetLayeredWindowAttributes, SetWindowLongPtrW, ShowWindow, GWL_EXSTYLE,
        LWA_ALPHA, SW_HIDE, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    let Some(hwnd) = hwnd_of(window) else { return };
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(
            hwnd,
            GWL_EXSTYLE,
            ex | WS_EX_LAYERED.0 as isize
                | WS_EX_NOACTIVATE.0 as isize
                | WS_EX_TOOLWINDOW.0 as isize,
        );
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
    }
}

/// Make the notch window visible again. Call after it has been moved onto the
/// edge, so the first frame the user sees is the pill.
pub fn reveal_notch(window: &tauri::WebviewWindow) {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetLayeredWindowAttributes, SetWindowLongPtrW, GWL_EXSTYLE, LWA_ALPHA,
        WS_EX_LAYERED,
    };

    let Some(hwnd) = hwnd_of(window) else { return };
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_LAYERED.0 as isize);
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), u8::MAX, LWA_ALPHA);
    }
}

/// Let clicks through the notch window, or take them back, without the window
/// going invisible.
///
/// Win32 only skips a window in hit testing - its webview child included -
/// when it is both `WS_EX_TRANSPARENT` and `WS_EX_LAYERED`, so tao's
/// `set_ignore_cursor_events` sets the pair. What it never does is give the
/// layer any attributes, and a layered window without them composites nothing:
/// on Windows the notch was on screen, the right size, on the right edge, and
/// completely invisible, while the same code drew a pill on macOS. A constant
/// alpha of 255 is what the layer needs; the see-through parts still come from
/// the DWM blur region tao installs for `transparent: true`.
///
/// The extended style is read and written here rather than through tao,
/// because tao rewrites the whole thing from its own cached flags whenever it
/// touches the window - showing it again after "Hide notch", say - and that
/// drops both bits. The pointer watcher calls this every tick, so it grows
/// them back within one tick and the attributes are re-applied with them.
pub fn set_click_through(window: &tauri::WebviewWindow, ignore: bool) {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetLayeredWindowAttributes, GetWindowLongPtrW, SetLayeredWindowAttributes,
        SetWindowLongPtrW, GWL_EXSTYLE, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, WS_EX_LAYERED,
        WS_EX_TRANSPARENT,
    };

    let Some(hwnd) = hwnd_of(window) else { return };
    let (layered, transparent) = (WS_EX_LAYERED.0 as isize, WS_EX_TRANSPARENT.0 as isize);
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        // Layered for its whole life: the flicker of turning it off and on
        // again would cost the attributes below every time.
        let next = if ignore {
            ex | layered | transparent
        } else {
            (ex | layered) & !transparent
        };
        if next != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
        }
        // Only when they are missing: re-setting the same attributes asks for
        // a repaint, and this runs on every tick of the watcher.
        let mut alpha = 0u8;
        let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
        let set = GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags))
            .is_ok()
            && flags.0 & LWA_ALPHA.0 != 0
            && alpha == u8::MAX;
        if !set {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), u8::MAX, LWA_ALPHA);
        }
    }
}

/// Take the logo out of the main window's title bar, keeping it on the taskbar.
///
/// Beside the title it only ever rendered at 16px, too small to make out, and
/// the title already says OpenPrompt. Clearing the icon once is not enough:
/// the webview sets it again as the page loads, and Windows 11 then draws the
/// executable's icon in the hole. Refuse later sets, tell the frame not to
/// draw one, and drop the class icon so nothing is left to fall back on.
pub fn hide_title_bar_icon(window: &tauri::WebviewWindow) {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass, SUBCLASSPROC};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SendMessageW, SetClassLongPtrW, SetWindowLongPtrW, SetWindowPos,
        GCLP_HICON, GCLP_HICONSM, GWL_EXSTYLE, ICON_BIG, ICON_SMALL, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WM_GETICON, WM_SETICON,
        WS_EX_DLGMODALFRAME,
    };

    unsafe extern "system" fn reject_icon(
        hwnd: windows::Win32::Foundation::HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> windows::Win32::Foundation::LRESULT {
        // A later `WM_SETICON` is what puts the logo back next to the title.
        if msg == WM_SETICON || msg == WM_GETICON {
            return windows::Win32::Foundation::LRESULT(0);
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }

    let Some(hwnd) = hwnd_of(window) else { return };
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_DLGMODALFRAME.0 as isize);
        for slot in [ICON_SMALL, ICON_BIG] {
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(slot as usize)),
                Some(LPARAM(0)),
            );
        }
        SetClassLongPtrW(hwnd, GCLP_HICON, 0);
        SetClassLongPtrW(hwnd, GCLP_HICONSM, 0);
        // WTA_NONCLIENT = 1, WTNCA_NODRAWICON = 2. dwFlags and dwMask.
        let nodraw: [u32; 2] = [2, 2];
        let _ = SetWindowThemeAttribute(
            hwnd,
            1,
            nodraw.as_ptr().cast(),
            std::mem::size_of_val(&nodraw) as u32,
        );
        static SUBCLASS: std::sync::Once = std::sync::Once::new();
        SUBCLASS.call_once(|| {
            let proc: SUBCLASSPROC = Some(reject_icon);
            let _ = SetWindowSubclass(hwnd, proc, 1, 0);
        });
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

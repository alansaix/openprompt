//! OS-specific Enhance helpers (macOS AX, Windows UIA, Linux AT-SPI).

mod paste;
pub mod shared;
pub mod vscode;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "windows")]
pub mod windows;

/// Start the Enhance draft watcher for this OS.
pub fn spawn_helpers(handle: tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    macos::spawn_watcher(handle);
    #[cfg(target_os = "windows")]
    self::windows::spawn_watcher(handle);
    #[cfg(target_os = "linux")]
    linux::spawn_watcher(handle);
}

/// How long to give the IDE to come forward before writing into it.
const ACTIVATE_WAIT: std::time::Duration = std::time::Duration::from_millis(600);
/// Once it is in front, time for its window to become key and refocus the box.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(120);

/// Bring the IDE forward and replace the chat draft with `text`.
///
/// `false` when the IDE would not come forward. The text is then left on the
/// clipboard rather than typed: ⌘A/⌘V go to whatever is in front, and with the
/// IDE not there that was a browser or a chat window, while the tray still
/// said "Enhanced".
pub fn apply_enhanced(pid: i32, text: &str, source: &str) -> bool {
    if !bring_forward(pid) {
        paste::copy_text(text);
        return false;
    }
    std::thread::sleep(SETTLE);
    // Codex Desktop's composer reports AX/UIA SetValue as set while the typed
    // prompt stays on screen. Select-all + paste is what actually replaces it.
    if !shared::paste_writeback(source) {
        #[cfg(target_os = "macos")]
        if macos::ax::set_focused_value(pid, text) {
            return true;
        }
        #[cfg(target_os = "windows")]
        if self::windows::set_focused_value(text) {
            return true;
        }
    }
    paste::paste_replace(text);
    true
}

/// Activate `pid` and wait for it to own the front window.
fn bring_forward(pid: i32) -> bool {
    activate_pid(pid);
    if wait_front(pid) {
        return true;
    }
    #[cfg(target_os = "macos")]
    {
        // Since macOS 14 an app may only hand activation over when it is the
        // active one itself. Enhance fired from the notch while a third app
        // was in front is the case that is not; System Events still can.
        macos::appkit::activate_via_system_events(pid);
        wait_front(pid)
    }
    #[cfg(not(target_os = "macos"))]
    false
}

fn activate_pid(pid: i32) {
    #[cfg(target_os = "macos")]
    macos::appkit::activate(pid);
    #[cfg(target_os = "windows")]
    self::windows::activate_pid(pid);
    #[cfg(target_os = "linux")]
    {
        // best-effort: xdotool / wmctrl if present
        let _ = std::process::Command::new("xdotool")
            .args(["search", "--pid", &pid.to_string(), "windowactivate"])
            .status();
    }
}

/// Block until `pid` owns the front window, or [`ACTIVATE_WAIT`] is up; true
/// when it got there.
///
/// A fixed sleep was either too short - the ⌘A/⌘V landed in whatever was still
/// in front - or, when the IDE was already there, a pause for nothing.
fn wait_front(pid: i32) -> bool {
    #[cfg(not(target_os = "linux"))]
    {
        #[cfg(target_os = "macos")]
        let front = || macos::appkit::frontmost_app().map(|(p, _)| p);
        #[cfg(target_os = "windows")]
        let front = || self::windows::foreground_app().map(|(p, _)| p);
        let until = std::time::Instant::now() + ACTIVATE_WAIT;
        loop {
            if front() == Some(pid) {
                return true;
            }
            if std::time::Instant::now() >= until {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }
    #[cfg(target_os = "linux")]
    {
        // No cheap "who is in front" without a display-server library: give
        // xdotool the time it usually needs and assume it worked.
        let _ = pid;
        std::thread::sleep(std::time::Duration::from_millis(150));
        true
    }
}

//! OS-specific Enhance helpers (macOS AX, Windows UIA, Linux AT-SPI).

mod paste;
pub mod shared;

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

/// Bring the IDE forward and replace the chat draft with `text`.
pub fn apply_enhanced(pid: i32, text: &str) {
    activate_pid(pid);
    std::thread::sleep(std::time::Duration::from_millis(150));
    #[cfg(target_os = "macos")]
    if macos::ax::set_focused_value(pid, text) {
        return;
    }
    #[cfg(target_os = "windows")]
    if self::windows::set_focused_value(text) {
        return;
    }
    let _ = pid;
    paste::paste_replace(text);
}

fn activate_pid(pid: i32) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("osascript")
            .args([
                "-e",
                &format!(
                    "tell application \"System Events\" to set frontmost of (first process whose unix id is {pid}) to true"
                ),
            ])
            .status();
    }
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

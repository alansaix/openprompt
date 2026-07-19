//! OS-specific Enhance helpers. Prompt *capture* is [`crate::capture`] (all OSes).
//!
//! - macOS: Accessibility (AX)
//! - Windows: UI Automation
//! - Linux: AT-SPI via Python/gi (best-effort) + paste fallback

mod paste;
pub mod shared;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "windows")]
pub mod windows;
#[cfg(target_os = "linux")]
pub mod linux;

/// Start the Enhance draft watcher for this OS.
pub fn spawn_helpers(handle: tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    macos::spawn_watcher(handle);
    #[cfg(target_os = "windows")]
    windows::spawn_watcher(handle);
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
    if windows::set_focused_value(text) {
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
    {
        // PowerShell: restore main window of the process
        let script = format!(
            "$p = Get-Process -Id {pid} -ErrorAction SilentlyContinue; if ($p -and $p.MainWindowHandle -ne 0) {{ \
             Add-Type -Name Win -Namespace N -MemberDefinition '[DllImport(\"user32.dll\")] public static extern bool SetForegroundWindow(IntPtr h); \
             [DllImport(\"user32.dll\")] public static extern bool ShowWindow(IntPtr h, int n);'; \
             [void][N.Win]::ShowWindow($p.MainWindowHandle, 9); [void][N.Win]::SetForegroundWindow($p.MainWindowHandle) }}"
        );
        let _ = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .status();
    }
    #[cfg(target_os = "linux")]
    {
        // best-effort: xdotool / wmctrl if present
        let _ = std::process::Command::new("xdotool")
            .args(["search", "--pid", &pid.to_string(), "windowactivate"])
            .status();
    }
}

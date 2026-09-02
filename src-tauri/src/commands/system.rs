//! Host helpers: open URLs, platform facts, macOS Accessibility permission.

use serde_json::Value;

/// Open a URL in the user's default browser. Used by the GitHub sign-in flow.
#[tauri::command(async)]
pub fn open_url(url: String) -> Result<(), String> {
    open_browser(&url)
}

/// Same thing, callable from Rust: the OpenPrompt sign-in flow
pub fn open_browser(url: &str) -> Result<(), String> {
    // ponytail: the OS opener instead of a plugin - three lines, no dependency
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Only http(s) links can be opened".into());
    }
    #[cfg(target_os = "windows")]
    return windows_open(url);

    #[cfg(not(target_os = "windows"))]
    {
        #[cfg(target_os = "macos")]
        let mut cmd = {
            let mut c = std::process::Command::new("open");
            c.arg(url);
            c
        };
        #[cfg(target_os = "linux")]
        let mut cmd = {
            let mut c = std::process::Command::new("xdg-open");
            c.arg(url);
            c
        };
        cmd.status()
            .map_err(|e| format!("Couldn't open the browser: {e}"))?;
        Ok(())
    }
}

/// Hand the URL to the shell the way the Windows "open" verb does.
///
/// Not `cmd /C start`: cmd parses `&` as a command separator before anything
/// sees it as an argument, so an OAuth URL arrives at the browser truncated at
/// its first parameter - Cognito then answers `Required parameters missing`
/// because `client_id` and `redirect_uri` never left this machine. Quoting
/// around cmd is possible but then `%xx` percent-escapes meet cmd's variable
/// expansion. ShellExecuteW skips the shell entirely, and takes the URL as one
/// wide string, so neither character means anything special.
#[cfg(target_os = "windows")]
fn windows_open(url: &str) -> Result<(), String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let verb = HSTRING::from("open");
    let file = HSTRING::from(url);
    let rc = unsafe {
        ShellExecuteW(
            None,
            &verb,
            &file,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // Legacy API: the HINSTANCE-shaped return is an error code at or below 32.
    if rc.0 as usize > 32 {
        Ok(())
    } else {
        Err(format!(
            "Couldn't open the browser (ShellExecute error {}).",
            rc.0 as usize
        ))
    }
}

// -- Claude CLI setup (see acp.rs) --

/// "macos" / "windows" / "linux" - the frontend hides macOS-only UI elsewhere.
#[tauri::command]
pub fn platform() -> String {
    std::env::consts::OS.into()
}

/// Whether the app has the macOS Accessibility permission the AX engine needs.
#[tauri::command]
pub fn ax_trusted() -> bool {
    #[cfg(target_os = "macos")]
    {
        crate::platform::macos::ax::is_trusted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Opens Privacy & Security → Accessibility (macOS only; no-op elsewhere).
#[tauri::command]
pub fn open_accessibility_settings(app: tauri::AppHandle) {
    crate::show_main_window(&app);
    #[cfg(target_os = "macos")]
    {
        crate::platform::macos::ax::prompt_for_trust();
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
pub fn restart_app(app: tauri::AppHandle) {
    app.restart();
}

/// Tray enhance popup: is a draft armed, is a rewrite running, what's the text.
#[tauri::command(async)]
pub fn enhance_status() -> Value {
    crate::enhance::status()
}

/// Run Smart Enhance or Quick Enhance from the tray popup, then hide it.
#[tauri::command(async)]
pub fn enhance_trigger(app: tauri::AppHandle, mode: String) -> Result<(), String> {
    crate::account::sync();
    let m = match mode.as_str() {
        "wording" => crate::enhance::Mode::Wording,
        _ => crate::enhance::Mode::Full,
    };
    crate::tray::hide_popup(&app);
    crate::enhance::run(app, m);
    Ok(())
}

/// Dismiss the tray enhance popup (blur / escape).
#[tauri::command(async)]
pub fn enhance_popup_hide(app: tauri::AppHandle) {
    crate::tray::hide_popup(&app);
}

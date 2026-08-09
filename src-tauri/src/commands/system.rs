//! Host-level odds and ends: opening things, platform facts, and the macOS
//! Accessibility permission.

use serde_json::Value;

/// Open a URL in the user's default browser. Used by the GitHub sign-in flow.
#[tauri::command(async)]
pub fn open_url(url: String) -> Result<(), String> {
    open_browser(&url)
}

/// Same thing, callable from Rust: the OpenPrompt sign-in flow
/// ([`crate::auth`]) has to open the Cognito hosted UI itself rather than round
/// -tripping through the webview.
pub fn open_browser(url: &str) -> Result<(), String> {
    // ponytail: the OS opener instead of a plugin — three lines, no dependency
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Only http(s) links can be opened".into());
    }
    let url = url.to_string();
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(&url);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", "", &url]);
        c
    };
    #[cfg(target_os = "linux")]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(&url);
        c
    };
    cmd.status()
        .map_err(|e| format!("Couldn't open the browser: {e}"))?;
    Ok(())
}

// -- Claude CLI setup (see acp.rs) --

/// Absolute path to invoke this binary as an MCP server - shown in Settings so
/// users can paste it into each IDE's MCP config.
#[tauri::command]
pub fn mcp_command() -> String {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "openprompt".into())
}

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

/// Run Smart Enhance or Fix Wording from the tray popup, then hide it.
#[tauri::command(async)]
pub fn enhance_trigger(app: tauri::AppHandle, mode: String) -> Result<(), String> {
    let m = match mode.as_str() {
        "wording" => crate::enhance::Mode::Wording,
        "full" | _ => crate::enhance::Mode::Full,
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

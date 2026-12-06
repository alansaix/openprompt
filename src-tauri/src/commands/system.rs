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
    // `mailto:` too: the bug report's way out when the site can't be reached.
    if !(url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:")) {
        return Err("Only web and mail links can be opened".into());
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

// -- files and folders: reveal / open, GitHub Desktop style --

/// A path the UI may hand to the OS: inside a folder some project watches.
///
/// The frontend only ever sends paths it got from `git status` under a project
/// folder, but the command is callable by any script in the webview, so the
/// check is here. A deleted file is fine - its parent is what gets revealed.
fn project_path(path: &str) -> Result<std::path::PathBuf, String> {
    let raw = std::path::Path::new(path);
    if !raw.is_absolute() {
        return Err("Only absolute paths can be opened".into());
    }
    let target = if raw.exists() {
        raw.canonicalize().map_err(|e| e.to_string())?
    } else {
        let parent = raw.parent().ok_or("Path has no parent folder")?;
        parent
            .canonicalize()
            .map_err(|_| "That file and its folder are gone".to_string())?
    };
    let store = crate::store::read_store();
    let ids: Vec<String> = store["projects"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| p["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let allowed = ids.iter().any(|id| {
        crate::store::project_folders(&store, id).iter().any(|f| {
            std::path::Path::new(f)
                .canonicalize()
                .map(|root| target.starts_with(&root))
                .unwrap_or(false)
        })
    });
    if !allowed {
        return Err("That path is not inside a project folder".into());
    }
    Ok(target)
}

/// Show the file in Finder / Explorer / the file manager, selected when possible.
#[tauri::command(async)]
pub fn reveal_path(path: String) -> Result<(), String> {
    let target = project_path(&path)?;
    // Linux opens the containing folder; it has no "reveal selection" flag.
    #[cfg(not(target_os = "linux"))]
    let exists = std::path::Path::new(&path).exists();
    #[cfg(target_os = "macos")]
    {
        let mut c = crate::proc::command("open");
        if exists {
            c.arg("-R");
        }
        c.arg(&target);
        c.status().map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "windows")]
    {
        let mut c = crate::proc::command("explorer");
        if exists && target.is_file() {
            c.arg(format!("/select,{}", target.display()));
        } else {
            c.arg(&target);
        }
        let _ = c.status();
    }
    #[cfg(target_os = "linux")]
    {
        // xdg-open has no "select"; open the containing folder.
        let dir = if target.is_dir() {
            target.clone()
        } else {
            target
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or(target.clone())
        };
        crate::proc::command("xdg-open")
            .arg(dir)
            .status()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// (id, label, CLI on PATH, macOS app name)
type Editor = (&'static str, &'static str, &'static str, &'static str);

/// Editors we know how to hand a path to, in the order they're offered.
/// One id can have more than one row, for an editor that was renamed: the
/// first row installed is the one offered and opened.
const EDITORS: &[Editor] = &[
    ("vscode", "Visual Studio Code", "code", "Visual Studio Code"),
    // Cursor is Grok Build now (see `tools::CURSOR_EDITIONS`), newest first.
    (
        "cursor",
        crate::tools::GROK_BUILD.label,
        crate::tools::GROK_BUILD.cli,
        crate::tools::GROK_BUILD.mac_app,
    ),
    (
        "cursor",
        crate::tools::CURSOR.label,
        crate::tools::CURSOR.cli,
        crate::tools::CURSOR.mac_app,
    ),
    ("antigravity", "Antigravity", "antigravity", "Antigravity"),
    ("windsurf", "Windsurf", "windsurf", "Windsurf"),
    ("zed", "Zed", "zed", "Zed"),
];

fn editor_installed((_, _, bin, app): &Editor) -> bool {
    crate::tools::locate(bin).is_some() || mac_app_installed(app)
}

/// The row of [`EDITORS`] to use for `id`: the first one installed, else the
/// first one, whose name the "not installed" error then gives.
fn editor(id: &str) -> Result<&'static Editor, String> {
    let mut rows = EDITORS.iter().filter(|(eid, ..)| *eid == id).peekable();
    let first = *rows.peek().ok_or_else(|| format!("Unknown editor: {id}"))?;
    Ok(rows.find(|row| editor_installed(row)).unwrap_or(first))
}

/// Editors installed on this machine, for the "Open in …" items.
#[tauri::command(async)]
pub fn editors() -> Value {
    let mut found: Vec<Value> = Vec::new();
    for row in EDITORS {
        let (id, label, _, _) = row;
        if found.iter().any(|e| e["id"] == *id) || !editor_installed(row) {
            continue;
        }
        found.push(serde_json::json!({ "id": id, "label": label }));
    }
    Value::Array(found)
}

/// `<app>.app` in `/Applications` or `~/Applications` (macOS only).
pub(crate) fn mac_app_installed(app: &str) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    let name = format!("{app}.app");
    std::path::Path::new("/Applications").join(&name).exists()
        || std::env::var("HOME")
            .map(|h| {
                std::path::Path::new(&h)
                    .join("Applications")
                    .join(&name)
                    .exists()
            })
            .unwrap_or(false)
}

/// Start one of [`EDITORS`] with nothing open: the notch's "Open Antigravity",
/// since its usage is read from the running app.
#[tauri::command(async)]
pub fn open_editor(editor: String) -> Result<(), String> {
    let (_, label, bin, app) = self::editor(&editor)?;
    #[cfg(target_os = "macos")]
    if mac_app_installed(app) {
        crate::proc::command("open")
            .args(["-a", app])
            .status()
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    let _ = app;
    let cli = crate::tools::locate(bin).ok_or_else(|| format!("{label} is not installed"))?;
    crate::proc::command(cli)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("Couldn't start {label}: {e}"))?;
    Ok(())
}

/// Open a file or folder in the OS default app, or in one of [`EDITORS`].
#[tauri::command(async)]
pub fn open_path(path: String, editor: Option<String>) -> Result<(), String> {
    let target = project_path(&path)?;
    if !std::path::Path::new(&path).exists() {
        return Err("That file is not on disk any more".into());
    }
    if let Some(id) = editor.as_deref().filter(|e| !e.is_empty()) {
        let (_, label, bin, app) = self::editor(id)?;
        if let Some(cli) = crate::tools::locate(bin) {
            // The CLIs all take a path; a folder becomes the workspace, a file a tab.
            crate::proc::command(cli)
                .arg(&target)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|e| format!("Couldn't start {label}: {e}"))?;
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        if mac_app_installed(app) {
            crate::proc::command("open")
                .args(["-a", app])
                .arg(&target)
                .status()
                .map_err(|e| e.to_string())?;
            return Ok(());
        }
        let _ = app;
        return Err(format!("{label} is not installed"));
    }
    #[cfg(target_os = "macos")]
    crate::proc::command("open")
        .arg(&target)
        .status()
        .map_err(|e| e.to_string())?;
    #[cfg(target_os = "linux")]
    crate::proc::command("xdg-open")
        .arg(&target)
        .status()
        .map_err(|e| e.to_string())?;
    #[cfg(target_os = "windows")]
    windows_open_path(&target)?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn windows_open_path(path: &std::path::Path) -> Result<(), String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let verb = HSTRING::from("open");
    let file = HSTRING::from(path.as_os_str());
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
    if rc.0 as usize > 32 {
        Ok(())
    } else {
        Err(format!(
            "Couldn't open it (ShellExecute error {}).",
            rc.0 as usize
        ))
    }
}

// -- the app itself --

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

/// The notch's Enhance: is a draft armed, is a rewrite running, what's the text.
#[tauri::command(async)]
pub fn enhance_status() -> Value {
    crate::enhance::status()
}

/// Run Smart Enhance or Quick Enhance from the notch.
#[tauri::command(async)]
pub fn enhance_trigger(mode: String) -> Result<(), String> {
    let m = match mode.as_str() {
        "wording" => crate::enhance::Mode::Wording,
        _ => crate::enhance::Mode::Full,
    };
    crate::enhance::run(m);
    Ok(())
}

/// Stop the running Enhance from the notch.
#[tauri::command(async)]
pub fn enhance_cancel() {
    crate::enhance::cancel();
}

/// Settings → Danger zone: take OpenPrompt off this machine (`uninstall.rs`).
/// Answers what could not be removed; `uninstall_finish` then quits.
#[tauri::command(async)]
pub fn uninstall_app(app: tauri::AppHandle) -> Value {
    crate::uninstall::uninstall(&app)
}

/// The last step of an uninstall: wipe again and quit.
#[tauri::command(async)]
pub fn uninstall_finish(app: tauri::AppHandle) {
    crate::uninstall::finish(&app)
}

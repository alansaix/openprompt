//! Complete uninstall, and the local half of deleting the Pithub account.
//!
//! Uninstall takes OpenPrompt out of every agent (the MCP server and the rules
//! it wrote beside it, the Claude Code hooks), off the login items and out of
//! project folders, disconnects Pithub, wipes what it keeps on this machine and
//! moves the app to the Trash. Deleting the account wipes the same local data
//! and starts the app again, signed out; the app and its integrations stay.
//!
//! The wipe runs a second time right before the process ends: until then the
//! app's own background work can write a file back.

use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

fn failure(what: &str, e: impl ToString) -> Value {
    json!({ "what": what, "error": e.to_string() })
}

/// Everything OpenPrompt wrote outside its own folders. One failure per step
/// that went wrong; the others still run.
fn remove_integrations(app: &AppHandle) -> Vec<Value> {
    let mut failed = vec![];
    match crate::mcp::install::set(false) {
        Ok(out) => {
            for f in out["failed"].as_array().into_iter().flatten() {
                let ide = f["label"].as_str().unwrap_or("an IDE");
                failed.push(failure(
                    &format!("MCP server in {ide}"),
                    f["error"].as_str().unwrap_or(""),
                ));
            }
        }
        Err(e) => failed.push(failure("MCP server", e)),
    }
    if let Err(e) = crate::notch::hooks::set_installed(false) {
        failed.push(failure("Claude Code hooks", e));
    }
    crate::notch::hooks::stop();
    {
        use tauri_plugin_autostart::ManagerExt;
        let _ = app.autolaunch().disable(); // fine if it was never registered
    }
    for folder in crate::store::all_project_folders(&crate::store::read_store()) {
        crate::context::file::remove_context_file(std::path::Path::new(&folder));
    }
    failed
}

/// What the app keeps on this machine: `~/.openprompt` (and its name from
/// before the rename), and what the webview and the OS keep under the bundle id.
fn data_paths(app: &AppHandle) -> Vec<PathBuf> {
    let home = crate::paths::home_dir();
    let mut paths = vec![home.join(".openprompt"), home.join(".aipub-agent")];
    let dirs = app.path();
    paths.extend(
        [
            dirs.app_data_dir(),
            dirs.app_local_data_dir(),
            dirs.app_cache_dir(),
            dirs.app_config_dir(),
            dirs.app_log_dir(),
        ]
        .into_iter()
        .flatten(),
    );
    #[cfg(target_os = "macos")]
    {
        let id = &app.config().identifier;
        let lib = home.join("Library");
        paths.push(lib.join("WebKit").join(id));
        paths.push(lib.join("HTTPStorages").join(id));
        paths.push(
            lib.join("Saved Application State")
                .join(format!("{id}.savedState")),
        );
    }
    paths.retain(|p| deletable(p, &home));
    paths.sort();
    paths.dedup();
    paths
}

/// The wipe never touches anything but a path inside the home folder: not the
/// home folder itself, nor a relative path left by an unset `HOME`.
fn deletable(path: &std::path::Path, home: &std::path::Path) -> bool {
    path.is_absolute() && home.is_absolute() && path.starts_with(home) && path != home
}

/// Delete the app's local data and the vault key. One failure per path.
pub fn wipe_local(app: &AppHandle) -> Vec<Value> {
    let mut failed = vec![];
    if let Err(e) = crate::secrets::forget_key() {
        failed.push(failure("Keychain key", e));
    }
    for path in data_paths(app) {
        let gone = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        match gone {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                failed.push(failure(&path.display().to_string(), e))
            }
            _ => {}
        }
    }
    #[cfg(target_os = "macos")]
    {
        // Through cfprefsd, which would otherwise write its cached copy back.
        let _ = std::process::Command::new("defaults")
            .args(["delete", &app.config().identifier])
            .stderr(std::process::Stdio::null())
            .status();
    }
    failed
}

/// What to start as the process ends: the Windows uninstaller, which can't
/// remove a program that is still running.
static AT_QUIT: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Move the app bundle this process runs from to the Trash.
#[cfg(target_os = "macos")]
fn remove_app() -> Result<Option<PathBuf>, String> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // …/OpenPrompt.app/Contents/MacOS/OpenPrompt
    let bundle = exe
        .ancestors()
        .nth(3)
        .filter(|p| p.extension().is_some_and(|e| e == "app"))
        .ok_or("This copy is not an app bundle (a development build), so it stays.")?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(&bundle.to_string_lossy()));
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|e| e.localizedDescription().to_string())?;
    Ok(None)
}

/// The installer's uninstaller, run once the app has quit.
#[cfg(windows)]
fn remove_app() -> Result<Option<PathBuf>, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let uninstaller = exe.with_file_name("uninstall.exe");
    if !uninstaller.is_file() {
        return Err("No uninstaller beside OpenPrompt. Remove it in Settings → Apps.".into());
    }
    Ok(Some(uninstaller))
}

/// An AppImage is one file and goes; a package belongs to the package manager.
#[cfg(all(unix, not(target_os = "macos")))]
fn remove_app() -> Result<Option<PathBuf>, String> {
    let exe = crate::paths::stable_exe().map_err(|e| e.to_string())?;
    if std::env::var_os("APPIMAGE").is_some() {
        std::fs::remove_file(&exe).map_err(|e| e.to_string())?;
        return Ok(None);
    }
    Err(format!(
        "Remove the OpenPrompt package ({}) with your package manager.",
        exe.display()
    ))
}

/// Uninstall everything except the running process; [`finish`] ends it.
/// Answers what could not be removed.
pub fn uninstall(app: &AppHandle) -> Value {
    let mut failed = remove_integrations(app);
    crate::pithub::disconnect();
    failed.extend(wipe_local(app));
    match remove_app() {
        Ok(run) => *AT_QUIT.lock().unwrap_or_else(|e| e.into_inner()) = run,
        Err(e) => failed.push(failure("OpenPrompt app", e)),
    }
    json!({ "failed": failed })
}

/// Wipe what the app wrote back since [`uninstall`], start the uninstaller
/// where there is one, and quit.
pub fn finish(app: &AppHandle) -> ! {
    wipe_local(app);
    if let Some(uninstaller) = AT_QUIT.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = std::process::Command::new(uninstaller).spawn();
    }
    std::process::exit(0)
}

/// Delete the Pithub account, then everything of it on this machine, and
/// start again signed out. Nothing here is touched when Pithub says no.
pub fn delete_account(app: &AppHandle) -> Result<Value, String> {
    let mut out = crate::pithub::delete_account()?;
    out["failed"] = json!(wipe_local(app));
    let app = app.clone();
    std::thread::spawn(move || {
        // Long enough for the window to say so.
        std::thread::sleep(std::time::Duration::from_millis(1500));
        wipe_local(&app);
        app.restart();
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::deletable;
    use std::path::Path;

    #[test]
    fn the_wipe_stays_inside_the_home_folder() {
        let home = Path::new("/Users/me");
        assert!(deletable(Path::new("/Users/me/.openprompt"), home));
        assert!(deletable(
            Path::new("/Users/me/Library/Caches/tech.openprompt.desktop"),
            home
        ));
        assert!(!deletable(home, home));
        assert!(!deletable(Path::new("/Users/me2/.openprompt"), home));
        assert!(!deletable(Path::new("/Library/Caches/x"), home));
        assert!(!deletable(Path::new(".openprompt"), Path::new(".")));
    }
}

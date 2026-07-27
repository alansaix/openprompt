//! System-tray / menu-bar project picker. Pure tauri APIs - cross-platform.

use crate::store::{read_store, store_path};

pub fn build_menu(app: &tauri::AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{CheckMenuItemBuilder, MenuBuilder};
    let store = read_store();
    let active = store["activeProjectId"].as_str().unwrap_or("").to_string();
    let projects = store["projects"].as_array().cloned().unwrap_or_default();
    let mut b = MenuBuilder::new(app).text("open", "Open Openprompt");
    // "Enhance prompt" while a long-enough draft sits in a watched chat box.
    if crate::enhance::available() {
        let label = if crate::enhance::busy() {
            "Enhancing…"
        } else {
            "Enhance prompt"
        };
        b = b.separator().text("enhance", label);
    }
    b = b.separator();
    if projects.is_empty() {
        b = b.text("noproj", "No projects yet - create one in the app");
    }
    for p in &projects {
        let (Some(id), Some(name)) = (p["id"].as_str(), p["name"].as_str()) else {
            continue;
        };
        let item = CheckMenuItemBuilder::with_id(id, name)
            .checked(id == active)
            .build(app)?;
        b = b.item(&item);
    }
    b.separator().text("quit", "Quit Openprompt").build()
}

/// Menu-bar title: "Enhancing…" while a call is in flight, "Enhance" while a
/// draft is ready, else the active project.
fn tray_title() -> String {
    if crate::enhance::busy() {
        return "Enhancing…".into();
    }
    if crate::enhance::available() {
        return "Enhance".into();
    }
    let store = read_store();
    store["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"] == store["activeProjectId"]))
        .and_then(|p| p["name"].as_str())
        .map(str::to_string)
        .unwrap_or_default() // no active project: just the icon
}

/// Rebuild the tray menu + title from the store (must run on main thread).
pub fn refresh(handle: &tauri::AppHandle) {
    let h = handle.clone();
    let _ = handle.run_on_main_thread(move || {
        if let Some(tray) = h.tray_by_id("tray") {
            if let Ok(menu) = build_menu(&h) {
                let _ = tray.set_menu(Some(menu));
            }
            // shows next to the icon on macOS; harmless no-op elsewhere
            let title = tray_title();
            let _ = tray.set_title(Some(title.as_str()));
        }
    });
}

/// Set the tray title to a status word with no auto-restore — for in-progress
/// states like "Enhancing…"; a later flash()/refresh() overwrites it.
pub fn set_status(handle: &tauri::AppHandle, msg: &str) {
    let h = handle.clone();
    let msg = msg.to_string();
    let _ = handle.run_on_main_thread(move || {
        if let Some(tray) = h.tray_by_id("tray") {
            let _ = tray.set_title(Some(&msg));
        }
    });
}

/// Briefly show a status word as the tray title, then restore it. Used by the
/// enhance flow to signal success/failure without a window.
pub fn flash(handle: &tauri::AppHandle, msg: &str) {
    set_status(handle, msg);
    // restore the normal 📁 title after a moment (own thread; don't block UI)
    let h2 = handle.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(2));
        refresh(&h2);
    });
}

/// Keep the tray in sync with store.json, which IDE-spawned `--mcp`
/// processes also write. ponytail: 1s mtime poll beats file watching for
/// one small file.
pub fn spawn_store_watcher(handle: tauri::AppHandle) {
    std::thread::spawn(move || {
        let mut last: Option<std::time::SystemTime> = None;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let mtime = std::fs::metadata(store_path())
                .ok()
                .and_then(|m| m.modified().ok());
            if mtime != last {
                last = mtime;
                refresh(&handle);
            }
        }
    });
}

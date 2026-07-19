//! System-tray / menu-bar project picker. Pure tauri APIs — cross-platform.

use crate::store::{read_store, store_path};

pub fn build_menu(app: &tauri::AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{CheckMenuItemBuilder, MenuBuilder};
    let store = read_store();
    let active = store["activeProjectId"].as_str().unwrap_or("").to_string();
    let projects = store["projects"].as_array().cloned().unwrap_or_default();
    let mut b = MenuBuilder::new(app)
        .text("open", "Open AIPUB Agent")
        .separator();
    if projects.is_empty() {
        b = b.text("noproj", "No projects yet — create one in the app");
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
    b.separator().text("quit", "Quit AIPUB Agent").build()
}

/// Rebuild the tray menu + title from the store (must run on main thread).
pub fn refresh(handle: &tauri::AppHandle) {
    let h = handle.clone();
    let _ = handle.run_on_main_thread(move || {
        if let Some(tray) = h.tray_by_id("tray") {
            if let Ok(menu) = build_menu(&h) {
                let _ = tray.set_menu(Some(menu));
            }
            let store = read_store();
            let name = store["projects"]
                .as_array()
                .and_then(|a| a.iter().find(|p| p["id"] == store["activeProjectId"]))
                .and_then(|p| p["name"].as_str())
                .map(|n| format!("📁 {n}"));
            // shows next to the icon on macOS; harmless no-op elsewhere
            let _ = tray.set_title(name.as_deref().or(Some("📁")));
        }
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

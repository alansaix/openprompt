//! System-tray / menu-bar item: Enhance, open, quit. Pure tauri APIs -
//! cross-platform.
//!
//! It used to list the projects so one could be made "active". Nothing selects
//! a project any more — a prompt is filed by the folder it was typed in — so
//! the list said nothing the sidebar doesn't say better, and pausing lives
//! there too. What is left is the part that has to work while the window is
//! closed and an IDE is fullscreen.

pub fn build_menu(app: &tauri::AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{MenuBuilder, MenuItemBuilder};
    let mut b = MenuBuilder::new(app);
    // Top of the menu when a draft is ready — don't bury it under Open.
    if crate::enhance::available() {
        // the draft itself, dimmed: what the actions below will rewrite,
        // so picking one is never a guess
        let preview = MenuItemBuilder::with_id("draft", crate::enhance::draft_preview())
            .enabled(false)
            .build(app)?;
        b = b.item(&preview);
        b = if crate::enhance::busy() {
            b.text("enhance", "⏳ Enhancing…")
        } else {
            b.text("enhance", "✨ Smart Enhance")
                .text("enhance_wording", "✍️ Fix wording")
        };
        b = b.separator();
    }
    b.text("open", "Open OpenPrompt")
        .separator()
        .text("quit", "Quit OpenPrompt")
        .build()
}

/// Menu-bar title: "Enhancing…" while a call is in flight, "Enhance" while a
/// draft is ready, otherwise nothing — just the icon.
fn tray_title() -> String {
    if crate::enhance::busy() {
        return "Enhancing…".into();
    }
    if crate::enhance::available() {
        return "Enhance".into();
    }
    String::new()
}

/// Rebuild the tray menu + title (must run on main thread).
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
    // restore the normal  title after a moment (own thread; don't block UI)
    let h2 = handle.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(2));
        refresh(&h2);
    });
}

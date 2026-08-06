//! System-tray / menu-bar item: Enhance popup, open, quit.
//!
//! When a draft is ready, left-click opens a small styled popup (shadcn buttons
//! in the webview) instead of burying enhance actions in a native menu. Right-
//! click still gets the plain Open / Quit menu.

use tauri::{AppHandle, LogicalSize, Manager, PhysicalPosition, Rect, WebviewWindow};

/// Logical size — matches CSS pixels on Retina (PhysicalSize halves the webview).
const POPUP_W: f64 = 300.0;
const POPUP_H: f64 = 236.0;

pub fn build_menu(app: &tauri::AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::MenuBuilder;
    // Open + Quit only — enhance lives in the popup panel.
    MenuBuilder::new(app)
        .text("open", "Open OpenPrompt")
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
            let title = tray_title();
            let _ = tray.set_title(Some(title.as_str()));
        }
        if !crate::enhance::available() {
            hide_popup(&h);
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

/// Briefly show a status word as the tray title, then restore it.
pub fn flash(handle: &tauri::AppHandle, msg: &str) {
    set_status(handle, msg);
    hide_popup(handle);
    let h2 = handle.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(2));
        refresh(&h2);
    });
}

pub fn hide_popup(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("enhance-popup") {
        let _ = win.hide();
    }
}

fn position_popup(win: &WebviewWindow, rect: &Rect) {
    use tauri::{Position, Size};
    let scale = win.scale_factor().unwrap_or(1.0);
    let popup_w_phys = (POPUP_W * scale).round() as i32;
    let (x, y) = match rect.position {
        Position::Physical(p) => (p.x, p.y),
        Position::Logical(p) => ((p.x * scale).round() as i32, (p.y * scale).round() as i32),
    };
    let (w, h) = match rect.size {
        Size::Physical(s) => (s.width as i32, s.height as i32),
        Size::Logical(s) => ((s.width * scale).round() as i32, (s.height * scale).round() as i32),
    };
    let mut px = x + w / 2 - popup_w_phys / 2;
    let py = y + h + (10.0 * scale).round() as i32;
    if let Ok(Some(monitor)) = win.current_monitor() {
        let origin = monitor.position();
        let size = monitor.size();
        let max_x = origin.x + size.width as i32 - popup_w_phys;
        px = px.clamp(origin.x, max_x.max(origin.x));
    }
    let _ = win.set_size(LogicalSize::new(POPUP_W, POPUP_H));
    let _ = win.set_position(PhysicalPosition::new(px, py));
}

/// Left-click on the tray: toggle the enhance popup when a draft is armed,
/// otherwise open the main window.
pub fn on_left_click(app: &AppHandle, rect: &Rect) {
    if crate::enhance::available() {
        toggle_popup(app, Some(rect));
        return;
    }
    crate::show_main_window(app);
}

fn toggle_popup(app: &AppHandle, rect: Option<&Rect>) {
    let Some(win) = app.get_webview_window("enhance-popup") else {
        return;
    };
    if win.is_visible().unwrap_or(false) {
        let _ = win.hide();
        return;
    }
    if let Some(rect) = rect {
        position_popup(&win, rect);
    }
    // show() is enough on macOS: it makeKeyAndOrderFronts the (non-activating)
    // panel, which becomes key WITHOUT activating the app. set_focus would
    // activate it — and activating a regular app switches macOS away from
    // whatever fullscreen Space the user is on, hiding the popup it just
    // opened.
    let _ = win.show();
    #[cfg(not(target_os = "macos"))]
    let _ = win.set_focus();
}

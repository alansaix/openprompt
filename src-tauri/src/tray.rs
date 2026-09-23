//! System tray: Enhance popup, notch placement, settings, open, quit.

use tauri::window::Color;
use tauri::{
    image::Image, AppHandle, LogicalSize, Manager, PhysicalPosition, Rect, Theme, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder,
};

/// Black mark — macOS template, and the Linux icon on a light bar.
const TRAY_LIGHT: &[u8] = include_bytes!("../../public/menu-bar.png");
/// White mark — Linux on a dark taskbar. Template mode is macOS-only, so a
/// black PNG there reads as a black square. Windows takes the sized set below.
#[cfg(not(windows))]
const TRAY_DARK: &[u8] = include_bytes!("../../public/menu-bar-dark.png");

/// Windows only, ascending: the notification area draws at the small-icon
/// metric, and `tray-icon` builds the HICON at exactly the size we hand it.
/// Anything larger is left for the shell to stretch down - bitmap and 1-bit
/// mask together - which shreds the thin strokes in the mark. Regenerate with
/// `node scripts/gen-win-icons.mjs`.
#[cfg(windows)]
const TRAY_LIGHT_SIZES: [(i32, &[u8]); 4] = [
    (16, include_bytes!("../../public/menu-bar-16.png")),
    (20, include_bytes!("../../public/menu-bar-20.png")),
    (24, include_bytes!("../../public/menu-bar-24.png")),
    (32, include_bytes!("../../public/menu-bar-32.png")),
];
#[cfg(windows)]
const TRAY_DARK_SIZES: [(i32, &[u8]); 4] = [
    (16, include_bytes!("../../public/menu-bar-dark-16.png")),
    (20, include_bytes!("../../public/menu-bar-dark-20.png")),
    (24, include_bytes!("../../public/menu-bar-dark-24.png")),
    (32, include_bytes!("../../public/menu-bar-dark-32.png")),
];

fn png_icon(bytes: &'static [u8]) -> Image<'static> {
    Image::from_bytes(bytes).expect("tray icon")
}

/// macOS tints a black template itself. Everywhere else, pick by system theme
/// (dark taskbar → white mark). Unknown theme defaults to dark: a black mark
/// on the usual Windows 11 bar disappears.
pub fn icon_for(app: &AppHandle) -> Image<'static> {
    if cfg!(target_os = "macos") {
        return png_icon(TRAY_LIGHT);
    }
    png_icon(mark_png(is_dark(app)))
}

/// 16px at 100% DPI, 20/24/32 as the display scales. Smallest asset that
/// covers it, so the shell never has to enlarge one.
#[cfg(windows)]
fn mark_png(dark: bool) -> &'static [u8] {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
    let want = unsafe { GetSystemMetrics(SM_CXSMICON) };
    let set: &[(i32, &'static [u8])] = if dark {
        &TRAY_DARK_SIZES
    } else {
        &TRAY_LIGHT_SIZES
    };
    let pick = set
        .iter()
        .find(|(px, _)| *px >= want)
        .or_else(|| set.last())
        .expect("tray icon sizes are never empty");
    pick.1
}

#[cfg(not(windows))]
fn mark_png(dark: bool) -> &'static [u8] {
    if dark {
        TRAY_DARK
    } else {
        TRAY_LIGHT
    }
}

pub fn icon_as_template() -> bool {
    cfg!(target_os = "macos")
}

fn is_dark(app: &AppHandle) -> bool {
    app.get_webview_window("main")
        .and_then(|w| w.theme().ok())
        .map(|t| t == Theme::Dark)
        .unwrap_or(true)
}

/// Re-pick the Windows/Linux tray mark: colour when the OS theme changes,
/// and on Windows the size when the display scale does.
pub fn apply_icon(app: &AppHandle) {
    if cfg!(target_os = "macos") {
        return;
    }
    if let Some(tray) = app.tray_by_id("tray") {
        let _ = tray.set_icon(Some(icon_for(app)));
    }
}

/// Logical size - matches CSS pixels on Retina (PhysicalSize halves the webview).
const POPUP_W: f64 = 300.0;
const POPUP_H: f64 = 236.0;

pub fn build_menu(app: &tauri::AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{CheckMenuItem, MenuBuilder, SubmenuBuilder};
    // Open, notch placement, Settings, Quit - enhance lives in the popup panel.
    let cfg = crate::notch::config();
    let left = cfg.edge == "left";
    let show = CheckMenuItem::with_id(
        app,
        "notch:toggle",
        "Show Notch",
        true,
        cfg.visible,
        None::<&str>,
    )?;
    let pos_left =
        CheckMenuItem::with_id(app, "notch:left", "Position Left", true, left, None::<&str>)?;
    let pos_right = CheckMenuItem::with_id(
        app,
        "notch:right",
        "Position Right",
        true,
        !left,
        None::<&str>,
    )?;
    let size = cfg.size.as_str();
    let size_min =
        CheckMenuItem::with_id(app, "notch:min", "Min", true, size == "small", None::<&str>)?;
    let size_mid = CheckMenuItem::with_id(
        app,
        "notch:medium",
        "Medium",
        true,
        size == "medium" || !["small", "large"].contains(&size),
        None::<&str>,
    )?;
    let size_max =
        CheckMenuItem::with_id(app, "notch:max", "Max", true, size == "large", None::<&str>)?;
    let notch = SubmenuBuilder::new(app, "Notch Setting")
        .item(&show)
        .separator()
        .item(&pos_left)
        .item(&pos_right)
        .separator()
        .item(&size_min)
        .item(&size_mid)
        .item(&size_max)
        .build()?;
    MenuBuilder::new(app)
        .text("open", "Open OpenPrompt")
        .item(&notch)
        .text("settings", "Open Settings")
        .separator()
        .text("quit", "Quit OpenPrompt")
        .build()
}

/// Rebuild the tray menu so the notch item says what it will do.
pub fn refresh_menu(app: &AppHandle) {
    if let (Some(tray), Ok(menu)) = (app.tray_by_id("tray"), build_menu(app)) {
        let _ = tray.set_menu(Some(menu));
    }
}

/// What the menu-bar title says right now - the notch shows the same.
static STATUS: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub fn status() -> String {
    STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set_title(tray: &tauri::tray::TrayIcon, title: &str) {
    let _ = tray.set_title(Some(title));
    let changed = {
        let mut current = STATUS.lock().unwrap_or_else(|e| e.into_inner());
        let changed = *current != title;
        *current = title.to_string();
        changed
    };
    if changed {
        crate::notch::broadcast();
    }
}

/// Menu-bar title: "Enhancing…", "Enhance", or just the icon.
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
            set_title(&tray, &tray_title());
        }
        if !crate::enhance::available() {
            hide_popup(&h);
        }
    });
}

/// Set the tray title with no auto-restore (e.g. "Enhancing…").
pub fn set_status(handle: &tauri::AppHandle, msg: &str) {
    let h = handle.clone();
    let msg = msg.to_string();
    let _ = handle.run_on_main_thread(move || {
        if let Some(tray) = h.tray_by_id("tray") {
            set_title(&tray, &msg);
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

/// The tray popup is a second webview. Create it on the first open so an idle
/// app does not keep that process around.
fn popup_window(app: &AppHandle) -> Option<WebviewWindow> {
    if let Some(win) = app.get_webview_window("enhance-popup") {
        return Some(win);
    }
    let win =
        match WebviewWindowBuilder::new(app, "enhance-popup", WebviewUrl::App("index.html".into()))
            .title("")
            .inner_size(POPUP_W, POPUP_H)
            .decorations(false)
            .transparent(true)
            .background_color(Color(0, 0, 0, 0))
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false)
            .focused(false)
            .visible(false)
            .build()
        {
            Ok(win) => win,
            Err(e) => {
                crate::paths::log_line(&format!("enhance popup: {e}"));
                return None;
            }
        };
    install_popup_panel(&win);
    Some(win)
}

/// macOS: a non-activating panel so Enhance can sit over a full-screen app.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // the plugin re-exports the old cocoa crate
fn install_popup_panel(win: &WebviewWindow) {
    use tauri_nspanel::cocoa::appkit::NSWindowCollectionBehavior;
    use tauri_nspanel::WebviewWindowExt;
    let Ok(panel) = win.to_panel() else {
        crate::paths::log_line("enhance popup: panel failed");
        return;
    };
    #[allow(non_upper_case_globals)]
    const NSWindowStyleMaskNonactivatingPanel: i32 = 1 << 7;
    panel.set_style_mask(NSWindowStyleMaskNonactivatingPanel);
    panel.set_level(25); // NSStatusWindowLevel - above fullscreen apps
    panel.set_collection_behaviour(
        NSWindowCollectionBehavior::NSWindowCollectionBehaviorCanJoinAllSpaces
            | NSWindowCollectionBehavior::NSWindowCollectionBehaviorFullScreenAuxiliary,
    );
}

#[cfg(not(target_os = "macos"))]
fn install_popup_panel(_win: &WebviewWindow) {}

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
        Size::Logical(s) => (
            (s.width * scale).round() as i32,
            (s.height * scale).round() as i32,
        ),
    };
    let popup_h_phys = (POPUP_H * scale).round() as i32;
    let gap = (10.0 * scale).round() as i32;

    // The monitor holding the tray icon, not whichever one the hidden popup was
    // last placed on, and its work area rather than its full size: the work area
    // already excludes the taskbar and the menu bar, so "does it fit below" is
    // asked of the space actually available.
    let work_area = win
        .monitor_from_point(x as f64, y as f64)
        .ok()
        .flatten()
        .map(|monitor| {
            let area = monitor.work_area();
            (
                area.position.x,
                area.position.y,
                area.position.x + area.size.width as i32,
                area.position.y + area.size.height as i32,
            )
        });

    let (px, py) = popup_origin((x, y, w, h), (popup_w_phys, popup_h_phys), gap, work_area);
    let _ = win.set_size(LogicalSize::new(POPUP_W, POPUP_H));
    let _ = win.set_position(PhysicalPosition::new(px, py));
}

/// The popup's top-left corner, in physical pixels.
///
/// Hanging under the icon is right for the macOS menu bar. It is wrong for a
/// tray along the bottom of the screen - the Windows taskbar's usual home -
/// where it put the whole popup past the bottom edge, leaving nothing that
/// could be clicked. So: below the icon when that fits inside the usable area,
/// above it when it does not.
///
/// `icon` is (x, y, w, h) and `work_area` is (left, top, right, bottom) with the
/// taskbar and menu bar already taken out. Kept free of any window handle so
/// both screen shapes are testable.
fn popup_origin(
    (ix, iy, iw, ih): (i32, i32, i32, i32),
    (popup_w, popup_h): (i32, i32),
    gap: i32,
    work_area: Option<(i32, i32, i32, i32)>,
) -> (i32, i32) {
    let mut px = ix + iw / 2 - popup_w / 2;
    let mut py = iy + ih + gap;
    let Some((left, top, right, bottom)) = work_area else {
        return (px, py);
    };
    px = px.clamp(left, (right - popup_w).max(left));
    let above = iy - gap - popup_h;
    if py + popup_h > bottom && above >= top {
        py = above;
    }
    (px, py.clamp(top, (bottom - popup_h).max(top)))
}

/// Left-click used to open Enhance or the main window; the tray menu now
/// opens on left and right click instead.
#[allow(dead_code)]
pub fn on_left_click(app: &AppHandle, rect: &Rect) {
    if crate::enhance::available() {
        toggle_popup(app, Some(rect));
        return;
    }
    crate::show_main_window(app);
}

fn toggle_popup(app: &AppHandle, rect: Option<&Rect>) {
    let Some(win) = popup_window(app) else {
        return;
    };
    if win.is_visible().unwrap_or(false) {
        let _ = win.hide();
        return;
    }
    if let Some(rect) = rect {
        position_popup(&win, rect);
    }
    // show() is enough on macOS for the non-activating popup.
    let _ = win.show();
    #[cfg(not(target_os = "macos"))]
    let _ = win.set_focus();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 300x236 popup, 10px gap, on a 1440x900 screen at scale 1.
    const POPUP: (i32, i32) = (300, 236);
    const GAP: i32 = 10;

    /// macOS: the menu bar runs along the top, so the popup hangs below the icon.
    #[test]
    fn popup_hangs_below_a_menu_bar_icon() {
        // Work area starts under the 24pt menu bar and runs to the bottom.
        let menu_bar = Some((0, 24, 1440, 900));
        let (x, y) = popup_origin((1200, 0, 40, 24), POPUP, GAP, menu_bar);
        assert_eq!(y, 34, "the gap below the icon");
        assert_eq!(x, 1070, "centred under the icon");
    }

    /// Windows: the taskbar runs along the bottom, so below the icon is off the
    /// screen entirely and the popup has to go above it.
    #[test]
    fn popup_sits_above_a_taskbar_icon() {
        // 1440x900 with a 48px taskbar: the usable area stops at 852.
        let taskbar = Some((0, 0, 1440, 852));
        let (_, y) = popup_origin((1200, 852, 40, 40), POPUP, GAP, taskbar);
        // Below would have been 902 - past the 900px screen bottom.
        assert_eq!(y, 606, "the gap above the icon");
        assert!(y + POPUP.1 <= 852, "clear of the taskbar");
    }

    /// Centring on an icon at the edge would hang the popup off the screen.
    #[test]
    fn popup_stays_inside_the_work_area() {
        let taskbar = Some((0, 0, 1440, 852));
        let (x, y) = popup_origin((1430, 852, 40, 40), POPUP, GAP, taskbar);
        assert_eq!(x, 1140, "pulled back to the right edge");
        assert!(x >= 0 && x + POPUP.0 <= 1440);
        assert!(y >= 0 && y + POPUP.1 <= 852);
    }

    /// A second monitor left of the primary one: origins can be negative.
    #[test]
    fn popup_follows_the_monitor_the_icon_is_on() {
        let left_screen = Some((-1920, 0, 0, 1032));
        let (x, y) = popup_origin((-200, 1032, 40, 40), POPUP, GAP, left_screen);
        assert_eq!(x, -330, "centred, still on the left screen");
        assert_eq!(y, 786, "above the icon");
        assert!(x + POPUP.0 <= 0, "never spills onto the primary screen");
    }

    /// No monitor answered: place it below and leave it alone.
    #[test]
    fn popup_without_a_monitor_falls_back_to_below() {
        assert_eq!(popup_origin((100, 0, 40, 24), POPUP, GAP, None), (-30, 34));
    }
}

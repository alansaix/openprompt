//! System tray: notch placement, settings, open, quit.

use tauri::{image::Image, AppHandle, Manager, Theme};

/// Black mark — macOS template, and the Linux icon on a light bar.
const TRAY_LIGHT: &[u8] = include_bytes!("../../public/menu-bar.png");
/// White mark — Linux on a dark taskbar. Template mode is macOS-only, so a
/// black PNG there reads as a black square. Windows takes the sized set below.
#[cfg(not(windows))]
const TRAY_DARK: &[u8] = include_bytes!("../../public/menu-bar-dark.png");

/// Windows only, ascending: the notification area draws at the small-icon
/// metric, and `tray-icon` builds the HICON at exactly the size we hand it.
/// These are the app icon itself (the same tile as the taskbar and the
/// installer), not the menu-bar mark. Regenerate with `node scripts/gen-win-icons.mjs`.
#[cfg(windows)]
const TRAY_APP_SIZES: [(i32, &[u8]); 4] = [
    (16, include_bytes!("../../public/tray-app-16.png")),
    (20, include_bytes!("../../public/tray-app-20.png")),
    (24, include_bytes!("../../public/tray-app-24.png")),
    (32, include_bytes!("../../public/tray-app-32.png")),
];

fn png_icon(bytes: &'static [u8]) -> Image<'static> {
    Image::from_bytes(bytes).expect("tray icon")
}

/// macOS tints a black template itself. Windows uses the app icon, at the
/// notification area's small-icon size. Linux picks the mark by theme.
pub fn icon_for(app: &AppHandle) -> Image<'static> {
    if cfg!(target_os = "macos") {
        return png_icon(TRAY_LIGHT);
    }
    png_icon(mark_png(is_dark(app)))
}

/// 16px at 100% DPI, 20/24/32 as the display scales. Smallest asset that
/// covers it, so the shell never has to enlarge one. The tile is the app
/// icon, so a light or dark bar gets the same picture.
#[cfg(windows)]
fn mark_png(_dark: bool) -> &'static [u8] {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
    let want = unsafe { GetSystemMetrics(SM_CXSMICON) };
    let pick = TRAY_APP_SIZES
        .iter()
        .find(|(px, _)| *px >= want)
        .or_else(|| TRAY_APP_SIZES.last())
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
    let h2 = handle.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(2));
        refresh(&h2);
    });
}

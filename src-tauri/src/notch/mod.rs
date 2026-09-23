//! The notch: a small black pill welded to the left or right edge of the
//! primary display, one ring per agent showing how much of its limit is gone,
//! and a thin inner arc while that agent is working (white, spinning) or
//! waiting on you (yellow, pulsing). Hovering a ring opens a card with every
//! limit window and the live sessions. The design and behaviour follow
//! Codenotch. The side is a setting; dragging still only moves it along that
//! edge.
//!
//! One transparent, always-on-top, non-activating window, on every platform:
//! - It is click-through except over the pill and the open card. The page
//!   reports those rectangles; a watcher thread follows the system cursor and
//!   switches click-through as it crosses them, feeds the page the cursor's
//!   position for its hover (the window never has focus, and on macOS a
//!   WKWebView without it sees no mouse moves), and closes the card once the
//!   cursor has left (a transparent window's own mouseleave is unreliable).
//! - Dragging moves it along the edge only; the height is kept as a ratio.
//! - macOS makes it a non-activating NSPanel, like the Enhance popup, so it
//!   shows over full-screen apps and never takes focus. Windows and Linux use a
//!   non-focusable window. Wayland does not let apps place their windows, so
//!   there the compositor decides where it sits.

mod cursor_activity;
pub mod hooks;
pub mod sessions;
mod usage;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::window::Color;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::store::now_ms;

pub const LABEL: &str = "notch";
/// Everything the page draws comes in this one event.
pub const EVENT: &str = "notch-state";
/// The main window: open a project or a Settings section.
pub const OPEN_EVENT: &str = "notch-open";

/// The designed page size in CSS px: the 70 px pill on the right plus room for
/// the card and its tail, tall enough for six rings, the menu-bar status and
/// the pill's fillets. Only the pill and card take clicks, so the height is free.
/// The page scales itself by the chosen size.
const NOTCH_W: f64 = 360.0;
const NOTCH_H: f64 = 680.0;
const SNOOZE_MS: u64 = 3_600_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub visible: bool,
    /// Centre of the pill as a share of the display height.
    pub y: f64,
    /// `small`, `medium` or `large`.
    pub size: String,
    /// Screen edge the pill sits on: `left` or `right`.
    pub edge: String,
    /// Where the weekly limit's own ring goes: `off`, `inside` or `outside`.
    pub weekly_ring: String,
    /// Agents that get a cell; empty means every connected one.
    pub agents: Vec<String>,
    /// "Hide for 1 hour" - epoch ms, 0 when not hidden.
    pub snoozed_until: u64,
    /// Collapsed to a tab, like a minimized window. Missing = open.
    #[serde(default)]
    pub minimized: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            // Opt-in: a new always-on-top overlay should not appear on its own after an update.
            visible: false,
            y: 0.5,
            size: "medium".into(),
            edge: "right".into(),
            weekly_ring: "off".into(),
            agents: vec![],
            snoozed_until: 0,
            minimized: false,
        }
    }
}

impl Config {
    /// Unknown values from an older or hand-edited store fall back to the defaults.
    fn normalized(mut self) -> Self {
        if !["small", "medium", "large"].contains(&self.size.as_str()) {
            self.size = "medium".into();
        }
        self.edge = edge_or_right(&self.edge).into();
        if !["off", "inside", "outside"].contains(&self.weekly_ring.as_str()) {
            self.weekly_ring = "off".into();
        }
        self.y = if self.y.is_finite() {
            self.y.clamp(0.0, 1.0)
        } else {
            0.5
        };
        self.agents
            .retain(|a| usage::AGENT_IDS.contains(&a.as_str()));
        self
    }

    pub fn scale(&self) -> f64 {
        match self.size.as_str() {
            "small" => 0.85,
            "large" => 1.2,
            _ => 1.0,
        }
    }

    fn shown(&self) -> bool {
        self.visible && now_ms() >= self.snoozed_until
    }
}

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);
static APP: OnceLock<AppHandle> = OnceLock::new();
/// The page has painted the pill. Until then the window stays hidden so the
/// webview's default white fill never flashes on the screen edge.
static READY: AtomicBool = AtomicBool::new(false);

/// The app handle, once the notch is set up (it is at startup).
pub fn app() -> Option<&'static AppHandle> {
    APP.get()
}

pub fn config() -> Config {
    let mut guard = CONFIG.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .get_or_insert_with(|| {
            serde_json::from_value::<Config>(
                crate::store::read_store()["settings"]["notch"].clone(),
            )
            .unwrap_or_default()
            .normalized()
        })
        .clone()
}

fn save_config(next: Config) -> Result<Config, String> {
    let next = next.normalized();
    let value = serde_json::to_value(&next).map_err(|e| e.to_string())?;
    crate::store::update(|store| {
        store["settings"]["notch"] = value;
        Ok(())
    })?;
    *CONFIG.lock().unwrap_or_else(|e| e.into_inner()) = Some(next.clone());
    Ok(next)
}

/// Whether the notch is on at all - the session engine does nothing otherwise.
pub fn enabled() -> bool {
    config().visible
}

pub fn agent_label(id: &str) -> &'static str {
    match id {
        "copilot" => "Copilot",
        "openprompt" => "OpenPrompt",
        other => crate::acp::agent(other).map(|a| a.label).unwrap_or("Agent"),
    }
}

// ---- what the page draws ----

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    cells: Vec<usage::Cell>,
    sessions: Vec<sessions::Session>,
    config: Config,
    /// Every agent that can have a cell, for the Settings picker.
    roster: Vec<RosterEntry>,
    /// The menu-bar title ("Enhance", "Enhancing…", "Enhanced"…), shown on the notch too.
    menu_bar_status: String,
    /// Enhance, as the tray popup reads it: `{available, busy, draft, source}`.
    enhance: serde_json::Value,
    /// False when IDE monitoring is not granted, so sessions cannot be seen.
    monitoring: bool,
    platform: &'static str,
}

#[derive(Clone, Serialize)]
pub struct RosterEntry {
    id: &'static str,
    label: &'static str,
}

fn snapshot() -> Snapshot {
    let cfg = config();
    let sessions = sessions::snapshot();
    Snapshot {
        cells: usage::cells(&cfg.agents, &sessions),
        sessions,
        config: cfg,
        menu_bar_status: crate::tray::status(),
        enhance: crate::enhance::status(),
        roster: usage::roster()
            .into_iter()
            .map(|id| RosterEntry {
                id,
                label: agent_label(id),
            })
            .collect(),
        monitoring: crate::permissions::granted("ide"),
        platform: std::env::consts::OS,
    }
}

static LAST_SENT: Mutex<String> = Mutex::new(String::new());

/// Push the current state to the page, if it changed since the last push.
pub fn broadcast() {
    let Some(app) = APP.get() else { return };
    if app.get_webview_window(LABEL).is_none() {
        return;
    }
    let snap = snapshot();
    let Ok(body) = serde_json::to_string(&snap) else {
        return;
    };
    {
        let mut last = LAST_SENT.lock().unwrap_or_else(|e| e.into_inner());
        if *last == body {
            return;
        }
        *last = body;
    }
    // Every window: Settings follows the notch too.
    let _ = app.emit(EVENT, snap);
}

fn force_broadcast() {
    LAST_SENT.lock().unwrap_or_else(|e| e.into_inner()).clear();
    broadcast();
}

// ---- the window ----

/// Create the window if needed, then show or hide it to match the settings.
pub fn apply(app: &AppHandle) {
    let cfg = config();
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let app = &handle;
        if cfg.shown() {
            if app.get_webview_window(LABEL).is_none() {
                if let Err(e) = create(app) {
                    crate::commands::log_line(&format!("notch: window failed: {e}"));
                    return;
                }
            }
            place(app);
            if READY.load(Ordering::Relaxed) {
                show(app);
            }
        } else if let Some(w) = app.get_webview_window(LABEL) {
            let _ = w.hide();
            set_hot(vec![], false);
        }
        if !cfg.visible {
            sessions::clear();
        }
        crate::tray::refresh_menu(app);
    });
    force_broadcast();
}

fn create(app: &AppHandle) -> tauri::Result<()> {
    READY.store(false, Ordering::Relaxed);
    let scale = config().scale();
    let builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title("OpenPrompt Notch")
        .inner_size(NOTCH_W * scale, NOTCH_H * scale)
        .decorations(false)
        .transparent(true)
        .background_color(Color(0, 0, 0, 0))
        .initialization_script(
            "document.documentElement.classList.add('notch-root');\
             document.documentElement.style.background='transparent';",
        )
        .shadow(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .focused(false)
        // The panel is never key, so to AppKit every click is a first click
        // on an inactive window; without this it would go to making the
        // window key - which it cannot - and never reach the page.
        .accept_first_mouse(true)
        .visible(false);
    // macOS gets a non-activating panel below instead: a plain window cannot
    // draw over another app's full-screen Space. Windows and Linux windows
    // still get mouse-moved events without focus; on macOS the pointer
    // watcher supplies them (see `feed_pointer`).
    #[cfg(not(target_os = "macos"))]
    let builder = builder.focusable(false);
    // WebView2 paints a window during creation, before `visible(false)` sticks.
    // That frame is a full white screen, then the hide, then the pill. Park it
    // off every monitor until `place` moves it, and keep the layer invisible.
    #[cfg(windows)]
    let builder = builder.position(-32000.0, -32000.0);
    let window = builder.build()?;
    #[cfg(windows)]
    {
        let _ = window.hide();
        crate::platform::windows::conceal_notch(&window);
    }
    window.on_window_event(|event| {
        if let tauri::WindowEvent::ScaleFactorChanged { .. } = event {
            if let Some(app) = APP.get() {
                place(app);
            }
        }
    });

    #[cfg(target_os = "macos")]
    #[allow(deprecated)] // the plugin re-exports the old cocoa crate
    {
        use tauri_nspanel::cocoa::appkit::NSWindowCollectionBehavior;
        use tauri_nspanel::WebviewWindowExt;
        let panel = window.to_panel()?;
        #[allow(non_upper_case_globals)]
        const NSWindowStyleMaskNonactivatingPanel: i32 = 1 << 7;
        panel.set_style_mask(NSWindowStyleMaskNonactivatingPanel);
        panel.set_level(25); // NSStatusWindowLevel - above full-screen apps
        panel.set_hides_on_deactivate(false);
        panel.set_has_shadow(false);
        panel.set_accepts_mouse_moved_events(true);
        panel.set_collection_behaviour(
            NSWindowCollectionBehavior::NSWindowCollectionBehaviorCanJoinAllSpaces
                | NSWindowCollectionBehavior::NSWindowCollectionBehaviorStationary
                | NSWindowCollectionBehavior::NSWindowCollectionBehaviorFullScreenAuxiliary,
        );
        // A click on the notch must leave the keyboard where it was: the
        // Enhance write-back types into the IDE right after.
        crate::platform::macos::appkit::deny_key_window(&window);
    }
    let _ = window.set_background_color(Some(Color(0, 0, 0, 0)));
    schedule_show_fallback(app);
    Ok(())
}

/// If the page never signals ready (a stuck load), show anyway so the notch
/// is not missing. Two seconds is past a normal first paint.
fn schedule_show_fallback(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(2));
        if READY.swap(true, Ordering::Relaxed) {
            return;
        }
        if !config().shown() {
            return;
        }
        let shown = app.clone();
        let _ = app.run_on_main_thread(move || {
            place(&shown);
            show(&shown);
        });
    });
}

/// The React notch page has applied its transparent styles and painted.
#[tauri::command]
pub fn notch_ready(app: AppHandle) {
    if READY.swap(true, Ordering::Relaxed) {
        return;
    }
    if !config().shown() {
        return;
    }
    let shown = app.clone();
    let _ = app.run_on_main_thread(move || {
        place(&shown);
        show(&shown);
    });
}

fn show(app: &AppHandle) {
    let Some(w) = app.get_webview_window(LABEL) else {
        return;
    };
    #[cfg(target_os = "macos")]
    {
        use tauri_nspanel::ManagerExt;
        if let Ok(panel) = app.get_webview_panel(LABEL) {
            panel.order_front_regardless();
            return;
        }
    }
    let _ = w.show();
    // tao rewrites the extended style as it shows the window, which drops the
    // invisible layer. Put the pill's alpha back before the next paint.
    #[cfg(windows)]
    crate::platform::windows::reveal_notch(&w);
}

fn edge_or_right(edge: &str) -> &'static str {
    if edge == "left" {
        "left"
    } else {
        "right"
    }
}

/// The display the notch pins to, in physical pixels: its full width for the
/// edges, and the work area's vertical span so a menu bar or dock never
/// covers the rings.
#[derive(Debug, Clone, Copy)]
struct Screen {
    x: i32,
    width: i32,
    work_top: i32,
    work_height: i32,
    /// The OS scale factor, so CSS px become physical px.
    scale: f64,
}

impl Screen {
    /// Top-left of a `ww`×`wh` window: flush with `edge`, centred at `y`
    /// along the work area.
    fn edge_origin(&self, ww: i32, wh: i32, y: f64, edge: &str) -> (i32, i32) {
        let y =
            (self.work_top as f64 + self.work_height as f64 * y - wh as f64 / 2.0).round() as i32;
        let y = y.clamp(
            self.work_top,
            self.work_top + (self.work_height - wh).max(0),
        );
        let x = if edge == "left" {
            self.x
        } else {
            self.x + self.width - ww
        };
        (x, y)
    }

    /// Physical size and top-left for the chosen notch `scale`. Uses the
    /// *target* size, not a measured outer size, so Small/Large stay on the
    /// centre of the edge instead of jumping as if they were still Medium.
    /// Never taller than the work area.
    fn place_frame(&self, scale: f64, y: f64, edge: &str) -> (i32, i32, u32, u32) {
        let px =
            |css: f64, max: i32| ((css * scale * self.scale).round() as i32).clamp(1, max.max(1));
        let ww = px(NOTCH_W, self.width);
        let wh = px(NOTCH_H, self.work_height);
        let (x, y) = self.edge_origin(ww, wh, y, edge);
        (x, y, ww as u32, wh as u32)
    }
}

/// Pin the window to the chosen edge of the primary display, at the saved height.
fn place(app: &AppHandle) {
    let Some(w) = app.get_webview_window(LABEL) else {
        return;
    };
    let Ok(Some(mon)) = w.primary_monitor() else {
        return;
    };
    let cfg = config();
    let area = mon.work_area();
    let screen = Screen {
        x: mon.position().x,
        width: mon.size().width as i32,
        work_top: area.position.y,
        work_height: area.size.height as i32,
        scale: mon.scale_factor(),
    };
    let (x, y, ww, wh) = screen.place_frame(cfg.scale(), cfg.y, edge_or_right(&cfg.edge));
    let _ = w.set_size(tauri::PhysicalSize::new(ww, wh));
    let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
}

// ---- click-through and hover ----

/// Hot rectangles in physical pixels relative to the window: the pill, and the
/// card and its tail while open. Empty means click-through everywhere.
static HOT: Mutex<Vec<[f64; 4]>> = Mutex::new(Vec::new());
static EXPANDED: AtomicBool = AtomicBool::new(false);
static DRAGGING: AtomicBool = AtomicBool::new(false);

fn set_hot(rects: Vec<[f64; 4]>, expanded: bool) {
    *HOT.lock().unwrap_or_else(|e| e.into_inner()) = rects;
    EXPANDED.store(expanded, Ordering::Relaxed);
}

/// Slack around each rectangle: the cursor is sampled on a timer, so it has to
/// count as arrived a little early or a quick click goes to the app behind.
const HOT_PAD: f64 = 10.0;
const WATCH_MS: u64 = 50;
/// How long the cursor has to be away before the card closes.
const LEAVE_MS: u64 = 300;

fn cursor_in_hot(rects: &[[f64; 4]], x: f64, y: f64, window: Option<(f64, f64)>) -> bool {
    if rects.is_empty() {
        return false;
    }
    if let Some((w, h)) = window {
        if x < 0.0 || y < 0.0 || x >= w || y >= h {
            return false;
        }
    }
    let within = |r: &[f64; 4], pad: f64| {
        x >= r[0] - pad && y >= r[1] - pad && x < r[0] + r[2] + pad && y < r[1] + r[3] + pad
    };
    if rects.iter().any(|r| within(r, HOT_PAD)) {
        return true;
    }
    // The gap between the pill and the card counts as inside.
    if rects.len() > 1 {
        let x0 = rects.iter().map(|r| r[0]).fold(f64::MAX, f64::min);
        let y0 = rects.iter().map(|r| r[1]).fold(f64::MAX, f64::min);
        let x1 = rects.iter().map(|r| r[0] + r[2]).fold(f64::MIN, f64::max);
        let y1 = rects.iter().map(|r| r[1] + r[3]).fold(f64::MIN, f64::max);
        return within(&[x0, y0, x1 - x0, y1 - y0], 0.0);
    }
    false
}

/// Let clicks through the window, or take them back.
///
/// Windows does not go through tao: its overlay styles need a layer with
/// attributes, and tao's toggle leaves the window invisible without them. See
/// [`crate::platform::windows::set_click_through`].
fn set_click_through(w: &tauri::WebviewWindow, ignore: bool) {
    #[cfg(windows)]
    crate::platform::windows::set_click_through(w, ignore);
    #[cfg(not(windows))]
    let _ = w.set_ignore_cursor_events(ignore);
}

/// Where the cursor is over the window, in CSS px: `[x, y]`.
const POINTER_EVENT: &str = "notch-pointer";

fn spawn_pointer_watch(app: AppHandle) {
    std::thread::spawn(move || {
        let need = (LEAVE_MS / WATCH_MS).max(1);
        let mut away = 0u64;
        let mut click_through: Option<bool> = None;
        let mut fed: Option<(f64, f64)> = None;
        loop {
            std::thread::sleep(Duration::from_millis(WATCH_MS));
            let Some(w) = app.get_webview_window(LABEL) else {
                click_through = None;
                continue;
            };
            if !w.is_visible().unwrap_or(false) || DRAGGING.load(Ordering::Relaxed) {
                continue;
            }
            // No cursor position (Wayland): leave the window clickable, so the
            // pill still works and the page's own hover events decide the card.
            let (Ok(pos), Ok(cur)) = (w.outer_position(), app.cursor_position()) else {
                if click_through != Some(false) {
                    set_click_through(&w, false);
                    click_through = Some(false);
                }
                continue;
            };
            let rects = HOT.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let size = w
                .outer_size()
                .ok()
                .map(|s| (s.width as f64, s.height as f64));
            let (x, y) = (cur.x - pos.x as f64, cur.y - pos.y as f64);
            let inside = cursor_in_hot(&rects, x, y, size);
            // Windows re-asserts every tick rather than on the change: tao
            // rewrites the extended style from its own flags whenever it
            // touches the window, dropping the overlay bits, and a cached
            // "already applied" would never put them back.
            if click_through != Some(!inside) || cfg!(windows) {
                set_click_through(&w, !inside);
                click_through = Some(!inside);
            }
            feed_pointer(&app, &w, x, y, size, &mut fed);
            if !EXPANDED.load(Ordering::Relaxed) || inside {
                away = 0;
                continue;
            }
            away += 1;
            if away >= need {
                away = 0;
                EXPANDED.store(false, Ordering::Relaxed);
                let _ = app.emit_to(LABEL, "notch-pointer-left", ());
            }
        }
    });
}

/// Hand the page the cursor's position while it is over the window, and once
/// more as it leaves, so its geometry hover has points to work from.
///
/// The page's own mousemove is not enough. On macOS the panel can never become
/// key (see [`create`]), and WKWebView only tracks the mouse inside a key
/// window: it gets the clicks and none of the hover, so no ring ever opened its
/// card and Enhance never showed its buttons. The watcher already follows the
/// cursor for click-through; this passes the same points on, in CSS px.
fn feed_pointer(
    app: &AppHandle,
    w: &tauri::WebviewWindow,
    x: f64,
    y: f64,
    size: Option<(f64, f64)>,
    fed: &mut Option<(f64, f64)>,
) {
    let over = size.is_some_and(|(sw, sh)| x >= 0.0 && y >= 0.0 && x < sw && y < sh);
    match (over, *fed) {
        // Nowhere near: nothing to say.
        (false, None) => return,
        // Just left: one last point, so the page starts its hide grace as it
        // would on its own mouseout.
        (false, Some(_)) => *fed = None,
        (true, Some(last)) if last == (x, y) => return,
        (true, _) => *fed = Some((x, y)),
    }
    let k = w.scale_factor().unwrap_or(1.0);
    let _ = app.emit_to(LABEL, POINTER_EVENT, [x / k, y / k]);
}

// ---- dragging along the edge ----

/// Is the left button still down? Windows and macOS can say; Linux cannot
/// without an X connection, so there the page's mouseup ends the drag.
fn left_button_down() -> Option<bool> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
        // SAFETY: a plain query of the async key state.
        let state = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) };
        Some((state as u16 & 0x8000) != 0)
    }
    #[cfg(target_os = "macos")]
    {
        #[link(name = "CoreGraphics", kind = "framework")]
        extern "C" {
            fn CGEventSourceButtonState(state_id: i32, button: u32) -> bool;
        }
        // kCGEventSourceStateCombinedSessionState, kCGMouseButtonLeft
        // SAFETY: reads the session's button state; no pointers involved.
        Some(unsafe { CGEventSourceButtonState(0, 0) })
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        None
    }
}

/// Longest a drag can run with no release the platform can report.
const DRAG_MAX_MS: u64 = 30_000;

#[tauri::command]
pub fn notch_drag_begin(app: AppHandle) {
    if DRAGGING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let finish = |moved: Option<f64>| {
            if let Some(ratio) = moved {
                let mut cfg = config();
                cfg.y = ratio;
                let _ = save_config(cfg);
            }
            DRAGGING.store(false, Ordering::SeqCst);
            let _ = app.emit_to(LABEL, "notch-drag-end", ());
        };
        let Some(w) = app.get_webview_window(LABEL) else {
            return finish(None);
        };
        let (Ok(start_cur), Ok(start_pos), Ok(size), Ok(Some(mon))) = (
            app.cursor_position(),
            w.outer_position(),
            w.outer_size(),
            w.primary_monitor(),
        ) else {
            return finish(None);
        };
        let area = mon.work_area();
        let (top, height) = (area.position.y, area.size.height as i32);
        let wh = size.height as i32;
        let ww = size.width as i32;
        let x = if edge_or_right(&config().edge) == "left" {
            mon.position().x
        } else {
            mon.position().x + mon.size().width as i32 - ww
        };
        let (lo, hi) = (top, top + (height - wh).max(0));
        let started = now_ms();
        let mut last_y = start_pos.y;
        let mut moved = false;
        while DRAGGING.load(Ordering::SeqCst)
            && left_button_down() != Some(false)
            && now_ms().saturating_sub(started) < DRAG_MAX_MS
        {
            let Ok(cur) = app.cursor_position() else {
                break;
            };
            let y = ((start_pos.y as f64) + (cur.y - start_cur.y)).round() as i32;
            let y = y.clamp(lo, hi);
            if y != last_y {
                last_y = y;
                moved = true;
                let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        let ratio = ((last_y + wh / 2 - top) as f64 / height.max(1) as f64).clamp(0.0, 1.0);
        finish(moved.then_some(ratio));
    });
}

/// The page saw the button come up - the only signal Linux has.
#[tauri::command]
pub fn notch_drag_end() {
    DRAGGING.store(false, Ordering::SeqCst);
}

// ---- commands ----

#[tauri::command]
pub fn notch_state() -> Snapshot {
    snapshot()
}

#[tauri::command]
pub fn notch_get_config() -> Config {
    config()
}

/// Save the whole config and put it into effect.
#[tauri::command]
pub fn notch_set_config(app: AppHandle, config: Config) -> Result<Config, String> {
    let before = self::config();
    let mut next = config;
    // Switching the notch on again ends any "hide for an hour".
    if next.visible && !before.visible {
        next.snoozed_until = 0;
    }
    // A size pick is meant to show the full pill at that size, not the tab.
    if next.size != before.size {
        next.minimized = false;
    }
    let saved = save_config(next)?;
    if saved.visible && !before.visible {
        spawn_usage_poll_once(true);
    }
    apply(&app);
    Ok(saved)
}

#[tauri::command]
pub fn notch_set_hot(rects: Vec<[f64; 4]>, expanded: bool, provider: Option<String>) {
    set_hot(rects, expanded);
    // Looking at a card for a moment acknowledges the finished sessions it lists.
    if let Some(p) = provider.filter(|_| expanded) {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1_500));
            if EXPANDED.load(Ordering::Relaxed) && sessions::acknowledge(&p) {
                broadcast();
            }
        });
    }
}

#[tauri::command(async)]
pub fn notch_refresh() {
    if usage::poll(true) {
        broadcast();
    }
    force_broadcast();
}

/// Whether OpenPrompt's Claude Code hooks are in `~/.claude/settings.json`.
#[tauri::command(async)]
pub fn notch_hooks_installed() -> bool {
    hooks::is_installed()
}

#[tauri::command(async)]
pub fn notch_set_hooks(on: bool) -> Result<bool, String> {
    hooks::set_installed(on)
}

#[tauri::command]
pub fn notch_dismiss(id: String) {
    if sessions::dismiss(&id) {
        broadcast();
    }
}

/// A click on a session row, or a menu item that opens the app.
#[tauri::command]
pub fn notch_open(app: AppHandle, project_id: Option<String>, section: Option<String>) {
    crate::show_main_window(&app);
    let payload = serde_json::json!({ "projectId": project_id, "section": section });
    let _ = app.emit_to("main", OPEN_EVENT, payload);
}

#[tauri::command]
pub fn notch_menu(app: AppHandle) {
    let Some(w) = app.get_webview_window(LABEL) else {
        return;
    };
    let cfg = config();
    let size = cfg.size.as_str();
    let check = |id: &str, text: &str, on: bool| {
        tauri::menu::CheckMenuItem::with_id(&app, id, text, true, on, None::<&str>)
    };
    let menu = (|| {
        let min = check("notch:min", "Min", size == "small")?;
        let mid = check(
            "notch:medium",
            "Medium",
            size == "medium" || !["small", "large"].contains(&size),
        )?;
        let max = check("notch:max", "Max", size == "large")?;
        tauri::menu::MenuBuilder::new(&app)
            .text("notch:open", "Open OpenPrompt")
            .text("notch:refresh", "Refresh usage now")
            .text("notch:settings", "Notch settings…")
            .separator()
            .item(&min)
            .item(&mid)
            .item(&max)
            .separator()
            .text("notch:snooze", "Hide for 1 hour")
            .text("notch:hide", "Hide notch")
            .separator()
            .text("notch:quit", "Quit OpenPrompt")
            .build()
    })();
    if let Ok(menu) = menu {
        let _ = w.popup_menu(&menu);
    }
}

/// Menu items from the notch's right-click menu and the tray.
pub fn on_menu(app: &AppHandle, id: &str) -> bool {
    match id {
        "notch:open" => crate::show_main_window(app),
        "notch:refresh" => {
            std::thread::spawn(notch_refresh);
        }
        "notch:settings" => notch_open(app.clone(), None, Some("notch".into())),
        "notch:snooze" => {
            let mut cfg = config();
            cfg.snoozed_until = now_ms() + SNOOZE_MS;
            if save_config(cfg).is_ok() {
                apply(app);
            }
        }
        "notch:hide" | "notch:toggle" => {
            let mut cfg = config();
            cfg.visible = id == "notch:toggle" && !cfg.visible;
            cfg.snoozed_until = 0;
            let turned_on = cfg.visible;
            if save_config(cfg).is_ok() {
                if turned_on {
                    spawn_usage_poll_once(true);
                }
                apply(app);
            }
        }
        "notch:left" | "notch:right" => {
            let edge = if id == "notch:left" { "left" } else { "right" };
            let mut cfg = config();
            if cfg.edge != edge {
                cfg.edge = edge.into();
                if save_config(cfg).is_ok() {
                    apply(app);
                }
            }
        }
        "notch:min" | "notch:medium" | "notch:max" => {
            let size = match id {
                "notch:min" => "small",
                "notch:max" => "large",
                _ => "medium",
            };
            let mut cfg = config();
            if cfg.size != size || cfg.minimized {
                cfg.size = size.into();
                cfg.minimized = false;
                if save_config(cfg).is_ok() {
                    apply(app);
                }
            }
        }
        "notch:quit" => app.exit(0),
        _ => return false,
    }
    true
}

// ---- background work ----

fn spawn_usage_poll_once(refresh: bool) {
    std::thread::spawn(move || {
        if usage::poll(refresh) {
            broadcast();
        }
    });
}

/// Start the notch: its threads always run, the window only while it is on.
pub fn setup(app: &AppHandle) {
    let _ = APP.set(app.clone());
    let handle = app.clone();
    app.on_menu_event(move |app, event| {
        on_menu(app, event.id().as_ref());
    });
    spawn_pointer_watch(handle.clone());
    hooks::spawn();
    std::thread::spawn(hooks::ensure_installed);

    // Usage: every minute while on; the gateway caches provider reads for five.
    std::thread::spawn(|| loop {
        if enabled() && usage::poll(false) {
            broadcast();
        }
        std::thread::sleep(Duration::from_secs(60));
    });

    // Sessions settle, "hide for an hour" ends, resets and ages move on.
    let ticker = handle.clone();
    std::thread::spawn(move || {
        let mut n = 0u64;
        loop {
            std::thread::sleep(Duration::from_secs(1));
            n += 1;
            let cfg = config();
            if !cfg.visible {
                continue;
            }
            if cfg.snoozed_until != 0 && now_ms() >= cfg.snoozed_until {
                let mut next = cfg.clone();
                next.snoozed_until = 0;
                if save_config(next).is_ok() {
                    apply(&ticker);
                }
            }
            if sessions::tick() || cursor_activity::changed() || n.is_multiple_of(30) {
                broadcast();
            }
        }
    });

    apply(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    const PILL: [f64; 4] = [405.0, 183.5, 105.0, 323.0];
    const CARD: [f64; 4] = [21.0, 142.5, 369.0, 262.0];
    const WINDOW: Option<(f64, f64)> = Some((510.0, 690.0));

    #[test]
    fn nothing_is_hot_before_the_page_reports() {
        assert!(!cursor_in_hot(&[], 450.0, 300.0, WINDOW));
    }

    #[test]
    fn only_the_pill_is_hot_while_the_card_is_closed() {
        assert!(cursor_in_hot(&[PILL], 450.0, 300.0, WINDOW));
        assert!(!cursor_in_hot(&[PILL], 100.0, 250.0, WINDOW));
        assert!(cursor_in_hot(&[PILL, CARD], 100.0, 250.0, WINDOW));
    }

    #[test]
    fn the_pad_reaches_slightly_past_the_pill() {
        assert!(cursor_in_hot(
            &[PILL],
            PILL[0] - HOT_PAD + 1.0,
            300.0,
            WINDOW
        ));
        assert!(!cursor_in_hot(
            &[PILL],
            PILL[0] - HOT_PAD - 1.0,
            300.0,
            WINDOW
        ));
    }

    #[test]
    fn the_gap_between_pill_and_card_is_bridged() {
        let far_a = [0.0, 0.0, 50.0, 50.0];
        let far_b = [200.0, 0.0, 50.0, 50.0];
        assert!(cursor_in_hot(&[far_a, far_b], 125.0, 25.0, None));
        assert!(!cursor_in_hot(&[far_a], 125.0, 25.0, None));
    }

    #[test]
    fn a_cursor_off_the_window_is_never_hot() {
        assert!(!cursor_in_hot(&[PILL], 515.0, 300.0, WINDOW));
        assert!(!cursor_in_hot(&[PILL], 450.0, -5.0, WINDOW));
    }

    #[test]
    fn a_stored_config_is_cleaned_up() {
        let raw = serde_json::json!({ "visible": true, "size": "huge", "weeklyRing": "sideways",
            "edge": "top", "y": 7.0, "agents": ["claude", "nope"] });
        let cfg = serde_json::from_value::<Config>(raw).unwrap().normalized();
        assert!(cfg.visible);
        assert_eq!(cfg.size, "medium");
        assert_eq!(cfg.weekly_ring, "off");
        assert_eq!(cfg.edge, "right");
        assert_eq!(cfg.y, 1.0);
        assert_eq!(cfg.agents, vec!["claude".to_string()]);
        assert!(!cfg.minimized);
        assert!(!Config::default().visible, "opt-in");
        assert_eq!(Config::default().edge, "right");
    }

    /// A 1920-wide display at x=100 whose menu bar takes the top 50 px.
    fn screen(work_height: i32) -> Screen {
        Screen {
            x: 100,
            width: 1920,
            work_top: 50,
            work_height,
            scale: 1.0,
        }
    }

    #[test]
    fn the_window_sits_on_the_chosen_edge() {
        let (rx, ry) = screen(1030).edge_origin(360, 680, 0.5, "right");
        let (lx, ly) = screen(1030).edge_origin(360, 680, 0.5, "left");
        assert_eq!(rx, 100 + 1920 - 360);
        assert_eq!(lx, 100);
        assert_eq!(ry, ly);
        assert_eq!(edge_or_right("left"), "left");
        assert_eq!(edge_or_right("bottom"), "right");
    }

    fn centre(y: i32, h: u32) -> i32 {
        y + h as i32 / 2
    }

    #[test]
    fn changing_size_keeps_the_notch_on_the_centre_of_the_edge() {
        // A stale outer_size after set_size used to pin Small/Large as if they
        // were still Medium, so the pill jumped off the middle of the side.
        let frame = |scale: f64| screen(1030).place_frame(scale, 0.5, "right");
        let (x_m, y_m, w_m, h_m) = frame(1.0);
        let (x_l, y_l, w_l, h_l) = frame(1.2);
        let (x_s, y_s, w_s, h_s) = frame(0.85);
        assert_eq!(x_m, 100 + 1920 - w_m as i32);
        assert_eq!(x_l, 100 + 1920 - w_l as i32);
        assert_eq!(x_s, 100 + 1920 - w_s as i32);
        assert_eq!(centre(y_m, h_m), centre(y_l, h_l));
        assert_eq!(centre(y_m, h_m), centre(y_s, h_s));
        let left = screen(1030).place_frame(1.2, 0.5, "left");
        assert_eq!(left.0, 100);
        assert_eq!(centre(left.1, left.3), centre(y_m, h_m));
    }

    #[test]
    fn a_notch_taller_than_the_work_area_still_fills_its_centre() {
        let (_, y, _, h) = screen(700).place_frame(1.2, 0.5, "right");
        assert_eq!(h, 700);
        assert_eq!(y, 50);
        assert_eq!(centre(y, h), 50 + 350);
    }

    /// Retina: the CSS size doubles in physical pixels, the centre does not move.
    #[test]
    fn the_os_scale_factor_sizes_the_window_in_physical_pixels() {
        let mut retina = screen(1030);
        retina.scale = 2.0;
        let (_, _, w1, h1) = screen(1030).place_frame(1.0, 0.5, "right");
        let (_, y2, w2, h2) = retina.place_frame(1.0, 0.5, "right");
        assert_eq!(w2, w1 * 2);
        assert_eq!(h2, 1030, "clamped to the work area");
        assert_eq!(centre(y2, h2), 50 + 515);
        assert!(h1 < h2);
    }
}

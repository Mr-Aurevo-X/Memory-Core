//! System tray (notification area), global shortcut, compact/full toggle,
//! click-through, launch at startup, close-to-tray,
//! memory of the compact mode position/size and a visibility signal for low resource use.

use crate::cli::Launch;
use crate::commands::{update_settings, Bounds};
use crate::live::{log, Live};
use serde::Serialize;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::Duration;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewWindow, Window, WindowEvent};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_global_shortcut::GlobalShortcutExt;

pub const FULL: &str = "full";
pub const COMPACT: &str = "compact";
/// Argument passed by the startup launch: open straight in compact mode.
pub const COMPACT_ARG: &str = "--compact";
const BOUNDS_DEBOUNCE: Duration = Duration::from_millis(500);
const MIN_SAVED_SIDE: u32 = 100;
const CORNER_MARGIN: f64 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Full,
    Compact,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            FULL => Some(Mode::Full),
            COMPACT => Some(Mode::Compact),
            _ => None,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Mode::Full => FULL,
            Mode::Compact => COMPACT,
        }
    }
    fn other(self) -> Mode {
        match self {
            Mode::Full => Mode::Compact,
            Mode::Compact => Mode::Full,
        }
    }
}

struct TrayItems {
    mode: MenuItem<tauri::Wry>,
    click_through: CheckMenuItem<tauri::Wry>,
    autostart: CheckMenuItem<tauri::Wry>,
}

/// Native UI state, managed by Tauri.
pub struct Ui {
    mode: Mutex<Mode>,
    items: Mutex<Option<TrayItems>>,
    bounds_tx: Mutex<Sender<Bounds>>,
}

#[derive(Clone, Serialize)]
struct VisibilityDto<'a> {
    label: &'a str,
    visible: bool,
}

// ---------------------------------------------------------------- placement (pure, tested)

/// Screen rectangle in physical pixels (a monitor's work area).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

fn overlap(a: &Rect, b: &Bounds) -> i64 {
    let w = (a.x as i64 + a.width as i64).min(b.x as i64 + b.width as i64) - (a.x as i64).max(b.x as i64);
    let h = (a.y as i64 + a.height as i64).min(b.y as i64 + b.height as i64) - (a.y as i64).max(b.y as i64);
    if w > 0 && h > 0 {
        w * h
    } else {
        0
    }
}

fn clamp_into(b: Bounds, m: &Rect) -> Bounds {
    let width = b.width.min(m.width);
    let height = b.height.min(m.height);
    let max_x = m.x as i64 + m.width as i64 - width as i64;
    let max_y = m.y as i64 + m.height as i64 - height as i64;
    Bounds {
        x: (b.x as i64).clamp(m.x as i64, max_x) as i32,
        y: (b.y as i64).clamp(m.y as i64, max_y) as i32,
        width,
        height,
    }
}

/// Where to place the compact window. Remembered position: pulled fully inside the monitor
/// it overlaps most. Otherwise (nothing remembered, or monitor unplugged): bottom-right corner
/// of the primary monitor, with `size` and a margin. `None` when no monitor is known.
pub fn compact_placement(
    saved: Option<Bounds>,
    monitors: &[Rect],
    primary: Option<Rect>,
    size: (u32, u32),
    margin: u32,
) -> Option<Bounds> {
    if let Some(b) = saved {
        let best = monitors.iter().map(|m| (overlap(m, &b), m)).filter(|(a, _)| *a > 0).max_by_key(|(a, _)| *a);
        if let Some((_, m)) = best {
            return Some(clamp_into(b, m));
        }
    }
    let m = primary.or_else(|| monitors.first().copied())?;
    let corner = Bounds {
        x: m.x + m.width as i32 - size.0 as i32 - margin as i32,
        y: m.y + m.height as i32 - size.1 as i32 - margin as i32,
        width: size.0,
        height: size.1,
    };
    Some(clamp_into(corner, &m))
}

// ---------------------------------------------------------------- windows

fn window(app: &AppHandle, mode: Mode) -> Option<WebviewWindow> {
    app.get_webview_window(mode.label())
}

fn live(app: &AppHandle) -> Live {
    app.state::<Live>().inner().clone()
}

fn ui(app: &AppHandle) -> tauri::State<'_, Ui> {
    app.state::<Ui>()
}

pub fn current_mode(app: &AppHandle) -> Mode {
    *ui(app).mode.lock().unwrap_or_else(|p| p.into_inner())
}

/// Pages pause their engine when their window is not visible.
fn emit_visibility(app: &AppHandle, label: &str, visible: bool) {
    let _ = app.emit("mem://visibility", VisibilityDto { label, visible });
}

fn work_area(m: &tauri::Monitor) -> Rect {
    let wa = m.work_area();
    Rect { x: wa.position.x, y: wa.position.y, width: wa.size.width, height: wa.size.height }
}

fn place_compact(app: &AppHandle, w: &WebviewWindow) {
    let saved = live(app).lock().settings.compact_bounds;
    let monitors: Vec<Rect> = w.available_monitors().unwrap_or_default().iter().map(work_area).collect();
    let primary = w.primary_monitor().ok().flatten().map(|m| work_area(&m));
    let size = w.outer_size().map(|s| (s.width, s.height)).unwrap_or((360, 360));
    let margin = (CORNER_MARGIN * w.scale_factor().unwrap_or(1.0)).round() as u32;
    if let Some(b) = compact_placement(saved, &monitors, primary, size, margin) {
        let _ = w.set_size(PhysicalSize::new(b.width, b.height));
        let _ = w.set_position(PhysicalPosition::new(b.x, b.y));
    }
}

/// Shows the `mode` window, hides the other.
pub fn show_mode(app: &AppHandle, mode: Mode) {
    let (Some(show), Some(hide)) = (window(app, mode), window(app, mode.other())) else {
        return;
    };
    if mode == Mode::Compact {
        place_compact(app, &show);
        let on = live(app).lock().settings.click_through;
        let _ = show.set_ignore_cursor_events(on);
    }
    let _ = show.unminimize();
    let _ = show.show();
    if mode == Mode::Full {
        let _ = show.set_focus(); // the screen corner does not steal focus
    }
    let _ = hide.hide();
    if mode == Mode::Compact {
        record_compact_bounds(app); // position possibly corrected by the placement
    }
    emit_visibility(app, mode.label(), true);
    emit_visibility(app, mode.other().label(), false);
    *ui(app).mode.lock().unwrap_or_else(|p| p.into_inner()) = mode;
    if let Some(items) = ui(app).items.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        let _ = items.mode.set_text(mode_item_text(mode));
    }
}

fn mode_item_text(current: Mode) -> &'static str {
    match current {
        Mode::Full => "Compact mode",
        Mode::Compact => "Full mode",
    }
}

pub fn toggle_mode(app: &AppHandle) {
    show_mode(app, current_mode(app).other());
}

/// Show / Hide: hides the current mode's window if it is visible, otherwise shows it.
pub fn toggle_visibility(app: &AppHandle) {
    let mode = current_mode(app);
    let Some(w) = window(app, mode) else { return };
    let shown = w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false);
    if shown {
        let _ = w.hide();
        emit_visibility(app, mode.label(), false);
    } else {
        show_mode(app, mode);
    }
}

pub fn set_click_through(app: &AppHandle, on: bool) {
    if let Some(w) = window(app, Mode::Compact) {
        if let Err(e) = w.set_ignore_cursor_events(on) {
            log(&format!("click-through not applied: {e}"));
        }
    }
    if let Err(e) = update_settings(&live(app), |s| s.click_through = on) {
        log(&e);
    }
    if let Some(items) = ui(app).items.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        let _ = items.click_through.set_checked(on);
    }
}

pub fn set_autostart(app: &AppHandle, on: bool) {
    let manager = app.autolaunch();
    let result = if on { manager.enable() } else { manager.disable() };
    if let Err(e) = result {
        log(&format!("launch at startup not changed: {e}"));
    }
    let actual = manager.is_enabled().unwrap_or(false);
    if let Err(e) = update_settings(&live(app), |s| s.autostart = actual) {
        log(&e);
    }
    if let Some(items) = ui(app).items.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        let _ = items.autostart.set_checked(actual);
    }
}

/// Hooks are never installed from the tray: we open full mode,
/// which shows its usual confirmation.
pub fn ask_hooks(app: &AppHandle) {
    show_mode(app, Mode::Full);
    let _ = app.emit_to(FULL, "mem://ask-hooks", ());
}

/// Tray "Open in browser": starts browser mode on the launch port if needed, opens the page.
fn open_in_browser(app: &AppHandle) {
    let port = app.try_state::<Launch>().map(|l| l.port).unwrap_or(crate::web::DEFAULT_PORT);
    if let Err(e) = crate::web::serve_and_open(app, port, true) {
        log(&e);
    }
}

/// Global shortcut: first turns off click-through if active, then toggles the mode.
pub fn on_shortcut(app: &AppHandle) {
    if current_mode(app) == Mode::Compact && live(app).lock().settings.click_through {
        set_click_through(app, false);
    }
    toggle_mode(app);
}

// ---------------------------------------------------------------- window events

fn record_compact_bounds(app: &AppHandle) {
    let Some(w) = window(app, Mode::Compact) else { return };
    if !w.is_visible().unwrap_or(false) || w.is_minimized().unwrap_or(false) {
        return;
    }
    let (Ok(pos), Ok(size)) = (w.outer_position(), w.outer_size()) else { return };
    if size.width < MIN_SAVED_SIDE || size.height < MIN_SAVED_SIDE {
        return;
    }
    let b = Bounds { x: pos.x, y: pos.y, width: size.width, height: size.height };
    let _ = ui(app).bounds_tx.lock().unwrap_or_else(|p| p.into_inner()).send(b);
}

pub fn on_window_event(w: &Window, event: &WindowEvent) {
    let app = w.app_handle();
    if app.try_state::<Ui>().is_none() {
        return; // before `setup` has finished
    }
    match event {
        // Closing (button, Alt+F4) hides to the tray; "Quit" really exits.
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            let _ = w.hide();
            emit_visibility(app, w.label(), false);
        }
        WindowEvent::Resized(size) => {
            let visible = size.width > 0
                && size.height > 0
                && w.is_visible().unwrap_or(false)
                && !w.is_minimized().unwrap_or(false);
            emit_visibility(app, w.label(), visible);
            if w.label() == COMPACT {
                record_compact_bounds(app);
            }
        }
        WindowEvent::Moved(_) if w.label() == COMPACT => record_compact_bounds(app),
        _ => {}
    }
}

/// Saves the last position received 500 ms after a move/resize ends.
fn start_bounds_saver(live: Live) -> Sender<Bounds> {
    let (tx, rx) = channel::<Bounds>();
    let _ = std::thread::Builder::new().name("memcore-bounds".into()).spawn(move || {
        while let Ok(mut b) = rx.recv() {
            loop {
                match rx.recv_timeout(BOUNDS_DEBOUNCE) {
                    Ok(next) => b = next,
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            if live.lock().settings.compact_bounds == Some(b) {
                continue;
            }
            if let Err(e) = update_settings(&live, |s| s.compact_bounds = Some(b)) {
                log(&e);
            }
        }
    });
    tx
}

// ---------------------------------------------------------------- setup

/// Click-through stays active at startup only if there is a way out: through the icon
/// (tray) or the global shortcut.
pub fn keep_click_through(stored: bool, tray_ok: bool, shortcut_ok: bool) -> bool {
    stored && tray_ok && shortcut_ok
}

/// Linux: the tray goes through libayatana-appindicator3 (or libappindicator3), loaded at run time;
/// without it Tauri panics. Probe it first so a missing library only costs the icon.
#[cfg(target_os = "linux")]
fn tray_library_available() -> bool {
    use std::ffi::{c_char, c_int, c_void, CString};
    extern "C" {
        fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }
    const RTLD_LAZY: c_int = 1;
    ["libayatana-appindicator3.so.1", "libappindicator3.so.1", "libayatana-appindicator3.so", "libappindicator3.so"]
        .iter()
        .any(|name| {
            let c = CString::new(*name).expect("no NUL");
            // SAFETY: `c` is a valid NUL-terminated string; the handle is closed right away.
            let h = unsafe { dlopen(c.as_ptr(), RTLD_LAZY) };
            if h.is_null() {
                return false;
            }
            unsafe { dlclose(h) };
            true
        })
}

#[cfg(not(target_os = "linux"))]
fn tray_library_available() -> bool {
    true
}

fn build_tray(app: &AppHandle, click_through: bool, autostart: bool) -> tauri::Result<TrayItems> {
    if !tray_library_available() {
        return Err(tauri::Error::from(std::io::Error::other(
            "libayatana-appindicator3 not found (install it for the tray icon)",
        )));
    }
    let show = MenuItem::with_id(app, "show", "Show / Hide", true, None::<&str>)?;
    let mode = MenuItem::with_id(app, "mode", mode_item_text(current_mode(app)), true, None::<&str>)?;
    let click = CheckMenuItem::with_id(app, "click_through", "Click-through", true, click_through, None::<&str>)?;
    let browser = MenuItem::with_id(app, "browser", "Open in browser", true, None::<&str>)?;
    let hooks = MenuItem::with_id(app, "hooks", "Install / Repair / Remove hooks…", true, None::<&str>)?;
    let auto = CheckMenuItem::with_id(app, "autostart", "Launch at startup", true, autostart, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let sep = || PredefinedMenuItem::separator(app);
    let menu = Menu::with_items(app, &[&show, &mode, &browser, &sep()?, &click, &hooks, &auto, &sep()?, &quit])?;

    let mut builder = TrayIconBuilder::with_id("memcore")
        .tooltip("Memory Core — click: show (also makes the compact window clickable)")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => toggle_visibility(app),
            "mode" => toggle_mode(app),
            "click_through" => {
                let on = !live(app).lock().settings.click_through;
                set_click_through(app, on);
            }
            "browser" => open_in_browser(app),
            "hooks" => ask_hooks(app),
            "autostart" => {
                let on = !app.autolaunch().is_enabled().unwrap_or(false);
                set_autostart(app, on);
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                let app = tray.app_handle();
                let mode = current_mode(app);
                // Spec §6.3: the icon makes the compact window clickable again.
                if mode == Mode::Compact && live(app).lock().settings.click_through {
                    set_click_through(app, false);
                }
                show_mode(app, mode);
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(TrayItems { mode, click_through: click, autostart: auto })
}

/// Called from `setup`: state, tray, shortcut, launch at startup, initial window (none in browser mode).
pub fn setup(app: &AppHandle, launch: &Launch) -> tauri::Result<()> {
    let live = live(app);
    app.manage(Ui {
        mode: Mutex::new(Mode::Full),
        items: Mutex::new(None),
        bounds_tx: Mutex::new(start_bounds_saver(live.clone())),
    });

    // The real launch-at-startup state (registry) is authoritative; never enabled by default.
    let autostart = app.autolaunch().is_enabled().unwrap_or(false);
    let (click_through, shortcut, stored_autostart) = {
        let core = live.lock();
        (core.settings.click_through, core.settings.shortcut.clone(), core.settings.autostart)
    };
    if stored_autostart != autostart {
        if let Err(e) = update_settings(&live, |s| s.autostart = autostart) {
            log(&e);
        }
    }

    let tray_ok = match build_tray(app, click_through, autostart) {
        Ok(items) => {
            *ui(app).items.lock().unwrap_or_else(|p| p.into_inner()) = Some(items);
            true
        }
        Err(e) => {
            log(&format!("tray unavailable: {e}"));
            false
        }
    };

    let shortcut_ok = match app.global_shortcut().register(shortcut.as_str()) {
        Ok(()) => {
            log(&format!("global shortcut {shortcut} registered"));
            true
        }
        Err(e) => {
            log(&format!("raccourci global {shortcut} indisponible : {e}"));
            false
        }
    };

    // Without an icon or a shortcut, a click-through compact window would be unreachable.
    if click_through && !keep_click_through(click_through, tray_ok, shortcut_ok) {
        log("click-through turned off: no way out (icon or shortcut unavailable)");
        set_click_through(app, false); // saved in the settings
    }

    if launch.browser {
        return Ok(()); // windows stay hidden; the tray or a plain second launch shows them
    }
    show_mode(app, if launch.compact { Mode::Compact } else { Mode::Full });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Rect = Rect { x: 0, y: 0, width: 1920, height: 1040 };
    const LEFT: Rect = Rect { x: -1280, y: 0, width: 1280, height: 984 };

    fn b(x: i32, y: i32, width: u32, height: u32) -> Bounds {
        Bounds { x, y, width, height }
    }

    #[test]
    fn default_is_bottom_right_corner_of_primary() {
        let got = compact_placement(None, &[LEFT, MAIN], Some(MAIN), (360, 360), 16);
        assert_eq!(got, Some(b(1920 - 360 - 16, 1040 - 360 - 16, 360, 360)));
        let got = compact_placement(None, &[LEFT], None, (360, 360), 16);
        assert_eq!(got, Some(b(-360 - 16, 984 - 360 - 16, 360, 360)), "first monitor without primary");
        assert_eq!(compact_placement(Some(b(5, 5, 360, 360)), &[], None, (360, 360), 16), None);
    }

    #[test]
    fn saved_bounds_inside_a_monitor_are_kept() {
        let saved = b(-1000, 200, 400, 380);
        assert_eq!(compact_placement(Some(saved), &[LEFT, MAIN], Some(MAIN), (360, 360), 16), Some(saved));
    }

    #[test]
    fn saved_bounds_half_off_screen_are_pulled_back_in() {
        let got = compact_placement(Some(b(1800, 900, 360, 360)), &[LEFT, MAIN], Some(MAIN), (360, 360), 16);
        assert_eq!(got, Some(b(1920 - 360, 1040 - 360, 360, 360)));
        // straddling two screens: the most covered one wins
        let got = compact_placement(Some(b(-100, 10, 360, 360)), &[LEFT, MAIN], Some(MAIN), (360, 360), 16);
        assert_eq!(got, Some(b(0, 10, 360, 360)));
    }

    #[test]
    fn saved_bounds_on_an_unplugged_monitor_go_to_the_corner() {
        let got = compact_placement(Some(b(4000, 300, 360, 360)), &[MAIN], Some(MAIN), (360, 360), 16);
        assert_eq!(got, Some(b(1920 - 376, 1040 - 376, 360, 360)));
    }

    #[test]
    fn too_large_bounds_shrink_to_the_monitor() {
        let got = compact_placement(Some(b(-1300, -50, 2000, 1200)), &[LEFT], None, (360, 360), 16);
        assert_eq!(got, Some(b(-1280, 0, 1280, 984)));
    }

    #[test]
    fn click_through_needs_a_way_out() {
        assert!(keep_click_through(true, true, true));
        assert!(!keep_click_through(true, false, true), "no icon");
        assert!(!keep_click_through(true, true, false), "no shortcut");
        assert!(!keep_click_through(false, true, true));
    }

    #[test]
    fn mode_parse() {
        assert_eq!(Mode::parse("full"), Some(Mode::Full));
        assert_eq!(Mode::parse("compact"), Some(Mode::Compact));
        assert_eq!(Mode::parse("autre"), None);
        assert_eq!(Mode::Full.other(), Mode::Compact);
    }
}

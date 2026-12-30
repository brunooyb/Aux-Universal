//! Aux Universal: a taskbar widget and flyout that control whatever player is open, through
//! Windows' media controls (see engine.rs). Click the widget for the flyout: the open players,
//! with the player docked below. Everything you see is drawn by this app.
//! Derived from Aux by ahizechi (MIT), https://github.com/ahizechi/Aux.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod access;
mod band;
mod buttons;
mod engine;
mod gfx;
mod glass;
mod json;
mod look;
mod panel;
#[cfg(debug_assertions)]
mod preview;
mod store;

use std::cell::RefCell;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use windows::core::{w, PCSTR, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{ID2D1HwndRenderTarget, ID2D1RenderTarget};
use windows::Win32::Graphics::Dwm::{DwmFlush, DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use gfx::{Gfx, Paint, Surface, Theme};
use json::Value;
use look::tr;
use panel::{Act, By, Can, Player, Playing, Status, Ui, View, COVER_DIP};

const WM_TRAY: u32 = WM_APP + 1;
const WM_ENGINE: u32 = WM_APP + 2;
const WM_SHOW: u32 = WM_APP + 4;
/// The taskbar widget's lookup of the taskbar's buttons finished (band.rs).
pub const WM_BUTTONS: u32 = WM_APP + 6;
/// Quit, asked for while the app's state is in use (Settings' Quit button).
const WM_QUIT_APP: u32 = WM_APP + 7;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const WM_MOUSELEAVE: u32 = 0x02A3;

/// Repaints the progress while the flyout is open and music plays.
const T_TICK: usize = 1;
const T_TOAST: usize = 2;
const T_FADE: usize = 3;
/// Moves the taskbar widget's progress line while music plays.
const T_BAND: usize = 6;
/// Places the taskbar widget again shortly after an app window opened or closed (the taskbar's
/// buttons move then).
const T_RELAYOUT: usize = 7;
/// A cheap check, while the widget shows, for other windows in the taskbar moving.
const T_WATCH: usize = 8;
/// How long a change shown ahead of the player outlasts its states that disagree with it.
const AHEAD_FOR: Duration = Duration::from_secs(3);
/// How long the taskbar widget may take to find its place before the tray icon stands in.
const BAND_GRACE: Duration = Duration::from_secs(5);
const MAIN_CLASS: PCWSTR = w!("AuxUniversalMain");
const PANEL_CLASS: PCWSTR = w!("AuxUniversalPanel");
const SHADOW_CLASS: PCWSTR = w!("AuxUniversalShadow");

const FADE_S: f32 = 0.16;
const LIFT: f32 = 10.0;

/// What the flyout shows ahead of the player: shuffle or repeat just asked for. States that
/// disagree are passed over until one agrees or the guess is AHEAD_FOR old.
#[derive(Default)]
struct Ahead {
    shuffle: Option<bool>,
    repeat: Option<u8>,
    at: Option<Instant>,
}

impl Ahead {
    fn touch(&mut self) {
        self.at = Some(Instant::now());
    }
}

/// What the flyout is drawn on.
enum Canvas {
    Window(ID2D1HwndRenderTarget),
    /// Made of glass: a window with its own shape, whose pixels each have their own opacity.
    Glass(Surface),
}

struct App {
    main: HWND,
    panel: HWND,
    gfx: Gfx,
    canvas: Option<Canvas>,
    /// The flyout's window is set up for glass.
    glass: bool,
    /// The glass flyout's shadow: a window of its own under the flyout, which clicks pass through, and
    /// what it shows.
    shadow: Option<(HWND, Option<Surface>)>,
    theme: Theme,
    taskbar_light: bool,
    ui: Ui,
    icon: Option<HICON>,
    taskbar_created: u32,
    /// Shell notifications (app windows opening and closing), for the taskbar widget.
    shell_hook: u32,
    hidden_at: Instant,
    shown_at: Instant,
    anchor: POINT,
    /// The flyout's final place; while it fades in it rises the last few pixels into it.
    target: RECT,
    grow_up: bool,
    fading: bool,
    tracking_leave: bool,
    /// The tray icon is shown: only when the taskbar widget can't be (it is the way in).
    tray: bool,
    /// When the list last moved a frame of its glide.
    glide_at: Instant,
    ahead: Ahead,
    /// When the taskbar widget was created.
    band_at: Instant,
    tip: String,
    /// Where the next flyout opens, when not at the tray icon (the taskbar widget).
    anchor_at: Option<POINT>,
    inst: HINSTANCE,
    /// The taskbar widget, while it is switched on.
    band: Option<band::Band>,
    /// A screen reader has asked for the flyout, so changes are announced to it.
    access_used: bool,
    /// What screen readers were last told.
    access: access::Announcements,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|c| c.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

/// A JSON string literal.
fn js(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn debug_log(s: &str) {
    if cfg!(debug_assertions) {
        eprintln!("[aux] {s}");
    }
}

// ---- Theme and tray ---------------------------------------------------------------------------

/// The flyout's theme from the Settings choices, and whether the taskbar is light (the widget
/// always matches the taskbar it sits on).
fn read_theme(flags: &panel::Flags) -> (Theme, bool) {
    (Theme::chosen(flags.theme, flags.accent), store::taskbar_light())
}

/// Applies a change of theme or accent (from Settings or from Windows) to the flyout and widget.
fn apply_theme(app: &mut App) {
    let (t, light) = read_theme(&app.ui.flags);
    let glyph = light != app.taskbar_light;
    app.theme = t;
    app.taskbar_light = light;
    app.ui.frosted = !store::transparency_on();
    apply_dwm(app.panel, &app.theme, app.glass);
    if glyph && app.tray {
        update_tray(app, false, true);
    }
    invalidate(app.panel);
    sync_band(app);
}

/// The corners and edge Windows gives the flyout; glass has its own.
fn apply_dwm(hwnd: HWND, t: &Theme, glass: bool) {
    unsafe {
        let corner: u32 = if glass { 1 } else { 2 }; // DWMWCP_DONOTROUND, DWMWCP_ROUND
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(33), &corner as *const _ as _, 4);
        let dark: u32 = t.dark as u32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(20), &dark as *const _ as _, 4);
        let c = t.edge.0;
        let colorref: u32 = if glass { 0xFFFF_FFFE } else { ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF) }; // DWMWA_COLOR_NONE
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(34), &colorref as *const _ as _, 4);
    }
}

fn copy_wide(dst: &mut [u16], s: &str) {
    let v: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..v.len()].copy_from_slice(&v);
    dst[v.len()] = 0;
}

fn nid(app: &App) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: app.main, uID: 1, ..Default::default() }
}

fn tray_tip(app: &App) -> String {
    let n = &app.ui.now;
    if n.active && !n.name.is_empty() {
        let s = if n.artists.is_empty() { n.name.clone() } else { format!("{} \u{00B7} {}", n.name, n.artists) };
        if s.encode_utf16().count() > 120 {
            let cut: String = s.chars().take(110).collect();
            format!("{cut}\u{2026}")
        } else {
            s
        }
    } else {
        "Aux Universal".to_string()
    }
}

/// Adds the icon, or refreshes its glyph and tooltip.
fn update_tray(app: &mut App, add: bool, redraw_glyph: bool) {
    if app.icon.is_none() || redraw_glyph {
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) };
        // The app icon (res\auxplayer.ico, resource 1), at the tray's size. A resource number goes in
        // the name's place (MAKEINTRESOURCE), so this pointer is never read.
        #[allow(clippy::manual_dangling_ptr)]
        let id = PCWSTR(1 as *const u16);
        let icon = unsafe { LoadImageW(Some(app.inst), id, IMAGE_ICON, size, size, LR_DEFAULTCOLOR) }
            .ok()
            .map(|h| HICON(h.0));
        if let Some(old) = std::mem::replace(&mut app.icon, icon) {
            unsafe {
                let _ = DestroyIcon(old);
            }
        }
    }
    app.tip = tray_tip(app);
    let mut n = nid(app);
    n.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP;
    n.uCallbackMessage = WM_TRAY;
    n.hIcon = app.icon.unwrap_or_default();
    copy_wide(&mut n.szTip, &app.tip);
    unsafe {
        if add {
            let _ = Shell_NotifyIconW(NIM_ADD, &n);
            n.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &n);
        } else {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &n);
        }
    }
}

/// The tray icon is a fallback: shown only while the taskbar widget can't be, so the app can
/// always be opened.
fn set_tray(app: &mut App, on: bool) {
    if on == app.tray {
        return;
    }
    app.tray = on;
    if on {
        update_tray(app, true, true);
    } else {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid(app));
        }
    }
}

fn refresh_tip(app: &mut App) {
    if app.tray && tray_tip(app) != app.tip {
        update_tray(app, false, false);
    }
}

// ---- The flyout -------------------------------------------------------------------------------

fn scale_of(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
}

pub fn panel_scale(hwnd: HWND) -> f32 {
    let mut client = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() && client.right > 0 {
        scale_of(hwnd).min(client.right as f32 / panel::WIDTH)
    } else {
        scale_of(hwnd)
    }
}

fn flyout_rect(work: RECT, point: POINT, scale: f32, content_height: f32) -> (RECT, f32) {
    let avail_w = (work.right - work.left).max(1);
    let avail_h = (work.bottom - work.top).max(1);
    let margin = ((12.0 * scale) as i32).min((avail_w.min(avail_h) - 1) / 2);
    let w = ((panel::WIDTH * scale).round() as i32).clamp(1, avail_w - margin * 2);
    let scale = scale.min(w as f32 / panel::WIDTH);
    let h = ((content_height * scale).round() as i32).clamp(1, avail_h - margin * 2);
    let left = work.left + margin;
    let right = work.left + avail_w - w - margin;
    let top = work.top + margin;
    let bottom = work.top + avail_h - h - margin;
    let x = if point.x >= work.right { right } else if point.x <= work.left { left } else { (point.x - w / 2).clamp(left, right) };
    let y = if point.y >= work.bottom { bottom } else if point.y <= work.top { top } else { (point.y - h / 2).clamp(top, bottom) };
    (RECT { left: x, top: y, right: x + w, bottom: y + h }, scale)
}

fn panel_visible(app: &App) -> bool {
    unsafe { IsWindowVisible(app.panel).as_bool() }
}

fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn animations_on() -> bool {
    let mut on = windows::core::BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut windows::core::BOOL as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    on.as_bool()
}

/// Sizes, places and shows the flyout by its anchor (the widget, or the fallback tray icon).
fn place_panel(app: &mut App) {
    unsafe {
        let mon = MonitorFromPoint(app.anchor, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(mon, &mut info).as_bool() {
            return;
        }
        let (mut dx, mut dy) = (96, 96);
        let scale = if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() { dx as f32 / 96.0 } else { scale_of(app.panel) };
        let (r, layout_scale) = flyout_rect(info.rcWork, app.anchor, scale, panel::HEIGHT);
        app.target = r;
        app.grow_up = app.anchor.y > (info.rcWork.top + info.rcWork.bottom) / 2;
        app.ui.viewport = (r.bottom - r.top) as f32 / layout_scale;
        app.ui.scale = layout_scale;
        app.ui.scroll_by(0.0);
        app.fading = animations_on();
        app.shown_at = Instant::now();
        app.ui.glow = 0.0;
        app.ui.sheet = look_behind(app, r, layout_scale);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if app.ui.sheet.is_some() {
            // Drawn before it shows, as working out the glass takes a moment. Placed twice: moving to a
            // screen with another scale, Windows first gives it a size of its own.
            for _ in 0..2 {
                let _ = SetWindowPos(app.panel, Some(HWND_TOPMOST), r.left, r.top, w, h, SWP_NOACTIVATE);
            }
            draw(app);
            app.shown_at = Instant::now();
        }
        // Drawing drops the sheet if the glass can't be made.
        if app.ui.sheet.is_some() {
            let _ = SetWindowPos(app.panel, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        } else {
            dress(app, false);
            let _ = SetLayeredWindowAttributes(app.panel, COLORREF(0), if app.fading { 0 } else { 255 }, LWA_ALPHA);
            let _ = SetWindowPos(app.panel, Some(HWND_TOPMOST), r.left, r.top, w, h, SWP_SHOWWINDOW);
        }
    }
}

fn show_panel(app: &mut App) {
    app.ui.view = View::Main;
    app.ui.vol_open = false;
    app.ui.scroll = 0.0;
    app.ui.main_scroll = 0.0;
    app.ui.hover = None;
    app.ui.pressed = None;
    app.ui.focus = None;
    app.ui.keyboard = false;
    app.ui.drag = None;
    app.ui.flags.startup = store::starts_with_windows();
    engine::send("{\"t\":\"watch\",\"on\":true}".into());
    unsafe {
        let ident = NOTIFYICONIDENTIFIER { cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32, hWnd: app.main, uID: 1, ..Default::default() };
        let icon = Shell_NotifyIconGetRect(&ident).map(|r| POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 });
        app.anchor = app.anchor_at.take().map(Ok).unwrap_or(icon).unwrap_or_else(|_| {
            let mut point = POINT::default();
            let _ = GetCursorPos(&mut point);
            point
        });
        place_panel(app);
        start_fade(app);
        let _ = SetForegroundWindow(app.panel);
        let _ = SetFocus(Some(app.panel));
        show_shadow(app);
    }
    sync_tick(app);
    invalidate(app.panel);
}

fn hide_panel(app: &mut App) {
    engine::send("{\"t\":\"watch\",\"on\":false}".into());
    app.canvas = None; // released while hidden, and the picture of the screen with it
    app.ui.sheet = None;
    app.ui.drop_bitmaps();
    hide_shadow(app);
    app.ui.hover = None;
    app.ui.drag = None;
    app.ui.view = View::Main;
    app.ui.vol_open = false;
    unsafe {
        let _ = KillTimer(Some(app.panel), T_TICK);
        let _ = KillTimer(Some(app.panel), T_FADE);
        // Only its own: the taskbar widget may hold the mouse, for the drag that closed this.
        if GetCapture() == app.panel {
            let _ = ReleaseCapture();
        }
        let _ = ShowWindow(app.panel, SW_HIDE);
    }
    app.hidden_at = Instant::now();
}

/// Sets the opening fade going, if there is one.
fn start_fade(app: &App) {
    if app.fading {
        unsafe {
            SetTimer(Some(app.panel), T_FADE, 8, None);
        }
    }
}

/// How solid the flyout is just now, and how far from its place, as it opens.
fn opening(app: &App) -> (u8, i32) {
    if !app.fading {
        return (255, 0);
    }
    let t = (app.shown_at.elapsed().as_secs_f32() / FADE_S).min(1.0);
    let ease = 1.0 - (1.0 - t).powi(3);
    let lift = ((1.0 - ease) * LIFT * app.ui.scale).round() as i32;
    ((ease * 255.0).round() as u8, if app.grow_up { lift } else { -lift })
}

/// One step of the opening fade and rise.
fn fade_step(app: &mut App) {
    let (alpha, dy) = opening(app);
    if alpha == 255 {
        app.fading = false;
        unsafe {
            let _ = KillTimer(Some(app.panel), T_FADE);
        }
    }
    let r = app.target;
    if let Some(Canvas::Glass(s)) = &app.canvas {
        s.show(app.panel, Some(POINT { x: r.left, y: r.top + dy }), alpha);
        show_shadow(app);
    } else {
        unsafe {
            let _ = SetLayeredWindowAttributes(app.panel, COLORREF(0), alpha, LWA_ALPHA);
            let _ = SetWindowPos(app.panel, None, r.left, r.top + dy, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

/// Sets the flyout's window up for glass, or back. Windows won't take pixels with their own opacity
/// from a window that was given one for the whole of it, until it stops being layered.
fn dress(app: &mut App, glass: bool) {
    if app.glass == glass {
        return;
    }
    app.glass = glass;
    let layered = WS_EX_LAYERED.0 as isize;
    unsafe {
        let style = GetWindowLongPtrW(app.panel, GWL_EXSTYLE);
        SetWindowLongPtrW(app.panel, GWL_EXSTYLE, style & !layered);
        SetWindowLongPtrW(app.panel, GWL_EXSTYLE, style | layered);
        if !glass {
            let _ = SetLayeredWindowAttributes(app.panel, COLORREF(0), opening(app).0, LWA_ALPHA);
            hide_shadow(app);
        }
    }
    apply_dwm(app.panel, &app.theme, glass);
}

/// The glass for a flyout at `r`, if it is to be made of it. A flyout already showing is made clear
/// first, or it would be in the picture of what is behind it.
fn look_behind(app: &mut App, r: RECT, scale: f32) -> Option<glass::Sheet> {
    if !app.ui.flags.glass {
        return None;
    }
    if panel_visible(app) {
        unsafe {
            match &app.canvas {
                Some(Canvas::Glass(s)) => s.show(app.panel, None, 0),
                _ => _ = SetLayeredWindowAttributes(app.panel, COLORREF(0), 0, LWA_ALPHA),
            }
            hide_shadow(app);
            let _ = DwmFlush();
            let _ = DwmFlush();
        }
    }
    glass::Sheet::over(r, scale)
}

/// Glass was turned on or off in Settings, or the flyout changed size: makes the flyout again where it
/// is, fading in as when it opens.
fn remake(app: &mut App) {
    unsafe {
        let _ = GetWindowRect(app.panel, &mut app.target);
    }
    app.ui.sheet = look_behind(app, app.target, panel_scale(app.panel));
    app.canvas = None;
    if app.ui.flags.glass {
        app.fading = animations_on();
        app.shown_at = Instant::now();
        draw(app);
        start_fade(app);
        fade_step(app);
    }
    invalidate(app.panel);
}

/// The glass flyout's shadow follows it, just beneath it.
fn show_shadow(app: &App) {
    let Some((hwnd, Some(s))) = &app.shadow else { return };
    if !panel_visible(app) {
        return;
    }
    let (alpha, dy) = opening(app);
    let m = glass::Sheet::around(app.ui.scale);
    s.show(*hwnd, Some(POINT { x: app.target.left - m, y: app.target.top - m + dy }), alpha);
    unsafe {
        let _ = SetWindowPos(*hwnd, Some(app.panel), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

fn hide_shadow(app: &mut App) {
    if let Some((hwnd, surface)) = &mut app.shadow {
        *surface = None;
        unsafe {
            let _ = ShowWindow(*hwnd, SW_HIDE);
        }
    }
}

/// Gives the shadow new pixels, making its window the first time.
fn change_shadow(app: &mut App, w: i32, h: i32, px: &[[u8; 4]]) {
    if app.shadow.is_none() {
        let style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE;
        let made = unsafe { CreateWindowExW(style, SHADOW_CLASS, w!("Aux Universal shadow"), WS_POPUP, 0, 0, w, h, None, None, Some(app.inst), None) };
        app.shadow = made.ok().map(|hwnd| (hwnd, None));
    }
    let Some((_, surface)) = &mut app.shadow else { return };
    if surface.as_ref().is_none_or(|s| (s.w, s.h) != (w, h)) {
        *surface = Surface::new(&app.gfx, w, h);
    }
    if let Some(s) = surface {
        s.fill(px);
    }
    show_shadow(app);
}

/// Keeps the progress ticking only while it can be seen and is moving.
fn sync_tick(app: &App) {
    unsafe {
        if panel_visible(app) && app.ui.now.active && !app.ui.now.paused {
            // When the time shown next changes: a repaint in between would draw the same.
            let into = app.ui.now.position(Instant::now()) as u32 % 1000;
            SetTimer(Some(app.panel), T_TICK, 1010 - into, None);
        } else {
            let _ = KillTimer(Some(app.panel), T_TICK);
        }
    }
}

/// What's playing changed: the flyout, the widget, the progress timers and the tray tooltip
/// all follow it.
fn now_changed(app: &mut App) {
    refresh_tip(app);
    sync_tick(app);
    sync_band(app);
    invalidate(app.panel);
}

/// Glides the list by `dy` (wheel and arrow keys) instead of jumping. The glide moves a step
/// each time the flyout is drawn and asks for the next frame until it arrives (see paint), so it
/// keeps to the screen's refresh rather than to a timer's 16 ms tick.
fn glide(app: &mut App, dy: f32) {
    if !app.ui.gliding() {
        app.glide_at = Instant::now();
    }
    app.ui.glide_by(dy);
    if !animations_on() {
        app.ui.glide_end();
    }
    invalidate(app.panel);
}

/// How far one wheel notch moves a list: Windows' "lines to scroll" setting (3 unless changed), a
/// row per line, and a whole list's height for its "one screen at a time" choice.
fn wheel_step(app: &App) -> f32 {
    let mut lines = 3u32;
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, Some(&mut lines as *mut u32 as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    if lines == u32::MAX { app.ui.list_height.max(panel::STEP) } else { panel::STEP * lines.clamp(1, 10) as f32 }
}

/// Hover follows the list as it moves under a still pointer.
fn hover_at_cursor(app: &mut App) {
    if app.ui.drag.is_some() {
        return;
    }
    let s = app.ui.scale.max(0.1);
    let mut p = POINT::default();
    unsafe {
        app.ui.hover = if GetCursorPos(&mut p).is_ok() && ScreenToClient(app.panel, &mut p).as_bool() {
            app.ui.hit(p.x as f32 / s, p.y as f32 / s)
        } else {
            None
        };
    }
}

fn toast(app: &mut App, msg: impl Into<String>) {
    app.ui.toast = Some(msg.into());
    unsafe {
        SetTimer(Some(app.panel), T_TOAST, 4000, None);
    }
    invalidate(app.panel);
}

fn paint(app: &mut App) {
    unsafe {
        let _ = ValidateRect(Some(app.panel), None);
    }
    if panel_visible(app) {
        draw(app);
    }
}

fn draw(app: &mut App) {
    let hwnd = app.panel;
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let (w, h) = ((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32);
        let scale = panel_scale(hwnd);
        app.ui.scale = scale;
        app.ui.viewport = h as f32 / scale;
        let dpi = scale * 96.0;
        if app.ui.sheet.as_ref().is_some_and(|s| !s.fits(w, h, scale)) {
            app.ui.sheet = None;
        }
        let glass = app.ui.sheet.is_some();
        let fits = match &app.canvas {
            Some(Canvas::Glass(s)) => glass && (s.w, s.h) == (w as i32, h as i32),
            Some(Canvas::Window(_)) => !glass,
            None => false,
        };
        if !fits {
            app.ui.drop_bitmaps();
            app.canvas = if glass {
                Surface::new(&app.gfx, w as i32, h as i32).map(Canvas::Glass)
            } else {
                dress(app, false);
                app.gfx.target(hwnd, w, h, dpi).ok().map(Canvas::Window)
            };
        }
        let rt: ID2D1RenderTarget = match &app.canvas {
            Some(Canvas::Window(rt)) => {
                let size = rt.GetPixelSize();
                if size.width != w || size.height != h {
                    let _ = rt.Resize(&D2D_SIZE_U { width: w, height: h });
                }
                (**rt).clone()
            }
            Some(Canvas::Glass(s)) if s.begin() => (*s.rt).clone(),
            _ => {
                // Glass can't be drawn: the plain flyout next time.
                if app.ui.sheet.take().is_some() {
                    app.canvas = None;
                    invalidate(hwnd);
                }
                return;
            }
        };
        rt.SetDpi(dpi, dpi);
        // A glide moves on by the time since the last frame.
        let dt = app.glide_at.elapsed().as_secs_f32().min(0.05);
        app.glide_at = Instant::now();
        let gliding = app.ui.glide_step(dt);
        // With Windows' animations off, the light under a press changes at once.
        let changing = app.ui.glow_step(if animations_on() { dt } else { 1.0 });
        if gliding {
            hover_at_cursor(app);
        }
        rt.BeginDraw();
        rt.Clear(Some(&if glass { D2D1_COLOR_F::default() } else { app.theme.bg.f(1.0) }));
        if let Ok(p) = Paint::new(&rt, &app.gfx) {
            app.ui.render(&p, &app.theme, Instant::now());
        }
        // In a plain window EndDraw waits for the screen's refresh, so asking again draws the glide's
        // next frame at the refresh rate.
        let failed = rt.EndDraw(None, None).is_err() || glass && app.ui.sheet.is_none();
        if failed {
            app.canvas = None;
        } else if glass {
            dress(app, true);
            if let Some(Canvas::Glass(s)) = &app.canvas {
                s.show(hwnd, None, opening(app).0);
            }
            if let Some((w, h, px)) = app.ui.sheet.as_mut().and_then(|s| s.take_shadow()) {
                change_shadow(app, w, h, &px);
            }
            if gliding || changing {
                let _ = DwmFlush(); // the wait that EndDraw does for a plain window
            }
        }
        if failed || gliding || changing {
            invalidate(hwnd);
        }
    }
    flush_images(app);
    access::publish(app);
}

/// Opens the flyout, or closes it if open. A click that closed it by taking the focus away
/// doesn't open it again straight after.
fn toggle_panel(app: &mut App) {
    if panel_visible(app) {
        hide_panel(app);
    } else if app.hidden_at.elapsed() > Duration::from_millis(300) {
        show_panel(app);
    }
}

// ---- The taskbar widget -------------------------------------------------------------------------

fn band_shows(app: &App) -> band::Shown {
    let now = &app.ui.now;
    let player = app.ui.players.iter().flatten().find(|p| p.id == now.ctx).map_or("", |p| p.name.as_str());
    band::shown(now, player)
}

/// A press on one of the widget's controls.
fn band_act(app: &mut App, hit: band::Hit) {
    match hit {
        band::Hit::Toggle => act(app, Act::Toggle),
        band::Hit::Prev => act(app, Act::Prev),
        band::Hit::Next => act(app, Act::Next),
        band::Hit::Open => {
            let r = app.band.as_ref().map(|b| b.screen_rect()).unwrap_or_default();
            app.anchor_at = Some(POINT { x: (r.left + r.right) / 2, y: r.top });
            toggle_panel(app);
        }
    }
    sync_band(app);
}

/// Shows and draws the taskbar widget to match what's playing. It is always there: it is how
/// the app is opened (the tray icon stands in only while it can't be shown).
fn sync_band(app: &mut App) {
    if app.band.as_ref().is_none_or(|b| !b.alive()) {
        let saved = store::get_u32("BandX", u32::MAX);
        app.band = band::Band::create(app.inst, app.main, WM_BUTTONS, (saved != u32::MAX).then_some(saved));
        app.band_at = Instant::now();
        unsafe {
            SetTimer(Some(app.main), T_WATCH, 3000, None);
        }
    } else if app.band.as_ref().is_some_and(|b| !b.visible() && !b.knows_buttons()) {
        if let Some(b) = app.band.as_mut() {
            b.relayout();
        }
    }
    let shown = band_shows(app);
    let px = (COVER_DIP * unsafe { GetDpiForSystem() } as f32 / 96.0).ceil() as u32;
    app.ui.request_cover(&shown.img, px);
    let cover = app.ui.images.get(&shown.img).filter(|i| !i.px.is_empty()).map(|i| (i.size, i.px.as_slice()));
    if let Some(b) = app.band.as_mut() {
        let style = band::Style { light: app.taskbar_light, accent: app.theme.accent, text: app.ui.flags.band_text };
        b.update(&app.gfx, &app.ui.now, &shown, cover, style);
    }
    // The widget is placed once the taskbar's buttons are known (so it never covers them). If
    // that takes too long, or it can't be made, the tray icon stands in so the app can be opened.
    let placed = app.band.as_ref().is_some_and(|b| b.alive() && (b.placed() || app.band_at.elapsed() < BAND_GRACE));
    set_tray(app, !placed);
    flush_images(app);
    unsafe {
        // The progress line comes with the song's name; without it nothing on the widget moves.
        if app.ui.now.active && !app.ui.now.paused && app.ui.flags.band_text {
            SetTimer(Some(app.main), T_BAND, 1000, None);
        } else {
            let _ = KillTimer(Some(app.main), T_BAND);
        }
    }
}

fn save_band_place(app: &App) {
    if let Some(x) = app.band.as_ref().and_then(|b| b.left_dip()) {
        store::set_u32("BandX", x);
    }
}

/// In a mouse message's wParam: the left button is down.
const MK_LBUTTON: usize = 1;

extern "system" fn band_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let x = (lparam.0 & 0xFFFF) as i16 as i32;
        // The pointer on screen when this message was made (GetCursorPos would say where it is
        // by now). A drag follows it in screen terms, as the widget moves under it.
        let screen = || {
            let mut p = POINT { x, y: (lparam.0 >> 16 & 0xFFFF) as i16 as i32 };
            let _ = ClientToScreen(hwnd, &mut p);
            p
        };
        match msg {
            WM_MOUSEMOVE => {
                let p = screen();
                // The button is up but its release never came (another program took it): without
                // this the widget would follow the pointer until the next click.
                if wparam.0 & MK_LBUTTON == 0 && with(|a| a.band.as_ref().is_some_and(|b| b.pressed())) == Some(true) {
                    let _ = ReleaseCapture(); // ends the press, in WM_CAPTURECHANGED
                }
                with(|a| {
                    if a.band.as_mut().is_some_and(|b| b.mouse_move(x, p)) {
                        // Lifted: the flyout, open where the widget was, would be left behind.
                        if panel_visible(a) && a.band.as_ref().is_some_and(|b| b.dragging) {
                            hide_panel(a);
                        }
                        sync_band(a);
                    }
                });
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                with(|a| {
                    if a.band.as_mut().is_some_and(|b| b.mouse_leave()) {
                        sync_band(a);
                    }
                });
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let p = screen();
                with(|a| {
                    if let Some(b) = a.band.as_mut() {
                        b.mouse_down(x, p);
                        sync_band(a);
                    }
                });
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let p = screen();
                with(|a| {
                    let Some((hit, dragged)) = a.band.as_mut().map(|b| b.mouse_up(x, p)) else { return };
                    if dragged {
                        save_band_place(a);
                    }
                    match hit {
                        Some(hit) => band_act(a, hit),
                        None => sync_band(a),
                    }
                });
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                // Capture was taken away mid-press: forget the press (a drag is let go where it got to),
                // or the next pointer move over the widget would start dragging it.
                with(|a| {
                    let Some((pressed, dragged)) = a.band.as_mut().map(|b| b.cancel_press()) else { return };
                    if dragged {
                        save_band_place(a);
                    }
                    if pressed {
                        sync_band(a);
                    }
                });
                LRESULT(0)
            }
            WM_GETOBJECT if lparam.0 as i32 == OBJID_CLIENT.0 && !band::LOOKING.load(Ordering::SeqCst) => {
                with(|a| access::object_result(a, hwnd, wparam)).unwrap_or(LRESULT(0))
            }
            access::WM_ACCESS_ACTION => {
                if let Some(hit) = band::Hit::ALL.into_iter().find(|h| h.child_id() == wparam.0 as i32) {
                    with(|a| band_act(a, hit));
                }
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == band::T_GLIDE => {
                with(|a| {
                    if a.band.as_mut().is_some_and(|b| b.glide_step()) {
                        sync_band(a);
                    }
                });
                LRESULT(0)
            }
            // Right-click offers only Quit. Handled here: left to DefWindowProc, it would reach
            // the taskbar's own menu.
            WM_RBUTTONUP => {
                // Not in the middle of a press or drag.
                if with(|a| a.band.as_ref().is_some_and(|b| b.pressed())) == Some(false) {
                    quit_menu();
                }
                LRESULT(0)
            }
            WM_RBUTTONDOWN | WM_CONTEXTMENU => LRESULT(0),
            // Left to DefWindowProc, a click would activate the taskbar and take the keyboard from
            // the program in use. Opening the flyout activates that by itself.
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_SETCURSOR => {
                SetCursor(LoadCursorW(None, IDC_ARROW).ok());
                LRESULT(1)
            }
            WM_PAINT => {
                let _ = ValidateRect(Some(hwnd), None);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn flush_images(app: &mut App) {
    for (url, size) in std::mem::take(&mut app.ui.want) {
        engine::send(format!("{{\"t\":\"image\",\"key\":{},\"url\":{},\"size\":{size}}}", js(&url), js(&url)));
    }
}

// ---- Messages from the engine -------------------------------------------------------------------

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::str).unwrap_or("").to_string()
}

fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::bool).unwrap_or(false)
}

/// Covers are kept only for the players listed and the song playing.
fn prune_covers(app: &mut App) {
    let ui = &mut app.ui;
    let players = ui.players.as_deref().unwrap_or(&[]);
    ui.images.retain(|url, _| *url == ui.now.img || players.iter().any(|p| p.img == *url));
}

/// Another player is controlled from here on: what was known about the one before goes.
fn forget_player(app: &mut App) {
    app.ahead = Ahead::default();
    app.ui.muted_from = None;
    if app.ui.drag.take().is_some() {
        unsafe {
            let _ = ReleaseCapture();
        }
    }
}

fn on_engine(app: &mut App, raw: &str) {
    let Some(v) = json::parse(raw) else { return };
    match text(&v, "t").as_str() {
        "status" => {
            if text(&v, "s") == "ready" {
                app.ui.status = Status::Ready;
                app.ui.status_msg.clear();
                now_changed(app);
            }
        }
        "players" => {
            let player = |p: &Value| Player {
                id: text(p, "id"),
                name: text(p, "name"),
                title: text(p, "title"),
                artists: text(p, "artists"),
                img: text(p, "img"),
                paused: flag(p, "paused"),
            };
            let players: Vec<Player> = v.get("items").map(|a| a.array()).unwrap_or(&[]).iter().map(player).collect();
            // Rows that moved under a press would be chosen by mistake.
            if !players.iter().map(|p| &p.id).eq(app.ui.players.iter().flatten().map(|p| &p.id)) {
                app.ui.hover = None;
                app.ui.pressed = None;
            }
            app.ui.players = Some(players);
            prune_covers(app);
            now_changed(app);
        }
        "state" => {
            if app.ahead.at.is_some_and(|t| t.elapsed() > AHEAD_FOR) {
                app.ahead = Ahead::default();
            }
            let active = flag(&v, "active");
            let ctx = if active { text(&v, "ctx") } else { String::new() };
            if ctx != app.ui.now.ctx {
                forget_player(app);
            }
            let n = &mut app.ui.now;
            if active {
                let can = |k: &str| v.get("can").is_some_and(|c| flag(c, k));
                n.active = true;
                n.paused = v.get("paused").and_then(Value::bool).unwrap_or(true);
                n.pos_ms = v.get("pos").and_then(Value::f64).unwrap_or(0.0);
                n.dur_ms = v.get("dur").and_then(Value::f64).unwrap_or(0.0);
                n.at = Instant::now();
                n.shuffle = flag(&v, "shuffle");
                n.repeat = v.get("repeat").and_then(Value::f64).unwrap_or(0.0) as u8;
                n.ctx = ctx;
                n.name = text(&v, "name");
                n.artists = text(&v, "artists");
                n.uri = text(&v, "uri");
                n.img = text(&v, "img");
                n.can = Can {
                    toggle: can("toggle"),
                    prev: can("prev"),
                    next: can("next"),
                    seek: can("seek"),
                    shuffle: can("shuffle"),
                    repeat: can("repeat"),
                    volume: can("volume"),
                };
                let by = |k: &str| v.get("by").map(|b| By::from(&text(b, k))).unwrap_or_default();
                n.by = (by("shuffle"), by("repeat"));
                if n.img.is_empty() {
                    // This song has no cover, rather than one on its way.
                    app.ui.tint = None;
                }
            } else {
                *n = Playing::default();
            }
            if let Some(s) = app.ahead.shuffle {
                if n.shuffle == s {
                    app.ahead.shuffle = None;
                } else {
                    n.shuffle = s;
                }
            }
            if let Some(r) = app.ahead.repeat {
                if n.repeat == r {
                    app.ahead.repeat = None;
                } else {
                    n.repeat = r;
                }
            }
            prune_covers(app);
            now_changed(app);
        }
        "volume" => {
            // Not under a drag, which is setting it.
            let dragged = app.ui.drag.is_some_and(|d| d.0 == Act::Volume);
            if let Some(x) = v.get("v").and_then(Value::f64).filter(|_| !dragged) {
                app.ui.volume = x.clamp(0.0, 1.0) as f32;
                if app.ui.volume > 0.001 {
                    app.ui.muted_from = None;
                }
                invalidate(app.panel);
            }
        }
        // A command failed; the engine sends the real state next, which replaces any guess.
        "error" => {
            app.ahead = Ahead::default();
            toast(app, text(&v, "msg"));
        }
        "image" => {
            let key = text(&v, "key");
            // The size is checked before anything is worked out from it.
            let size = v.get("size").and_then(Value::u64).filter(|s| *s <= panel::COVER_MAX as u64).unwrap_or(0) as u32;
            let px = v.get("px").and_then(Value::str).and_then(base64).unwrap_or_default();
            if let Some(img) = app.ui.images.get_mut(&key) {
                if size > 0 && px.len() == (size * size * 4) as usize {
                    img.size = size;
                    img.px = px;
                    img.bmp = None;
                    img.failed = None;
                    invalidate(app.panel);
                    if key == app.ui.now.img {
                        sync_band(app);
                    }
                } else {
                    // Asked for again a little later, rather than left blank until a restart.
                    img.failed = Some(Instant::now());
                }
            }
        }
        "log" => debug_log(&text(&v, "msg")),
        "engineFailed" => {
            app.ui.status = Status::Failed;
            app.ui.status_msg = text(&v, "msg");
            app.ui.forget_pending();
            now_changed(app);
        }
        _ => {}
    }
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let text = text.trim().as_bytes();
    if text.is_empty() || !text.len().is_multiple_of(4) {
        return None;
    }
    let pad = text.iter().rev().take_while(|&&c| c == b'=').count();
    if pad > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut buf, mut bits) = (0u32, 0);
    for &c in &text[..text.len() - pad] {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buf = (buf << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
}

fn start_engine(app: &mut App) {
    engine::start(app.main, WM_ENGINE);
}

/// Stops the engine. What's playing is cleared, and covers on their way are asked for again once
/// it is back.
fn stop_engine(app: &mut App) {
    engine::stop();
    app.ui.status = Status::Starting;
    app.ui.now = Playing::default();
    app.ui.players = None;
    app.ui.forget_pending();
    app.ahead = Ahead::default();
}

// ---- Actions ----------------------------------------------------------------------------------

fn act(app: &mut App, a: Act) {
    let n = &app.ui.now;
    let can = if n.active { n.can } else { Can::default() };
    match a {
        Act::Retry => {
            stop_engine(app);
            start_engine(app);
        }
        Act::Toggle if can.toggle => {
            engine::send("{\"t\":\"toggle\"}".into());
            // Show the change at once; the player's state confirms it a moment later.
            let pos = n.position(Instant::now());
            let now = &mut app.ui.now;
            now.pos_ms = pos;
            now.at = Instant::now();
            now.paused = !now.paused;
            sync_tick(app);
        }
        Act::Prev if can.prev => engine::send("{\"t\":\"prev\"}".into()),
        Act::Next if can.next => engine::send("{\"t\":\"next\"}".into()),
        // Shown at once and sent as the value shown, so the app alone decides what comes next.
        // The player's own button: only it knows what comes next.
        Act::Shuffle if can.shuffle && n.by.0 != By::Set => {
            if n.by.0 == By::Blind {
                toast(app, tr("Pressed shuffle in the player", "Aleatorio pulsado en el reproductor"));
            }
            engine::send("{\"t\":\"shuffle\",\"on\":true}".into());
        }
        Act::Repeat if can.repeat && matches!(n.by.1, By::Press | By::Blind) => {
            if n.by.1 == By::Blind {
                toast(app, tr("Pressed repeat in the player", "Repetir pulsado en el reproductor"));
            }
            engine::send("{\"t\":\"repeat\",\"mode\":1}".into());
        }
        Act::Shuffle if can.shuffle => {
            let on = !n.shuffle;
            app.ui.now.shuffle = on;
            app.ahead.shuffle = Some(on);
            app.ahead.touch();
            engine::send(format!("{{\"t\":\"shuffle\",\"on\":{on}}}"));
        }
        Act::Repeat if can.repeat => {
            // Off, the list, the song.
            let mode = if n.by.1 == By::One { 2 - n.repeat.min(2) } else { (n.repeat + 1) % 3 };
            app.ui.now.repeat = mode;
            app.ahead.repeat = Some(mode);
            app.ahead.touch();
            engine::send(format!("{{\"t\":\"repeat\",\"mode\":{mode}}}"));
        }
        Act::VolumeMenu if can.volume => app.ui.vol_open = !app.ui.vol_open,
        Act::Mute if can.volume => {
            let v = match app.ui.muted_from.take() {
                Some(before) if app.ui.volume <= 0.001 => before.max(0.05),
                _ => {
                    app.ui.muted_from = Some(app.ui.volume);
                    0.0
                }
            };
            set_volume(app, v);
        }
        // Shown at once; the engine's state brings the position and what the player can do.
        Act::Player(i) => {
            let Some(pl) = app.ui.players.as_ref().and_then(|l| l.get(i)).cloned() else { return };
            engine::send(format!("{{\"t\":\"select\",\"id\":{}}}", js(&pl.id)));
            if !(app.ui.now.active && app.ui.now.ctx == pl.id) {
                forget_player(app);
                let now = &mut app.ui.now;
                now.active = true;
                now.ctx = pl.id;
                now.name = pl.title;
                now.artists = pl.artists;
                now.img = pl.img;
                now.paused = pl.paused;
                now.pos_ms = 0.0;
                now.dur_ms = 0.0;
                now.uri.clear();
            }
        }
        Act::Back => {
            app.ui.view = View::Main;
            app.ui.scroll = app.ui.main_scroll;
        }
        Act::Settings => {
            if app.ui.view == View::Main {
                app.ui.main_scroll = app.ui.scroll;
            }
            app.ui.scroll = 0.0;
            app.ui.flags.startup = store::starts_with_windows();
            app.ui.view = View::Settings;
        }
        Act::Theme(i) => {
            app.ui.flags.theme = i;
            store::set_u32("Theme", i as u32);
            apply_theme(app);
        }
        Act::Accent(i) => {
            app.ui.flags.accent = i;
            store::set_u32("Accent", i as u32);
            apply_theme(app);
        }
        Act::CoverColour => {
            app.ui.flags.cover_colour = !app.ui.flags.cover_colour;
            store::set_u32("CoverColour", app.ui.flags.cover_colour as u32);
        }
        Act::Glass => {
            app.ui.flags.glass = !app.ui.flags.glass;
            store::set_u32("Glass", app.ui.flags.glass as u32);
            remake(app);
        }
        Act::BandText => {
            app.ui.flags.band_text = !app.ui.flags.band_text;
            store::set_u32("BandText", app.ui.flags.band_text as u32);
        }
        Act::Startup => {
            store::set_start_with_windows(!store::starts_with_windows());
            app.ui.flags.startup = store::starts_with_windows();
        }
        Act::Quit => unsafe {
            // Posted: the window's teardown needs the app's state, which is in use here.
            let _ = PostMessageW(Some(app.main), WM_QUIT_APP, WPARAM(0), LPARAM(0));
        },
        _ => {}
    }
    now_changed(app);
}

fn set_volume(app: &mut App, v: f32) {
    if !(app.ui.now.active && app.ui.now.can.volume) {
        return;
    }
    let v = v.clamp(0.0, 1.0);
    app.ui.volume = v;
    if v > 0.001 {
        app.ui.muted_from = None;
    }
    engine::send(format!("{{\"t\":\"volume\",\"v\":{v}}}"));
    invalidate(app.panel);
}

/// The flyout's keys. Tab and Shift+Tab move between the controls, Up and Down between the rows
/// of a list, Enter presses the focused control and Space too (play or pause when nothing is
/// focused). Left and Right move a focused slider, else go to the previous or next song; Home and
/// End go to the first and last control; Escape closes the volume pop-up, goes back or hides.
fn panel_key(a: &mut App, key: VIRTUAL_KEY, shift: bool) {
    match key {
        VK_ESCAPE => {
            if a.ui.vol_open {
                a.ui.vol_open = false;
                a.ui.focus = Some(Act::VolumeMenu);
            } else if a.ui.view != View::Main {
                act(a, Act::Back);
                a.ui.focus = None;
            } else {
                hide_panel(a);
            }
        }
        VK_TAB => a.ui.move_focus(shift),
        VK_RETURN | VK_SPACE => match a.ui.focus.filter(|f| !f.slider()) {
            Some(f) if a.ui.keyboard => {
                act(a, f);
                // The view changed under the focus: the new one starts at its first control.
                if matches!(f, Act::Back | Act::Settings) {
                    a.ui.focus = None;
                } else if f == Act::VolumeMenu && a.ui.vol_open {
                    a.ui.focus = None;
                    a.ui.move_focus(false);
                }
            }
            _ if key == VK_SPACE => act(a, Act::Toggle),
            _ => {}
        },
        VK_DOWN | VK_UP if a.ui.keyboard && a.ui.move_row(key == VK_UP) => {}
        VK_DOWN => glide(a, panel::STEP),
        VK_UP => glide(a, -panel::STEP),
        VK_NEXT => {
            let d = a.ui.viewport * 0.6;
            glide(a, d);
        }
        VK_PRIOR => {
            let d = -a.ui.viewport * 0.6;
            glide(a, d);
        }
        VK_RIGHT | VK_LEFT => {
            let sign = if key == VK_RIGHT { 1.0 } else { -1.0 };
            match a.ui.focus.filter(|f| f.slider() && a.ui.keyboard) {
                Some(Act::Seek) if a.ui.now.can.seek && a.ui.now.dur_ms > 0.0 => {
                    let pos = a.ui.now.position(Instant::now());
                    let ms = (pos + sign * 5000.0).clamp(0.0, a.ui.now.dur_ms);
                    engine::send(format!("{{\"t\":\"seek\",\"ms\":{}}}", ms.round()));
                    a.ui.now.pos_ms = ms;
                    a.ui.now.at = Instant::now();
                }
                Some(Act::Volume) => {
                    let v = (a.ui.volume + sign as f32 * 0.05).clamp(0.0, 1.0);
                    set_volume(a, v);
                }
                Some(_) => {}
                None => act(a, if key == VK_RIGHT { Act::Next } else { Act::Prev }),
            }
        }
        VK_HOME | VK_END => {
            a.ui.focus = None;
            a.ui.move_focus(key == VK_END);
        }
        _ => return,
    }
    invalidate(a.panel);
}

fn finish_drag(app: &mut App) {
    let Some((a, v)) = app.ui.drag.take() else { return };
    unsafe {
        let _ = ReleaseCapture();
    }
    match a {
        Act::Seek => {
            let ms = v as f64 * app.ui.now.dur_ms;
            engine::send(format!("{{\"t\":\"seek\",\"ms\":{}}}", ms.round()));
            app.ui.now.pos_ms = ms;
            app.ui.now.at = Instant::now();
        }
        Act::Volume => set_volume(app, v),
        _ => {}
    }
    invalidate(app.panel);
}

/// The widget's and tray icon's right-click menu, which holds only Quit. A native menu, like the
/// taskbar's own, drawn light or dark to match the taskbar. Not called while the app's state is
/// borrowed: the menu runs its own message loop.
fn quit_menu() {
    let Some((main, dark)) = with(|a| {
        if panel_visible(a) {
            hide_panel(a);
        }
        (a.main, !a.taskbar_light)
    }) else {
        return;
    };
    const QUIT: usize = 1;
    unsafe {
        menu_theme(dark);
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, QUIT, &windows::core::HSTRING::from(tr("Quit Aux Universal", "Salir de Aux Universal")));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // The menu closes when focus leaves it only if its owner is in front.
        let _ = SetForegroundWindow(main);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, None, main, None);
        let _ = PostMessageW(Some(main), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        if cmd.0 as usize == QUIT {
            let _ = PostMessageW(Some(main), WM_QUIT_APP, WPARAM(0), LPARAM(0));
        }
    }
}

/// Sets the app's popup menus light or dark. Windows has no public switch for this: uxtheme's
/// SetPreferredAppMode (ordinal 135) and FlushMenuThemes (136), present since Windows 10 1903.
/// Where they are missing the menu keeps Windows' light look.
fn menu_theme(dark: bool) {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    unsafe {
        let Ok(ux) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return };
        let mode = GetProcAddress(ux, PCSTR(135 as *const u8));
        let flush = GetProcAddress(ux, PCSTR(136 as *const u8));
        if let (Some(mode), Some(flush)) = (mode, flush) {
            let mode: extern "system" fn(i32) -> i32 = std::mem::transmute(mode);
            let flush: extern "system" fn() = std::mem::transmute(flush);
            mode(if dark { 2 } else { 3 }); // ForceDark, ForceLight
            flush();
        }
    }
}

// ---- Window procedures ------------------------------------------------------------------------

extern "system" fn main_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_TRAY => {
                let event = (lparam.0 & 0xFFFF) as u32;
                match event {
                    // A click opens the flyout; right-click offers Quit, as on the widget.
                    NIN_SELECT | NIN_KEYSELECT => {
                        with(toggle_panel);
                    }
                    WM_CONTEXTMENU => quit_menu(),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_ENGINE => {
                while let Some(m) = engine::next_message() {
                    with(|a| on_engine(a, &m));
                }
                LRESULT(0)
            }
            WM_SHOW => {
                with(show_panel);
                LRESULT(0)
            }
            WM_QUIT_APP => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_BUTTONS => {
                with(|a| {
                    if a.band.as_mut().is_some_and(|b| b.take_buttons()) {
                        sync_band(a);
                    }
                });
                LRESULT(0)
            }
            WM_TIMER => {
                if wparam.0 == T_BAND {
                    with(sync_band);
                } else if wparam.0 == T_RELAYOUT || wparam.0 == T_WATCH {
                    if wparam.0 == T_RELAYOUT {
                        let _ = KillTimer(Some(hwnd), T_RELAYOUT);
                    }
                    with(|a| {
                        let watch = wparam.0 == T_WATCH;
                        if let Some(b) = a.band.as_mut().filter(|b| b.visible()) {
                            if !watch || b.taskbar_changed() {
                                b.relayout();
                                sync_band(a);
                            }
                        } else if watch && !a.band.as_ref().is_some_and(|b| b.placed()) {
                            // Not placed yet: past the grace time the tray icon stands in.
                            sync_band(a);
                        }
                    });
                }
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                with(apply_theme);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            // Only Quit (in Settings) ends the app: a stray WM_CLOSE, such as Alt+F4 while this hidden
            // window has the focus, would otherwise quit without a word.
            WM_CLOSE => LRESULT(0),
            WM_ENDSESSION => {
                if wparam.0 != 0 {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                with(|a| {
                    if a.tray {
                        let _ = Shell_NotifyIconW(NIM_DELETE, &nid(a));
                    }
                });
                engine::stop();
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => {
                let (created, shell) = with(|a| (a.taskbar_created, a.shell_hook)).unwrap_or((0, 0));
                if shell != 0 && msg == shell {
                    // An app window opened, closed or was replaced: its taskbar button came or
                    // went, after a short animation.
                    if matches!(wparam.0 as u32, HSHELL_WINDOWCREATED | HSHELL_WINDOWDESTROYED | HSHELL_WINDOWREPLACED) {
                        SetTimer(Some(hwnd), T_RELAYOUT, 600, None);
                    }
                    return LRESULT(0);
                }
                if created != 0 && msg == created {
                    // Explorer restarted: the taskbar widget (or the fallback icon) goes back in.
                    with(|a| {
                        if a.tray {
                            update_tray(a, true, false);
                        }
                        if let Some(b) = a.band.as_mut().filter(|b| b.alive()) {
                            b.attach();
                        }
                        sync_band(a);
                    });
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
    }
}

fn dip_point(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    let s = panel_scale(hwnd);
    (x / s, y / s)
}

extern "system" fn panel_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                if with(paint).is_none() {
                    let _ = ValidateRect(Some(hwnd), None);
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_CLOSE => {
                if with(hide_panel).is_none() {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                LRESULT(0)
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                    with(|a| {
                        if panel_visible(a) {
                            hide_panel(a);
                        }
                    });
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = dip_point(hwnd, lparam);
                with(|a| {
                    if !a.tracking_leave {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        a.tracking_leave = true;
                    }
                    if a.ui.drag.is_some() || a.ui.pressed.is_some() {
                        a.ui.touched = (x, y);
                    }
                    if let Some((d, _)) = a.ui.drag {
                        let v = a.ui.slider_value(d, x);
                        a.ui.drag = Some((d, v));
                        if d == Act::Volume {
                            set_volume(a, v);
                        }
                        invalidate(hwnd);
                        return;
                    }
                    if wparam.0 & 1 == 0 {
                        // Let go outside the flyout, which isn't told of that.
                        a.ui.pressed = None;
                    }
                    let h = a.ui.hit(x, y);
                    if h != a.ui.hover {
                        a.ui.hover = h;
                        invalidate(hwnd);
                    }
                });
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                with(|a| {
                    a.tracking_leave = false;
                    if a.ui.drag.is_none() && a.ui.hover.take().is_some() {
                        invalidate(hwnd);
                    }
                });
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let shape = with(|a| match a.ui.hover {
                    None if a.ui.drag.is_none() => IDC_ARROW,
                    _ => IDC_HAND,
                });
                let cur = LoadCursorW(None, shape.unwrap_or(IDC_ARROW)).ok();
                SetCursor(cur);
                LRESULT(1)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = dip_point(hwnd, lparam);
                with(|a| {
                    // The pointer is in use: the focus ring hides (the focus moves to what was
                    // clicked, so Tab goes on from there).
                    a.ui.keyboard = false;
                    a.ui.touched = (x, y);
                    if let Some(h) = a.ui.hit(x, y) {
                        a.ui.focus = Some(h);
                    }
                    // A click away from the volume pop-up only closes it.
                    if a.ui.vol_open && a.ui.off_volume_menu(x, y) {
                        a.ui.vol_open = false;
                        a.ui.hover = a.ui.hit(x, y);
                        invalidate(hwnd);
                        return;
                    }
                    let h = a.ui.hit(x, y);
                    match h {
                        Some(s) if s.slider() => {
                            let v = a.ui.slider_value(s, x);
                            a.ui.drag = Some((s, v));
                            SetCapture(hwnd);
                            if s == Act::Volume {
                                set_volume(a, v);
                            }
                        }
                        _ => a.ui.pressed = h,
                    }
                    invalidate(hwnd);
                });
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = dip_point(hwnd, lparam);
                with(|a| {
                    if a.ui.drag.is_some() {
                        finish_drag(a);
                        return;
                    }
                    let pressed = a.ui.pressed.take();
                    if let Some(hit) = a.ui.hit(x, y).filter(|&h| pressed == Some(h)) {
                        act(a, hit);
                        a.ui.hover = a.ui.hit(x, y);
                    }
                    invalidate(hwnd);
                });
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                with(|a| {
                    if a.ui.drag.is_some() {
                        finish_drag(a);
                    }
                });
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
                let mut pt = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
                let _ = ScreenToClient(hwnd, &mut pt);
                let s = panel_scale(hwnd);
                with(|a| {
                    if a.ui.in_dock(pt.x as f32 / s, pt.y as f32 / s) {
                        // Over the player: the wheel sets the volume, 5% a notch.
                        let v = (a.ui.volume + delta * 0.05).clamp(0.0, 1.0);
                        set_volume(a, v);
                    } else {
                        let step = wheel_step(a);
                        glide(a, -delta * step);
                    }
                });
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let key = VIRTUAL_KEY(wparam.0 as u16);
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                with(|a| panel_key(a, key, shift));
                LRESULT(0)
            }
            WM_GETOBJECT if lparam.0 as i32 == OBJID_CLIENT.0 => {
                with(|a| access::object_result(a, hwnd, wparam)).unwrap_or(LRESULT(0))
            }
            access::WM_ACCESS_ACTION | access::WM_ACCESS_FOCUS => {
                with(|a| {
                    let id = wparam.0 as i32;
                    let Some(c) = a.ui.controls().into_iter().find(|c| c.action.child_id() == id) else { return };
                    a.ui.focus = Some(c.action);
                    if msg == access::WM_ACCESS_ACTION && !c.action.slider() {
                        act(a, c.action);
                    }
                    invalidate(a.panel);
                });
                LRESULT(0)
            }
            WM_TIMER => {
                match wparam.0 {
                    T_TICK => {
                        with(|a| sync_tick(a));
                        invalidate(hwnd);
                    }
                    T_FADE => {
                        with(fade_step);
                    }
                    T_TOAST => {
                        let _ = KillTimer(Some(hwnd), T_TOAST);
                        with(|a| a.ui.toast = None);
                        invalidate(hwnd);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let r = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                with(|a| {
                    if panel_visible(a) {
                        remake(a);
                    }
                });
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

extern "system" fn shadow_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CLOSE => LRESULT(0),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// Release builds abort on a panic; record it first, in a log kept under 64 KB.
fn log_panics() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let path = store::data_dir().join("crash.log");
        let _ = std::fs::create_dir_all(store::data_dir());
        let append = std::fs::metadata(&path).map_or(true, |m| m.len() < 64 * 1024);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).write(true).append(append).truncate(!append).open(&path) {
            use std::io::Write;
            let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let _ = writeln!(f, "{secs} aux-universal {} {info}", env!("CARGO_PKG_VERSION"));
        }
        default(info);
    }));
}

fn main() {
    log_panics();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        #[cfg(debug_assertions)]
        {
            let args: Vec<String> = std::env::args().collect();
            if let Some(i) = args.iter().position(|a| a == "--preview") {
                preview::run(args.get(i + 1));
                return;
            }
        }
        // One copy only: a second launch opens the running copy's flyout.
        let _mutex = CreateMutexW(None, true, &windows::core::HSTRING::from(format!("Local\\AuxUniversal{}", store::profile_suffix())));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(h) = FindWindowW(MAIN_CLASS, PCWSTR::null()) {
                let _ = PostMessageW(Some(h), WM_SHOW, WPARAM(0), LPARAM(0));
            }
            return;
        }
        let inst: HINSTANCE = GetModuleHandleW(None).map(|m| m.into()).unwrap_or_default();
        let arrow = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        for (class, proc_) in [
            (MAIN_CLASS, main_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT),
            (PANEL_CLASS, panel_proc),
            (SHADOW_CLASS, shadow_proc),
            (band::CLASS, band_proc),
        ] {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: inst,
                lpszClassName: class,
                hCursor: arrow,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
        let Ok(main) = CreateWindowExW(WINDOW_EX_STYLE(0), MAIN_CLASS, w!("Aux Universal"), WS_OVERLAPPED, 0, 0, 0, 0, None, None, Some(inst), None)
        else {
            return;
        };
        let Ok(panel) = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED, PANEL_CLASS, w!("Aux Universal"), WS_POPUP, 0, 0, 300, 600,
            None, None, Some(inst), None)
        else {
            return;
        };
        let Ok(gfx) = Gfx::new() else { return };
        let flags = panel::Flags {
            startup: store::starts_with_windows(),
            theme: store::theme(),
            accent: store::get_u32("Accent", 0) as usize % gfx::ACCENTS.len(),
            band_text: store::get_u32("BandText", 1) != 0,
            cover_colour: store::get_u32("CoverColour", 0) != 0,
            glass: store::get_u32("Glass", 0) != 0,
        };
        let (theme, light) = read_theme(&flags);
        apply_dwm(panel, &theme, false);
        let app = App {
            main,
            panel,
            gfx,
            canvas: None,
            glass: false,
            shadow: None,
            theme,
            taskbar_light: light,
            ui: Ui::new(flags),
            icon: None,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            shell_hook: if RegisterShellHookWindow(main).as_bool() { RegisterWindowMessageW(w!("SHELLHOOK")) } else { 0 },
            hidden_at: Instant::now() - Duration::from_secs(1),
            shown_at: Instant::now(),
            anchor: POINT::default(),
            target: RECT::default(),
            grow_up: true,
            fading: false,
            tracking_leave: false,
            tray: false,
            glide_at: Instant::now(),
            ahead: Ahead::default(),
            band_at: Instant::now(),
            tip: String::new(),
            anchor_at: None,
            inst,
            band: None,
            access_used: false,
            access: access::Announcements::default(),
        };
        APP.with(|c| *c.borrow_mut() = Some(app));
        with(|a| {
            start_engine(a);
            sync_band(a);
        });
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // Release the windows' Direct2D objects now, while the process is whole. Left to the
        // thread-local's destructor, they are released during process exit, after Direct3D's
        // worker threads have gone, and that release fails (0xC000000D, logged as a crash).
        APP.with(|c| drop(c.borrow_mut().take()));
    }
}

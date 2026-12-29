//! Interactive tray flyout card (pure Win32 + GDI/DWM).
//!
//! A borderless popup that runs on the app's existing message loop and reports
//! clicks back to the main window as `FlyoutAction` messages.
//!
//! The process has no DPI manifest, so Windows would bitmap-stretch this window
//! on scaled displays. Every entry point therefore switches the thread to
//! per-monitor awareness first (`DpiScope`), and all coordinates here are
//! physical pixels, which is also what `Shell_NotifyIconGetRect` returns.

use core::ffi::c_void;
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontIndirectW, DeleteDC,
    DeleteObject, DrawTextW, EndPaint, GdiFlush, GetMonitorInfoW, GetTextExtentPoint32W,
    GetTextMetricsW, InvalidateRect, MonitorFromPoint, MonitorFromRect, ScreenToClient,
    SelectObject, SetBkMode, SetTextColor, UpdateWindow, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    CLEARTYPE_QUALITY, DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_TOP, DT_VCENTER, HBITMAP, HDC, HFONT, HGDIOBJ,
    LOGFONTW, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT,
    SRCCOPY, TEXTMETRICW, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE,
    VK_RETURN, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::tray::TrayState;

const CLASS: PCWSTR = w!("ClockedFlyoutWindow");
const TIMER_TICK: usize = 1;

/// Clicking the tray icon while the flyout is open deactivates it before the
/// click reaches `toggle`, so a toggle this soon after hiding means "close".
const REOPEN_GUARD: Duration = Duration::from_millis(250);

const MAX_ROWS: usize = 4;

// Logical (96 DPI) metrics.
const WIDTH: i32 = 304;
const PAD: i32 = 16;
const ANCHOR_GAP: i32 = 10;
const EDGE_MARGIN: i32 = 12;

#[repr(usize)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlyoutAction {
    TogglePause = 1,
    OpenTimesheet = 2,
    SyncNow = 3,
    OpenSettings = 4,
    SignIn = 5,
    OpenMenu = 6,
}

impl FlyoutAction {
    pub fn from_usize(v: usize) -> Option<Self> {
        Some(match v {
            1 => Self::TogglePause,
            2 => Self::OpenTimesheet,
            3 => Self::SyncNow,
            4 => Self::OpenSettings,
            5 => Self::SignIn,
            6 => Self::OpenMenu,
            _ => return None,
        })
    }

    /// Actions that open something else dismiss the card; the rest update it in place.
    fn dismisses(self) -> bool {
        !matches!(self, Self::TogglePause | Self::SyncNow)
    }
}

#[derive(Debug, Clone)]
pub struct FlyoutSnapshot {
    pub state: TrayState,
    /// Seconds tracked today at the moment the snapshot was taken.
    pub today_secs: i64,
    pub target_hours: f64,
    pub subtitle: String,
    pub breakdown: Vec<(String, i64)>,
    pub configured: bool,
    pub has_timesheet_url: bool,
    pub syncing: bool,
}

/// Format a running counter, e.g. `3h 42m 18s`, `42m 18s`, `18s`.
pub fn format_hms(secs: i64) -> String {
    let secs = secs.max(0);
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h > 0 {
        format!("{h}h {m:02}m {s:02}s")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

fn format_target(hours: f64) -> String {
    if hours.fract().abs() < 1e-9 {
        format!("/ {}h", hours as i64)
    } else {
        format!("/ {hours:.1}h")
    }
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

struct Flyout {
    hwnd: HWND,
    main_hwnd: HWND,
    action_msg: u32,
    snapshot: FlyoutSnapshot,
    snapshot_at: Instant,
    anchor: Option<RECT>,
    work: RECT,
    dpi: i32,
    dark: bool,
    /// Windows 11 draws the border and rounds the corners; Windows 10 does neither.
    native_border: bool,
    fonts: Fonts,
    layout: Layout,
    visible: bool,
    hover: Option<FlyoutAction>,
    pressed: Option<FlyoutAction>,
    tracking_mouse: bool,
}

thread_local! {
    static FLYOUT: RefCell<Option<Flyout>> = const { RefCell::new(None) };
    static LAST_HIDDEN_AT: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Run `f` on the live flyout, if any. `f` must not call anything that sends
/// window messages: those re-enter `wndproc`, which borrows the same cell.
fn with_flyout<R>(f: impl FnOnce(&mut Flyout) -> R) -> Option<R> {
    FLYOUT.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Open the flyout, or close it if it is open (or was dismissed by this click).
/// `anchor_rect` is in physical screen pixels, as `tray::icon_rect` returns.
pub fn toggle(
    main_hwnd: HWND,
    action_msg: u32,
    anchor_rect: Option<RECT>,
    snapshot: FlyoutSnapshot,
) {
    if with_flyout(|f| f.visible).unwrap_or(false) {
        hide();
        return;
    }
    if LAST_HIDDEN_AT
        .get()
        .is_some_and(|at| at.elapsed() < REOPEN_GUARD)
    {
        return;
    }

    let _dpi_scope = DpiScope::enter();
    let Some(hwnd) = existing_or_new_window() else {
        return;
    };
    let Some((work, dpi)) = target_monitor(anchor_rect, hwnd) else {
        crate::logln!("flyout: no monitor to open on");
        return;
    };
    let dark = is_dark_theme();
    let native_border = apply_chrome(hwnd, dark);
    let fonts = Fonts::new(dpi);
    let layout = Layout::compute(&snapshot, &fonts, dpi);
    let flyout = Flyout {
        hwnd,
        main_hwnd,
        action_msg,
        snapshot,
        snapshot_at: Instant::now(),
        anchor: anchor_rect,
        work,
        dpi,
        dark,
        native_border,
        fonts,
        layout,
        visible: true,
        hover: None,
        pressed: None,
        tracking_mouse: false,
    };
    let (x, y) = flyout.origin();
    let (cx, cy) = (flyout.layout.width, flyout.layout.height);
    FLYOUT.with(|cell| cell.replace(Some(flyout)));

    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            cx,
            cy,
            SWP_SHOWWINDOW | SWP_NOCOPYBITS,
        );
        let _ = InvalidateRect(Some(hwnd), None, false);
        let _ = UpdateWindow(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
    arm_timer(hwnd);
}

/// Refresh the open flyout with new data; does nothing while it is hidden.
pub fn update_if_visible(snapshot: FlyoutSnapshot) {
    let _dpi_scope = DpiScope::enter();
    let moved = with_flyout(|f| {
        if !f.visible {
            return None;
        }
        let old_size = (f.layout.width, f.layout.height);
        f.snapshot = snapshot;
        f.snapshot_at = Instant::now();
        f.layout = Layout::compute(&f.snapshot, &f.fonts, f.dpi);
        let enabled = |a: &FlyoutAction| f.layout.targets().any(|(action, _)| action == *a);
        f.hover = f.hover.filter(enabled);
        f.pressed = f.pressed.filter(enabled);
        let size = (f.layout.width, f.layout.height);
        Some((f.hwnd, (size != old_size).then(|| (f.origin(), size))))
    })
    .flatten();

    let Some((hwnd, resize)) = moved else {
        return;
    };
    unsafe {
        if let Some(((x, y), (cx, cy))) = resize {
            let _ = SetWindowPos(
                hwnd,
                None,
                x,
                y,
                cx,
                cy,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
            );
        }
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    arm_timer(hwnd);
}

pub fn hide() {
    let hwnd = with_flyout(|f| {
        f.hover = None;
        f.pressed = None;
        f.tracking_mouse = false;
        std::mem::take(&mut f.visible).then_some(f.hwnd)
    })
    .flatten();
    if let Some(hwnd) = hwnd {
        LAST_HIDDEN_AT.set(Some(Instant::now()));
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_TICK);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

pub fn destroy() {
    hide();
    if let Some(hwnd) = with_flyout(|f| f.hwnd) {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

// ---------------------------------------------------------------------------
// Window plumbing
// ---------------------------------------------------------------------------

/// Makes the current thread per-monitor DPI aware until dropped.
struct DpiScope(DPI_AWARENESS_CONTEXT);

impl DpiScope {
    fn enter() -> Self {
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for DpiScope {
    fn drop(&mut self) {
        // Null means the switch failed, so there is nothing to restore.
        if !self.0 .0.is_null() {
            unsafe {
                SetThreadDpiAwarenessContext(self.0);
            }
        }
    }
}

fn existing_or_new_window() -> Option<HWND> {
    if let Some(hwnd) = with_flyout(|f| f.hwnd) {
        return Some(hwnd);
    }
    unsafe {
        let hinst = HINSTANCE(GetModuleHandleW(None).ok()?.0);
        ensure_class(hinst);
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            w!("clocked"),
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst),
            None,
        )
        .map_err(|e| crate::logln!("flyout window error: {e}"))
        .ok()
    }
}

fn ensure_class(hinst: HINSTANCE) {
    use std::sync::Once;
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| unsafe {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
}

/// Work area and DPI of the monitor holding `anchor`, or of the primary one.
fn target_monitor(anchor: Option<RECT>, hwnd: HWND) -> Option<(RECT, i32)> {
    unsafe {
        let monitor = match anchor {
            Some(rect) => MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST),
            None => MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY),
        };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        // The hidden window may still sit on another monitor, so ask the target
        // monitor first and the window only as a fallback.
        let (mut dpi, mut dpi_y) = (0u32, 0u32);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y).is_err() || dpi == 0 {
            dpi = GetDpiForWindow(hwnd);
        }
        Some((info.rcWork, if dpi == 0 { 96 } else { dpi as i32 }))
    }
}

/// Top-left corner for a `size` flyout: centred on and above the anchor, below
/// it when there is no room (top taskbar), and always inside the work area.
fn compute_flyout_origin(
    anchor: Option<RECT>,
    work: RECT,
    size: (i32, i32),
    gap: i32,
    margin: i32,
) -> (i32, i32) {
    let (w, h) = size;
    let (x, y) = match anchor {
        Some(a) => {
            let above = a.top.min(work.bottom) - gap - h;
            let y = if above >= work.top {
                above
            } else {
                a.bottom.max(work.top) + gap
            };
            (a.left + (a.right - a.left) / 2 - w / 2, y)
        }
        None => (work.right - margin - w, work.bottom - margin - h),
    };
    // `min` before `max`: a card larger than the work area keeps its top-left visible.
    (
        x.min(work.right - margin - w).max(work.left + margin),
        y.min(work.bottom - gap - h).max(work.top + gap),
    )
}

fn is_dark_theme() -> bool {
    let light = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize")
        .and_then(|key| {
            key.get_value::<u32, _>("SystemUsesLightTheme")
                .or_else(|_| key.get_value::<u32, _>("AppsUseLightTheme"))
        })
        .unwrap_or(1);
    light == 0
}

/// Apply Windows 11 corners and border. Returns whether DWM draws the border.
fn apply_chrome(hwnd: HWND, dark: bool) -> bool {
    fn set<T>(
        hwnd: HWND,
        attr: windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE,
        value: T,
    ) -> bool {
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                attr,
                &value as *const T as *const c_void,
                std::mem::size_of::<T>() as u32,
            )
            .is_ok()
        }
    }
    set(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND);
    set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, dark as i32);
    set(
        hwnd,
        DWMWA_BORDER_COLOR,
        colorref(Palette::new(dark).border),
    )
}

/// Schedule the next tick just after the displayed second changes. Re-arming
/// each time keeps timer drift from making the counter skip a second.
fn arm_timer(hwnd: HWND) {
    let into_second = with_flyout(|f| f.snapshot_at.elapsed().subsec_millis()).unwrap_or(0);
    unsafe {
        SetTimer(Some(hwnd), TIMER_TICK, 1005 - into_second, None);
    }
}

fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn point_from(lp: LPARAM) -> POINT {
    POINT {
        x: (lp.0 & 0xFFFF) as i16 as i32,
        y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
    }
}

fn perform(action: FlyoutAction) {
    let Some((main, msg)) = with_flyout(|f| (f.main_hwnd, f.action_msg)) else {
        return;
    };
    if let Err(e) = unsafe { PostMessageW(Some(main), msg, WPARAM(action as usize), LPARAM(0)) } {
        crate::logln!("flyout action error: {e}");
    }
    if action.dismisses() {
        hide();
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            with_flyout(|f| {
                let (w, h) = (f.layout.width, f.layout.height);
                if let Some(mut canvas) = Canvas::new(w, h) {
                    f.paint(&mut canvas);
                    let _ = BitBlt(hdc, 0, 0, w, h, Some(canvas.dc), 0, 0, SRCCOPY);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER if wp.0 == TIMER_TICK => {
            if with_flyout(|f| f.visible).unwrap_or(false) {
                arm_timer(hwnd);
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                hide();
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let pt = point_from(lp);
            let start_tracking = with_flyout(|f| {
                let hit = f.layout.hit(pt);
                if std::mem::replace(&mut f.hover, hit) != hit {
                    invalidate(hwnd);
                }
                !std::mem::replace(&mut f.tracking_mouse, true)
            });
            if start_tracking == Some(true) {
                let mut event = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut event);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_flyout(|f| {
                f.tracking_mouse = false;
                f.hover = None;
            });
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let pressed = with_flyout(|f| {
                f.pressed = f.layout.hit(point_from(lp));
                f.pressed
            });
            if pressed.flatten().is_some() {
                SetCapture(hwnd);
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            // Taken before ReleaseCapture, which sends WM_CAPTURECHANGED.
            let clicked = with_flyout(|f| {
                let hit = f.layout.hit(point_from(lp));
                f.pressed.take().map(|pressed| (pressed, hit))
            })
            .flatten();
            if let Some((pressed, hit)) = clicked {
                let _ = ReleaseCapture();
                invalidate(hwnd);
                if hit == Some(pressed) {
                    perform(pressed);
                }
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if with_flyout(|f| f.pressed.take()).flatten().is_some() {
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
            // Sent before WM_MOUSEMOVE updates `hover`, so test the live position.
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = ScreenToClient(hwnd, &mut pt);
            let over_target = with_flyout(|f| f.layout.hit(pt)).flatten().is_some();
            let shape = if over_target { IDC_HAND } else { IDC_ARROW };
            SetCursor(LoadCursorW(None, shape).ok());
            LRESULT(1)
        }
        WM_KEYDOWN => {
            let key = wp.0 as u16;
            let auto_repeat = lp.0 & (1 << 30) != 0;
            if key == VK_ESCAPE.0 {
                hide();
            } else if (key == VK_SPACE.0 || key == VK_RETURN.0) && !auto_repeat {
                perform(FlyoutAction::TogglePause);
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            let dark = is_dark_theme();
            if with_flyout(|f| std::mem::replace(&mut f.dark, dark) != dark) == Some(true) {
                apply_chrome(hwnd, dark);
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        // The layout is built for one monitor; reopening recomputes it.
        WM_DISPLAYCHANGE => {
            hide();
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = (wp.0 & 0xFFFF) as i32;
            if with_flyout(|f| f.dpi != dpi).unwrap_or(false) {
                hide();
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let state = FLYOUT.with(|cell| cell.try_borrow_mut().ok().and_then(|mut s| s.take()));
            drop(state);
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ---------------------------------------------------------------------------
// Theme
// ---------------------------------------------------------------------------

// Colours are 0xRRGGBB, which is also the DIB's native pixel layout.
const AMBER: u32 = 0xF5A63C;
const GREEN: u32 = 0x22C55E;
const SLATE: u32 = 0x64748B;

fn colorref(rgb: u32) -> COLORREF {
    COLORREF((rgb & 0xFF) << 16 | (rgb & 0xFF00) | (rgb >> 16) & 0xFF)
}

/// Mix `over` onto `under` with `alpha` in 0..=1.
fn blend(under: u32, over: u32, alpha: f32) -> u32 {
    let channel = |shift: u32| {
        let a = ((under >> shift) & 0xFF) as f32;
        let b = ((over >> shift) & 0xFF) as f32;
        ((a + (b - a) * alpha).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

struct Palette {
    card: u32,
    border: u32,
    text: u32,
    text_dim: u32,
    divider: u32,
    track: u32,
    hover: u32,
}

impl Palette {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                card: 0x1E2028,
                border: 0x313440,
                text: 0xF3F4F6,
                text_dim: 0x9BA1B0,
                divider: 0x2E313D,
                track: 0x2E313D,
                hover: 0x2B2E3A,
            }
        } else {
            Self {
                card: 0xFCFBF9,
                border: 0xE4E2DC,
                text: 0x18181B,
                text_dim: 0x646873,
                divider: 0xE8E6E0,
                track: 0xE8E6E0,
                hover: 0xEFECE6,
            }
        }
    }
}

struct PillStyle {
    label: &'static str,
    bg: u32,
    text: u32,
    dot: u32,
}

fn pill_style(state: TrayState, dark: bool) -> PillStyle {
    let (label, dot, light_colors, dark_colors) = match state {
        TrayState::Tracking => (
            "Tracking",
            GREEN,
            (0xE6F7EC, 0x15803D),
            (0x1B3527, 0x4ADE80),
        ),
        TrayState::Paused => ("Paused", AMBER, (0xFDF2E0, 0xB4690E), (0x382B19, 0xF5B95C)),
        TrayState::Idle => ("Idle", 0x8B91A0, (0xEFEDE8, 0x646873), (0x2B2E3A, 0x9BA1B0)),
    };
    let (bg, text) = if dark { dark_colors } else { light_colors };
    PillStyle {
        label,
        bg,
        text,
        dot,
    }
}

// ---------------------------------------------------------------------------
// GDI helpers
// ---------------------------------------------------------------------------

fn scale(logical: i32, dpi: i32) -> i32 {
    (logical * dpi + 48) / 96
}

struct Fonts {
    hero: HFONT,
    brand: HFONT,
    button: HFONT,
    body: HFONT,
    small: HFONT,
    pill: HFONT,
}

impl Fonts {
    fn new(dpi: i32) -> Self {
        // Segoe UI digits are tabular, so the counter does not jitter.
        let regular = "Segoe UI";
        let semibold = "Segoe UI Semibold";
        Self {
            hero: create_font(regular, 30, 700, dpi),
            brand: create_font(regular, 15, 700, dpi),
            button: create_font(semibold, 13, 600, dpi),
            body: create_font(regular, 13, 400, dpi),
            small: create_font(regular, 12, 400, dpi),
            pill: create_font(semibold, 12, 600, dpi),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for font in [
            self.hero,
            self.brand,
            self.button,
            self.body,
            self.small,
            self.pill,
        ] {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
        }
    }
}

fn create_font(face: &str, size: i32, weight: i32, dpi: i32) -> HFONT {
    let mut lf = LOGFONTW {
        lfHeight: -scale(size, dpi),
        lfWeight: weight,
        lfQuality: CLEARTYPE_QUALITY,
        ..Default::default()
    };
    for (dst, src) in lf.lfFaceName.iter_mut().zip(face.encode_utf16()) {
        *dst = src;
    }
    unsafe { CreateFontIndirectW(&lf) }
}

/// A memory DC that is freed on drop.
struct MemoryDc(HDC);

impl MemoryDc {
    fn new() -> Option<Self> {
        let dc = unsafe { CreateCompatibleDC(None) };
        (!dc.is_invalid()).then_some(Self(dc))
    }
}

impl std::ops::Deref for MemoryDc {
    type Target = HDC;

    fn deref(&self) -> &HDC {
        &self.0
    }
}

impl Drop for MemoryDc {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

fn text_width(dc: HDC, font: HFONT, text: &str) -> i32 {
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut size = SIZE::default();
    unsafe {
        let old = SelectObject(dc, HGDIOBJ(font.0));
        let _ = GetTextExtentPoint32W(dc, &wide, &mut size);
        SelectObject(dc, old);
    }
    size.cx
}

fn font_ascent(dc: HDC, font: HFONT) -> i32 {
    let mut metrics = TEXTMETRICW::default();
    unsafe {
        let old = SelectObject(dc, HGDIOBJ(font.0));
        let _ = GetTextMetricsW(dc, &mut metrics);
        SelectObject(dc, old);
    }
    metrics.tmAscent
}

/// Off-screen 32-bit top-down surface. GDI draws the text; shapes are written
/// straight to the pixels because GDI's own shapes are not anti-aliased.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

impl Canvas {
    fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() || bits.is_null() {
                let _ = DeleteDC(dc);
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                return None;
            }
            let old_bitmap = SelectObject(dc, HGDIOBJ(bitmap.0));
            SetBkMode(dc, TRANSPARENT);
            Some(Self {
                dc,
                bitmap,
                old_bitmap,
                bits: bits as *mut u32,
                width,
                height,
            })
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        unsafe {
            // GDI batches drawing; finish it before touching the memory.
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize)
        }
    }

    fn clear(&mut self, color: u32) {
        self.pixels().fill(color);
    }

    fn fill_rect(&mut self, rect: RECT, color: u32) {
        let (width, height) = (self.width, self.height);
        let (left, right) = (rect.left.clamp(0, width), rect.right.clamp(0, width));
        let pixels = self.pixels();
        for y in rect.top.max(0)..rect.bottom.min(height) {
            let row = (y * width) as usize;
            if left < right {
                pixels[row + left as usize..row + right as usize].fill(color);
            }
        }
    }

    /// Fill the shape where `distance` (signed, in pixels) is negative,
    /// anti-aliasing its edge.
    fn fill_shape(&mut self, bounds: RECT, color: u32, distance: impl Fn(f32, f32) -> f32) {
        let (width, height) = (self.width, self.height);
        let pixels = self.pixels();
        for y in bounds.top.max(0)..bounds.bottom.min(height) {
            for x in bounds.left.max(0)..bounds.right.min(width) {
                let coverage = (0.5 - distance(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    let px = &mut pixels[(y * width + x) as usize];
                    *px = blend(*px, color, coverage);
                }
            }
        }
    }

    fn fill_rounded(&mut self, rect: RECT, radius: f32, color: u32) {
        let half_w = (rect.right - rect.left) as f32 / 2.0;
        let half_h = (rect.bottom - rect.top) as f32 / 2.0;
        let (cx, cy) = (rect.left as f32 + half_w, rect.top as f32 + half_h);
        let radius = radius.min(half_w).min(half_h);
        self.fill_shape(rect, color, |x, y| {
            let dx = (x - cx).abs() - (half_w - radius);
            let dy = (y - cy).abs() - (half_h - radius);
            dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
        });
    }

    fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: u32) {
        let bounds = RECT {
            left: (cx - radius).floor() as i32 - 1,
            top: (cy - radius).floor() as i32 - 1,
            right: (cx + radius).ceil() as i32 + 1,
            bottom: (cy + radius).ceil() as i32 + 1,
        };
        self.fill_shape(bounds, color, |x, y| (x - cx).hypot(y - cy) - radius);
    }

    /// Right-pointing triangle filling `rect`.
    fn fill_play(&mut self, rect: RECT, color: u32) {
        let (left, right) = (rect.left as f32, rect.right as f32);
        let half_h = (rect.bottom - rect.top) as f32 / 2.0;
        let cy = rect.top as f32 + half_h;
        let run = right - left;
        let edge = run.hypot(half_h);
        self.fill_shape(rect, color, |x, y| {
            let slanted = ((x - left) * half_h + (y - cy).abs() * run - run * half_h) / edge;
            slanted.max(left - x)
        });
    }

    /// Alpha-blend a square, straight-alpha BGRA image.
    fn draw_bgra(&mut self, left: i32, top: i32, size: i32, image: &[u8]) {
        let (width, height) = (self.width, self.height);
        let pixels = self.pixels();
        for (i, src) in image.as_chunks::<4>().0.iter().enumerate() {
            let x = left + i as i32 % size;
            let y = top + i as i32 / size;
            if (0..width).contains(&x) && (0..height).contains(&y) {
                let color = (src[2] as u32) << 16 | (src[1] as u32) << 8 | src[0] as u32;
                let px = &mut pixels[(y * width + x) as usize];
                *px = blend(*px, color, src[3] as f32 / 255.0);
            }
        }
    }

    fn text(&self, text: &str, rect: RECT, font: HFONT, color: u32, format: DRAW_TEXT_FORMAT) {
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        if wide.is_empty() {
            return;
        }
        let mut rect = rect;
        unsafe {
            let old = SelectObject(self.dc, HGDIOBJ(font.0));
            SetTextColor(self.dc, colorref(color));
            DrawTextW(
                self.dc,
                &mut wide,
                &mut rect,
                format | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(self.dc, old);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old_bitmap);
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
        }
    }
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

struct FooterButton {
    action: FlyoutAction,
    label: &'static str,
    rect: RECT,
    enabled: bool,
}

#[derive(Default)]
struct Layout {
    width: i32,
    height: i32,
    header: RECT,
    pill: RECT,
    hero: RECT,
    subtitle: RECT,
    cta: RECT,
    rows: Vec<RECT>,
    dividers: Vec<i32>,
    footer: Vec<FooterButton>,
}

impl Layout {
    fn compute(snapshot: &FlyoutSnapshot, fonts: &Fonts, dpi: i32) -> Self {
        let px = |v: i32| scale(v, dpi);
        let Some(dc) = MemoryDc::new() else {
            return Self::default();
        };
        let width = px(WIDTH);
        let (left, right) = (px(PAD), width - px(PAD));
        let band = |top: i32, height: i32| RECT {
            left,
            top: px(top),
            right,
            bottom: px(top) + px(height),
        };

        let header = band(12, 24);
        let pill_label = pill_style(snapshot.state, false).label;
        let pill = RECT {
            left: right - px(29) - text_width(*dc, fonts.pill, pill_label),
            top: header.top + px(1),
            right,
            bottom: header.bottom - px(1),
        };

        let mut dividers = vec![px(159)];
        let mut y = 160;
        let mut rows = Vec::new();
        if !snapshot.breakdown.is_empty() {
            y += 9;
            for _ in snapshot.breakdown.iter().take(MAX_ROWS) {
                rows.push(band(y, 24));
                y += 32;
            }
            y += 3;
            dividers.push(px(y));
            y += 1;
        }

        let (button_top, button_bottom) = (px(y + 4), px(y + 4) + px(28));
        let button = |action, label, left: i32, width: i32, enabled| FooterButton {
            action,
            label,
            rect: RECT {
                left,
                top: button_top,
                right: left + width,
                bottom: button_bottom,
            },
            enabled,
        };
        let label_width = |label: &str| text_width(*dc, fonts.small, label) + px(16);

        // Buttons overhang the padding by their own inset so the labels line up
        // with the card's content edges.
        let mut footer = Vec::new();
        let left_button = if !snapshot.configured {
            Some((FlyoutAction::SignIn, "Sign in"))
        } else if snapshot.has_timesheet_url {
            Some((FlyoutAction::OpenTimesheet, "Timesheet ↗"))
        } else {
            None
        };
        if let Some((action, label)) = left_button {
            footer.push(button(
                action,
                label,
                left - px(8),
                label_width(label),
                true,
            ));
        }
        let mut cursor = right + px(8) - px(28);
        footer.push(button(FlyoutAction::OpenMenu, "⋯", cursor, px(28), true));
        let settings_width = label_width("Settings");
        cursor -= settings_width;
        footer.push(button(
            FlyoutAction::OpenSettings,
            "Settings",
            cursor,
            settings_width,
            true,
        ));
        if snapshot.configured {
            let label = if snapshot.syncing {
                "Syncing…"
            } else {
                "Sync"
            };
            let sync_width = label_width(label);
            footer.push(button(
                FlyoutAction::SyncNow,
                label,
                cursor - sync_width,
                sync_width,
                !snapshot.syncing,
            ));
        }

        Self {
            width,
            height: px(y + 36),
            header,
            pill,
            hero: band(44, 40),
            subtitle: band(84, 18),
            cta: band(111, 36),
            rows,
            dividers,
            footer,
        }
    }

    /// Everything that currently responds to the mouse.
    fn targets(&self) -> impl Iterator<Item = (FlyoutAction, RECT)> + '_ {
        std::iter::once((FlyoutAction::TogglePause, self.cta)).chain(
            self.footer
                .iter()
                .filter(|b| b.enabled)
                .map(|b| (b.action, b.rect)),
        )
    }

    fn hit(&self, pt: POINT) -> Option<FlyoutAction> {
        self.targets()
            .find(|(_, r)| (r.left..r.right).contains(&pt.x) && (r.top..r.bottom).contains(&pt.y))
            .map(|(action, _)| action)
    }
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

impl Flyout {
    fn px(&self, logical: i32) -> i32 {
        scale(logical, self.dpi)
    }

    fn origin(&self) -> (i32, i32) {
        compute_flyout_origin(
            self.anchor,
            self.work,
            (self.layout.width, self.layout.height),
            self.px(ANCHOR_GAP),
            self.px(EDGE_MARGIN),
        )
    }

    fn live_secs(&self) -> i64 {
        let elapsed = match self.snapshot.state {
            TrayState::Tracking => self.snapshot_at.elapsed().as_secs() as i64,
            TrayState::Paused | TrayState::Idle => 0,
        };
        self.snapshot.today_secs.max(0) + elapsed
    }

    fn paint(&self, canvas: &mut Canvas) {
        let palette = Palette::new(self.dark);
        if self.native_border {
            canvas.clear(palette.card);
        } else {
            canvas.clear(palette.border);
            canvas.fill_rect(
                RECT {
                    left: 1,
                    top: 1,
                    right: self.layout.width - 1,
                    bottom: self.layout.height - 1,
                },
                palette.card,
            );
        }
        self.paint_header(canvas, &palette);
        self.paint_hero(canvas, &palette);
        self.paint_cta(canvas);
        self.paint_breakdown(canvas, &palette);
        for &y in &self.layout.dividers {
            let line = RECT {
                left: self.px(PAD),
                top: y,
                right: self.layout.width - self.px(PAD),
                bottom: y + self.px(1),
            };
            canvas.fill_rect(line, palette.divider);
        }
        self.paint_footer(canvas, &palette);
    }

    fn paint_header(&self, canvas: &mut Canvas, palette: &Palette) {
        let header = self.layout.header;
        let logo = self.px(20);
        let logo_top = header.top + (header.bottom - header.top - logo) / 2;
        canvas.draw_bgra(
            header.left,
            logo_top,
            logo,
            &crate::tray::render_icon_bgra(logo as usize, None),
        );
        let title = RECT {
            left: header.left + logo + self.px(8),
            bottom: header.bottom - self.px(1),
            ..header
        };
        canvas.text(
            "clocked",
            title,
            self.fonts.brand,
            palette.text,
            DT_LEFT | DT_VCENTER,
        );

        let style = pill_style(self.snapshot.state, self.dark);
        let pill = self.layout.pill;
        let height = (pill.bottom - pill.top) as f32;
        canvas.fill_rounded(pill, height / 2.0, style.bg);
        canvas.fill_circle(
            (pill.left + self.px(12)) as f32,
            pill.top as f32 + height / 2.0,
            3.0 * self.dpi as f32 / 96.0,
            style.dot,
        );
        let label = RECT {
            left: pill.left + self.px(19),
            bottom: pill.bottom - self.px(1),
            ..pill
        };
        canvas.text(
            style.label,
            label,
            self.fonts.pill,
            style.text,
            DT_LEFT | DT_VCENTER,
        );
    }

    fn paint_hero(&self, canvas: &mut Canvas, palette: &Palette) {
        let hero = self.layout.hero;
        let color = match self.snapshot.state {
            TrayState::Tracking => palette.text,
            TrayState::Paused | TrayState::Idle => blend(palette.card, palette.text, 0.68),
        };
        let time = format_hms(self.live_secs());
        canvas.text(&time, hero, self.fonts.hero, color, DT_LEFT | DT_TOP);

        if self.snapshot.target_hours > 0.0 {
            let baseline_shift =
                font_ascent(canvas.dc, self.fonts.hero) - font_ascent(canvas.dc, self.fonts.button);
            let target = RECT {
                left: hero.left + text_width(canvas.dc, self.fonts.hero, &time) + self.px(8),
                top: hero.top + baseline_shift,
                ..hero
            };
            canvas.text(
                &format_target(self.snapshot.target_hours),
                target,
                self.fonts.button,
                palette.text_dim,
                DT_LEFT | DT_TOP,
            );
        }
        canvas.text(
            &self.snapshot.subtitle,
            self.layout.subtitle,
            self.fonts.body,
            palette.text_dim,
            DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
        );
    }

    fn paint_cta(&self, canvas: &mut Canvas) {
        let tracking = self.snapshot.state == TrayState::Tracking;
        let (label, fill, text) = match (self.snapshot.state, self.dark) {
            (TrayState::Tracking, false) => ("Pause tracking", 0x181A22, 0xFFFFFF),
            (TrayState::Tracking, true) => ("Pause tracking", 0x323644, 0xFFFFFF),
            (TrayState::Paused, _) => ("Resume tracking", AMBER, 0x111216),
            (TrayState::Idle, _) => ("Start tracking", AMBER, 0x111216),
        };
        let over = self.hover == Some(FlyoutAction::TogglePause);
        let fill = match self.pressed {
            Some(FlyoutAction::TogglePause) if over => blend(fill, 0x000000, 0.12),
            None if over => blend(fill, 0xFFFFFF, 0.12),
            _ => fill,
        };
        let cta = self.layout.cta;
        canvas.fill_rounded(cta, self.px(8) as f32, fill);

        let icon_w = self.px(10);
        let icon_h = self.px(12);
        let gap = self.px(8);
        let label_w = text_width(canvas.dc, self.fonts.button, label);
        let left = cta.left + (cta.right - cta.left - icon_w - gap - label_w) / 2;
        let top = cta.top + (cta.bottom - cta.top - icon_h) / 2;
        let icon = RECT {
            left,
            top,
            right: left + icon_w,
            bottom: top + icon_h,
        };
        if tracking {
            let bar = self.px(3);
            canvas.fill_rect(
                RECT {
                    left: icon.left + self.px(1),
                    right: icon.left + self.px(1) + bar,
                    ..icon
                },
                text,
            );
            canvas.fill_rect(
                RECT {
                    left: icon.right - self.px(1) - bar,
                    right: icon.right - self.px(1),
                    ..icon
                },
                text,
            );
        } else {
            canvas.fill_play(icon, text);
        }
        let label_rect = RECT {
            left: icon.right + gap,
            bottom: cta.bottom - self.px(1),
            ..cta
        };
        canvas.text(
            label,
            label_rect,
            self.fonts.button,
            text,
            DT_LEFT | DT_VCENTER,
        );
    }

    fn paint_breakdown(&self, canvas: &mut Canvas, palette: &Palette) {
        let breakdown = &self.snapshot.breakdown;
        let largest = breakdown.iter().map(|(_, secs)| *secs).max().unwrap_or(0);
        let whole = self.snapshot.today_secs.max(largest).max(1);
        for (i, ((name, secs), row)) in breakdown.iter().zip(&self.layout.rows).enumerate() {
            let line = RECT {
                bottom: row.top + self.px(17),
                ..*row
            };
            let time = crate::desktop::format_duration(*secs);
            let time_width = text_width(canvas.dc, self.fonts.small, &time);
            canvas.text(
                &time,
                line,
                self.fonts.small,
                palette.text_dim,
                DT_RIGHT | DT_VCENTER,
            );
            canvas.text(
                name,
                RECT {
                    right: line.right - time_width - self.px(12),
                    ..line
                },
                self.fonts.small,
                palette.text,
                DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
            );

            let track = RECT {
                top: row.bottom - self.px(4),
                ..*row
            };
            let radius = self.px(2) as f32;
            canvas.fill_rounded(track, radius, palette.track);
            if *secs > 0 {
                let full = (track.right - track.left) as f64;
                let filled = (full * *secs as f64 / whole as f64).round() as i32;
                let color = if i < 2 && name != "Other" {
                    AMBER
                } else {
                    SLATE
                };
                canvas.fill_rounded(
                    RECT {
                        right: track.left + filled.max(self.px(4)),
                        ..track
                    },
                    radius,
                    color,
                );
            }
        }
    }

    fn paint_footer(&self, canvas: &mut Canvas, palette: &Palette) {
        for button in &self.layout.footer {
            let rect = button.rect;
            let over = self.hover == Some(button.action);
            let pressed = self.pressed == Some(button.action);
            if button.enabled && over && (pressed || self.pressed.is_none()) {
                let fill = if pressed {
                    blend(palette.hover, palette.text, 0.08)
                } else {
                    palette.hover
                };
                canvas.fill_rounded(rect, self.px(6) as f32, fill);
            }
            let color = if !button.enabled {
                blend(palette.card, palette.text_dim, 0.7)
            } else if over {
                palette.text
            } else {
                palette.text_dim
            };
            if button.action == FlyoutAction::OpenMenu {
                let unit = self.dpi as f32 / 96.0;
                let cx = (rect.left + rect.right) as f32 / 2.0;
                let cy = (rect.top + rect.bottom) as f32 / 2.0;
                for offset in [-4.5, 0.0, 4.5] {
                    canvas.fill_circle(cx + offset * unit, cy, 1.3 * unit, color);
                }
            } else {
                canvas.text(
                    button.label,
                    RECT {
                        bottom: rect.bottom - self.px(1),
                        ..rect
                    },
                    self.fonts.small,
                    color,
                    DT_CENTER | DT_VCENTER,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: RECT = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1140,
    };

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    fn origin(anchor: Option<RECT>, work: RECT) -> (i32, i32) {
        compute_flyout_origin(anchor, work, (300, 200), 10, 12)
    }

    fn snapshot() -> FlyoutSnapshot {
        FlyoutSnapshot {
            state: TrayState::Tracking,
            today_secs: 13_338,
            target_hours: 8.0,
            subtitle: "Since 9:04".into(),
            breakdown: Vec::new(),
            configured: true,
            has_timesheet_url: true,
            syncing: false,
        }
    }

    #[test]
    fn formats_running_counter() {
        assert_eq!(format_hms(13_338), "3h 42m 18s");
        assert_eq!(format_hms(3_600), "1h 00m 00s");
        assert_eq!(format_hms(3_599), "59m 59s");
        assert_eq!(format_hms(62), "1m 02s");
        assert_eq!(format_hms(0), "0s");
        assert_eq!(format_hms(-5), "0s");
    }

    #[test]
    fn formats_target() {
        assert_eq!(format_target(8.0), "/ 8h");
        assert_eq!(format_target(7.5), "/ 7.5h");
    }

    #[test]
    fn action_round_trips_through_usize() {
        for action in [
            FlyoutAction::TogglePause,
            FlyoutAction::OpenTimesheet,
            FlyoutAction::SyncNow,
            FlyoutAction::OpenSettings,
            FlyoutAction::SignIn,
            FlyoutAction::OpenMenu,
        ] {
            assert_eq!(FlyoutAction::from_usize(action as usize), Some(action));
        }
        assert_eq!(FlyoutAction::from_usize(0), None);
        assert_eq!(FlyoutAction::from_usize(7), None);
    }

    #[test]
    fn origin_centres_above_a_bottom_taskbar_icon() {
        let icon = rect(1000, 1140, 1040, 1200);
        assert_eq!(origin(Some(icon), WORK), (870, 930));
    }

    #[test]
    fn origin_clamps_to_the_work_area_edges() {
        assert_eq!(
            origin(Some(rect(1880, 1140, 1920, 1200)), WORK),
            (1608, 930)
        );
        assert_eq!(origin(Some(rect(0, 1140, 40, 1200)), WORK), (12, 930));
    }

    #[test]
    fn origin_drops_below_a_top_taskbar() {
        let work = rect(0, 48, 1920, 1200);
        assert_eq!(origin(Some(rect(1000, 0, 1040, 48)), work), (870, 58));
    }

    #[test]
    fn origin_handles_monitors_left_of_the_primary() {
        let work = rect(-1920, 0, 0, 1040);
        assert_eq!(origin(Some(rect(-60, 1040, -20, 1080)), work), (-312, 830));
    }

    #[test]
    fn origin_without_anchor_is_bottom_right() {
        assert_eq!(origin(None, WORK), (1608, 928));
    }

    #[test]
    fn origin_keeps_top_left_visible_when_the_card_does_not_fit() {
        assert_eq!(origin(None, rect(0, 0, 200, 100)), (12, 10));
    }

    #[test]
    fn layout_grows_with_breakdown_rows_up_to_four() {
        let fonts = Fonts::new(96);
        let height = |rows: usize| {
            let breakdown = vec![("Project".to_string(), 60); rows];
            Layout::compute(
                &FlyoutSnapshot {
                    breakdown,
                    ..snapshot()
                },
                &fonts,
                96,
            )
            .height
        };
        assert_eq!(height(0), 196);
        assert!(height(1) > height(0));
        assert!(height(4) > height(3));
        assert_eq!(height(6), height(4));
    }

    #[test]
    fn footer_targets_follow_account_and_sync_state() {
        let fonts = Fonts::new(96);
        let actions = |snapshot: &FlyoutSnapshot| -> Vec<FlyoutAction> {
            Layout::compute(snapshot, &fonts, 96)
                .targets()
                .map(|(action, _)| action)
                .collect()
        };
        let signed_in = actions(&snapshot());
        assert!(signed_in.contains(&FlyoutAction::OpenTimesheet));
        assert!(signed_in.contains(&FlyoutAction::SyncNow));
        assert!(!signed_in.contains(&FlyoutAction::SignIn));

        let syncing = actions(&FlyoutSnapshot {
            syncing: true,
            ..snapshot()
        });
        assert!(!syncing.contains(&FlyoutAction::SyncNow));

        let signed_out = actions(&FlyoutSnapshot {
            configured: false,
            ..snapshot()
        });
        assert!(signed_out.contains(&FlyoutAction::SignIn));
        assert!(!signed_out.contains(&FlyoutAction::OpenTimesheet));
        assert!(!signed_out.contains(&FlyoutAction::SyncNow));
    }
}

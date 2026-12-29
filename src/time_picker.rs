//! Clock-face time picker, owned by the window that opens it. The dial has 24
//! hours, or 12 and a choice of AM or PM, like the taskbar clock.
//!
//! The answer is posted to the owner as `reply_msg`, with the caller's `field`
//! in WPARAM and the time in LPARAM (see `picked_time`). Cancelling or clicking
//! elsewhere posts nothing.
//!
//! Coordinates are physical pixels unless a name or comment says logical.

use core::ffi::c_void;
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateEllipticRgn,
    CreateFontIndirectW, DeleteDC, DeleteObject, DrawTextW, EndPaint, GdiFlush, GetMonitorInfoW,
    InvalidateRect, MonitorFromRect, ScreenToClient, SelectClipRgn, SelectObject, SetBkMode,
    SetTextColor, UpdateWindow, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY,
    DIB_RGB_COLORS, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HBITMAP, HDC, HFONT,
    HGDIOBJ, LOGFONTW, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    VK_A, VK_BACK, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_P, VK_RETURN, VK_RIGHT, VK_SHIFT,
    VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("ClockedTimePicker");
const TIMER_ANIMATE: usize = 1;
const SWING_TIME: Duration = Duration::from_millis(200);
/// A click on the field that opened the picker first dismisses it, then reaches
/// the field, which should not open it again.
const REOPEN_GUARD: Duration = Duration::from_millis(250);
const DAY: i32 = 24 * 60;

thread_local! {
    static OPEN: Cell<Option<HWND>> = const { Cell::new(None) };
    static DISMISSED: Cell<Option<(usize, Instant)>> = const { Cell::new(None) };
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Show the picker next to `anchor` (screen pixels), replacing any open one.
/// `initial` is in minutes since midnight.
pub fn open(
    owner: HWND,
    reply_msg: u32,
    field: usize,
    anchor: RECT,
    title: &'static str,
    initial: u32,
    dark: bool,
) {
    close();
    let twelve = crate::clock::twelve_hour();
    let _dpi_scope = DpiScope::enter();
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return;
        };
        let hinst = HINSTANCE(module.0);
        ensure_class(hinst);
        let name = wide(title);
        let hwnd = match CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            PCWSTR(name.as_ptr()),
            WS_POPUP,
            anchor.left,
            anchor.top,
            0,
            0,
            Some(owner),
            None,
            Some(hinst),
            None,
        ) {
            Ok(hwnd) => hwnd,
            Err(e) => {
                crate::logln!("time picker window error: {e}");
                return;
            }
        };
        let picker = Box::into_raw(Box::new(Picker {
            owner,
            reply_msg,
            field,
            anchor,
            title,
            dark,
            native_border: apply_chrome(hwnd, dark),
            twelve,
            fonts: RefCell::new(Fonts::new(96)),
            layout: Cell::new(Layout::compute(96, twelve)),
            time: Cell::new(initial % DAY as u32),
            mode: Cell::new(Mode::Hours),
            swing: Cell::new(None),
            hover: Cell::new(None),
            pressed: Cell::new(None),
            picked: Cell::new(false),
            tracking_mouse: Cell::new(false),
            wheel_rest: Cell::new(0),
        }));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, picker as isize);
        OPEN.set(Some(hwnd));

        place(hwnd, &*picker);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
}

/// Dismiss the open picker, if any, without an answer.
pub fn close() {
    if let Some(hwnd) = OPEN.take() {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

/// Whether the picker for `field` was dismissed by the click being handled now.
pub fn just_dismissed(field: usize) -> bool {
    DISMISSED
        .get()
        .is_some_and(|(id, at)| id == field && at.elapsed() < REOPEN_GUARD)
}

/// Read the LPARAM of a reply: minutes since midnight, or `None` for "Off".
pub fn picked_time(lp: LPARAM) -> Option<u32> {
    u32::try_from(lp.0).ok().filter(|m| *m < DAY as u32)
}

/// Minutes since midnight as zero-padded 24-hour `HH:MM`.
pub fn format_hhmm(minutes: u32) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// The next multiple of `step` above `value`, or below it.
pub fn step_to_multiple(value: i32, step: i32, up: bool) -> i32 {
    if up {
        (value.div_euclid(step) + 1) * step
    } else {
        (value - 1).div_euclid(step) * step
    }
}

// ---------------------------------------------------------------------------
// Dial geometry
// ---------------------------------------------------------------------------

// Logical (96 DPI) distances from the centre of the dial.
const DIAL_R: f32 = 108.0;
/// Rings the numbers sit on. The inner one holds 13 to 23 and 00.
const OUTER_RING: f32 = 87.0;
const INNER_RING: f32 = 55.0;
const HUB_R: f32 = 4.0;
/// Too close to the centre for the direction to mean anything.
const DEAD_R: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Hours,
    Minutes,
}

impl Mode {
    fn other(self) -> Self {
        match self {
            Self::Hours => Self::Minutes,
            Self::Minutes => Self::Hours,
        }
    }
}

/// Clockwise turn from 12 o'clock in 0..1, for an offset from the centre.
fn turn_at(dx: f32, dy: f32) -> Option<f32> {
    (dx.hypot(dy) >= DEAD_R)
        .then(|| dx.atan2(-dy) / std::f32::consts::TAU)
        .map(|turn| turn.rem_euclid(1.0))
}

fn hour_at(dx: f32, dy: f32) -> Option<u32> {
    let position = (turn_at(dx, dy)? * 12.0).round() as u32 % 12;
    let inner = dx.hypot(dy) < (OUTER_RING + INNER_RING) / 2.0;
    Some(match (inner, position) {
        (false, 0) => 12,
        (false, hour) => hour,
        (true, 0) => 0,
        (true, hour) => hour + 12,
    })
}

/// The minute at an offset from the centre, rounded to a multiple of `step`.
fn minute_at(dx: f32, dy: f32, step: u32) -> Option<u32> {
    let steps = 60 / step;
    Some((turn_at(dx, dy)? * steps as f32).round() as u32 % steps * step)
}

/// Where the hand points: its turn and the ring its disc sits on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hand {
    turn: f32,
    reach: f32,
}

impl Hand {
    fn at(time: u32, mode: Mode) -> Self {
        let (hour, minute) = (time / 60, time % 60);
        match mode {
            Mode::Hours => Self {
                turn: (hour % 12) as f32 / 12.0,
                reach: ring_of(hour),
            },
            Mode::Minutes => Self {
                turn: minute as f32 / 60.0,
                reach: OUTER_RING,
            },
        }
    }

    /// Part of the way to `to`, going round the shorter way.
    fn towards(self, to: Self, t: f32) -> Self {
        let mut swing = to.turn - self.turn;
        swing -= swing.round();
        Self {
            turn: (self.turn + swing * t).rem_euclid(1.0),
            reach: self.reach + (to.reach - self.reach) * t,
        }
    }

    /// Offset of the disc from the centre.
    fn offset(self) -> (f32, f32) {
        let (sin, cos) = (self.turn * std::f32::consts::TAU).sin_cos();
        (sin * self.reach, -cos * self.reach)
    }

    fn disc_r(self) -> f32 {
        14.5 + 2.5 * (self.reach - INNER_RING) / (OUTER_RING - INNER_RING)
    }
}

fn ring_of(hour: u32) -> f32 {
    if (1..=12).contains(&hour) {
        OUTER_RING
    } else {
        INNER_RING
    }
}

/// The times whose numbers are printed on the dial.
fn marks(mode: Mode) -> impl Iterator<Item = u32> {
    let (count, spacing) = match mode {
        Mode::Hours => (24, 60),
        Mode::Minutes => (12, 5),
    };
    (0..count).map(move |i| i * spacing)
}

fn mark_label(time: u32, mode: Mode) -> String {
    match mode {
        Mode::Hours if time == 0 => "00".to_string(),
        Mode::Hours => (time / 60).to_string(),
        Mode::Minutes => format!("{time:02}"),
    }
}

/// Step the hour or minute, wrapping without touching the other one.
fn stepped(time: u32, mode: Mode, step: i32, up: bool) -> u32 {
    let (hour, minute) = ((time / 60) as i32, (time % 60) as i32);
    let (hour, minute) = match mode {
        Mode::Hours => (step_to_multiple(hour, step, up).rem_euclid(24), minute),
        Mode::Minutes => (hour, step_to_multiple(minute, step, up).rem_euclid(60)),
    };
    (hour * 60 + minute) as u32
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    /// Half of the digital readout, which selects what the dial sets.
    Readout(Mode),
    /// AM, or PM (true).
    Half(bool),
    Dial,
    Off,
    Cancel,
    Ok,
}

#[derive(Clone, Copy, Debug)]
struct Layout {
    dpi: i32,
    width: i32,
    height: i32,
    title: RECT,
    hours: RECT,
    colon: RECT,
    minutes: RECT,
    /// AM and PM, on a twelve-hour dial.
    halves: Option<[RECT; 2]>,
    dial_centre: (f32, f32),
    off: RECT,
    cancel: RECT,
    ok: RECT,
}

impl Layout {
    fn compute(dpi: i32, twelve: bool) -> Self {
        const WIDTH: i32 = 268;
        const PAD: i32 = 16;
        const READOUT: (i32, i32) = (68, 50);
        const COLON_W: i32 = 20;
        const HALF_W: i32 = 42;
        let rect = |left, top, width, height| RECT {
            left: scale(left, dpi),
            top: scale(top, dpi),
            right: scale(left + width, dpi),
            bottom: scale(top + height, dpi),
        };
        let readout_y = 38;
        let halves_w = if twelve { 8 + HALF_W } else { 0 };
        let hours_x = (WIDTH - COLON_W - halves_w) / 2 - READOUT.0;
        let halves_x = hours_x + 2 * READOUT.0 + COLON_W + 8;
        let colon_x = hours_x + READOUT.0;
        let dial_y = readout_y + READOUT.1 + 14 + DIAL_R as i32;
        let footer_y = dial_y + DIAL_R as i32 + 14;
        let unit = dpi as f32 / 96.0;
        Self {
            dpi,
            width: scale(WIDTH, dpi),
            height: scale(footer_y + 32 + PAD, dpi),
            title: rect(PAD, 12, WIDTH - 2 * PAD, 20),
            hours: rect(hours_x, readout_y, READOUT.0, READOUT.1),
            colon: rect(colon_x, readout_y, COLON_W, READOUT.1),
            minutes: rect(colon_x + COLON_W, readout_y, READOUT.0, READOUT.1),
            halves: twelve
                .then(|| [0, 26].map(|below| rect(halves_x, readout_y + below, HALF_W, 24))),
            dial_centre: (WIDTH as f32 / 2.0 * unit, dial_y as f32 * unit),
            off: rect(PAD, footer_y, 52, 32),
            cancel: rect(WIDTH - PAD - 64 - 8 - 76, footer_y, 76, 32),
            ok: rect(WIDTH - PAD - 64, footer_y, 64, 32),
        }
    }

    fn buttons(&self) -> Vec<(Hit, RECT)> {
        let mut buttons = vec![
            (Hit::Readout(Mode::Hours), self.hours),
            (Hit::Readout(Mode::Minutes), self.minutes),
            (Hit::Off, self.off),
            (Hit::Cancel, self.cancel),
            (Hit::Ok, self.ok),
        ];
        if let Some([am, pm]) = self.halves {
            buttons.extend([(Hit::Half(false), am), (Hit::Half(true), pm)]);
        }
        buttons
    }

    /// Logical offset of a point from the centre of the dial.
    fn centre_offset(&self, pt: POINT) -> (f32, f32) {
        let logical = 96.0 / self.dpi as f32;
        (
            (pt.x as f32 + 0.5 - self.dial_centre.0) * logical,
            (pt.y as f32 + 0.5 - self.dial_centre.1) * logical,
        )
    }

    fn hit(&self, pt: POINT) -> Option<Hit> {
        let (dx, dy) = self.centre_offset(pt);
        if dx.hypot(dy) <= DIAL_R {
            return Some(Hit::Dial);
        }
        self.buttons()
            .into_iter()
            .find(|(_, r)| (r.left..r.right).contains(&pt.x) && (r.top..r.bottom).contains(&pt.y))
            .map(|(hit, _)| hit)
    }
}

/// Top-left corner for a popup of `size`: centred under the anchor, above it
/// when there is no room below, and always inside the work area.
fn popup_origin(anchor: RECT, work: RECT, size: (i32, i32), gap: i32) -> (i32, i32) {
    let (w, h) = size;
    let below = anchor.bottom + gap;
    let above = anchor.top - gap - h;
    let y = if below + h > work.bottom && above >= work.top {
        above
    } else {
        below
    };
    let x = (anchor.left + anchor.right - w) / 2;
    // `min` before `max`: a popup larger than the work area keeps its top-left visible.
    (
        x.min(work.right - w).max(work.left),
        y.min(work.bottom - h).max(work.top),
    )
}

// ---------------------------------------------------------------------------
// State and window plumbing
// ---------------------------------------------------------------------------

/// Per-window state, owned by `GWLP_USERDATA`. Win32 calls re-enter `wndproc`,
/// so nothing may stay mutably borrowed across one.
struct Picker {
    owner: HWND,
    reply_msg: u32,
    field: usize,
    anchor: RECT,
    title: &'static str,
    dark: bool,
    /// Windows 11 draws the border and rounds the corners; Windows 10 does neither.
    native_border: bool,
    /// Twelve hours on the dial.
    twelve: bool,
    fonts: RefCell<Fonts>,
    layout: Cell<Layout>,

    /// Minutes since midnight.
    time: Cell<u32>,
    mode: Cell<Mode>,
    /// Start of the change to the current mode, and where the hand was then.
    swing: Cell<Option<(Instant, Hand)>>,

    hover: Cell<Option<Hit>>,
    pressed: Cell<Option<Hit>>,
    /// Whether the current press on the dial has chosen a value.
    picked: Cell<bool>,
    tracking_mouse: Cell<bool>,
    wheel_rest: Cell<i32>,
}

impl Picker {
    fn swing_progress(&self) -> f32 {
        self.swing.get().map_or(1.0, |(start, _)| {
            let t = (start.elapsed().as_secs_f32() / SWING_TIME.as_secs_f32()).min(1.0);
            1.0 - (1.0 - t).powi(3)
        })
    }

    /// The time whose number the hand points at. A twelve-hour dial only has the
    /// outer ring, which holds 1 to 12.
    fn on_dial(&self, time: u32) -> u32 {
        if self.twelve {
            crate::clock::hour_of_12(time / 60) * 60 + time % 60
        } else {
            time
        }
    }

    fn set_half(&self, pm: bool) {
        let half = DAY as u32 / 2;
        self.time.set(self.time.get() % half + pm as u32 * half);
    }

    fn hand(&self) -> Hand {
        let target = Hand::at(self.on_dial(self.time.get()), self.mode.get());
        match self.swing.get() {
            Some((_, from)) => from.towards(target, self.swing_progress()),
            None => target,
        }
    }

    /// Point the hand at the mouse. `fine` picks single minutes.
    fn point_at(&self, pt: POINT, fine: bool) {
        let (dx, dy) = self.layout.get().centre_offset(pt);
        let time = self.time.get();
        let picked = match self.mode.get() {
            Mode::Hours if self.twelve => {
                let half = time / 60 / 12 * 12;
                hour_at(dx, dy).map(|hour| (hour % 12 + half) * 60 + time % 60)
            }
            Mode::Hours => hour_at(dx, dy).map(|hour| hour * 60 + time % 60),
            Mode::Minutes => {
                minute_at(dx, dy, if fine { 1 } else { 5 }).map(|minute| time / 60 * 60 + minute)
            }
        };
        if let Some(time) = picked {
            self.time.set(time);
            self.picked.set(true);
            self.swing.set(None);
        }
    }
}

unsafe fn picker_ref<'a>(hwnd: HWND) -> Option<&'a Picker> {
    (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Picker).as_ref()
}

/// Size the popup for the monitor its anchor is on and move it there.
unsafe fn place(hwnd: HWND, picker: &Picker) {
    let monitor = MonitorFromRect(&picker.anchor, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let work = if GetMonitorInfoW(monitor, &mut info).as_bool() {
        info.rcWork
    } else {
        picker.anchor
    };
    let (mut dpi, mut dpi_y) = (0u32, 0u32);
    if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y).is_err() || dpi == 0 {
        dpi = 96;
    }
    let layout = Layout::compute(dpi as i32, picker.twelve);
    picker.fonts.replace(Fonts::new(layout.dpi));
    picker.layout.set(layout);
    let (x, y) = popup_origin(
        picker.anchor,
        work,
        (layout.width, layout.height),
        scale(6, layout.dpi),
    );
    let _ = SetWindowPos(
        hwnd,
        Some(HWND_TOPMOST),
        x,
        y,
        layout.width,
        layout.height,
        SWP_NOACTIVATE | SWP_NOCOPYBITS,
    );
    invalidate(hwnd);
}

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

fn ensure_class(hinst: HINSTANCE) {
    use std::sync::Once;
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| unsafe {
        let wc = WNDCLASSW {
            // Only Windows 10 shows this; Windows 11 shadows the window itself.
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
}

/// Apply Windows 11 corners and border. Returns whether DWM draws the border.
fn apply_chrome(hwnd: HWND, dark: bool) -> bool {
    fn set<T>(hwnd: HWND, attr: DWMWINDOWATTRIBUTE, value: T) -> bool {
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

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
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

fn shift_held() -> bool {
    unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 }
}

/// Post the answer and close. `picker` is freed afterwards.
unsafe fn finish(picker: &Picker, time: Option<u32>) {
    let reply = LPARAM(time.map_or(-1, |minutes| minutes as isize));
    let field = WPARAM(picker.field);
    if let Err(e) = PostMessageW(Some(picker.owner), picker.reply_msg, field, reply) {
        crate::logln!("time picker reply error: {e}");
    }
    close();
}

unsafe fn set_mode(hwnd: HWND, picker: &Picker, mode: Mode) {
    let from = picker.hand();
    if picker.mode.replace(mode) == mode {
        return;
    }
    let mut animate = BOOL(1);
    let _ = SystemParametersInfoW(
        SPI_GETCLIENTAREAANIMATION,
        0,
        Some(&mut animate as *mut BOOL as *mut c_void),
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
    );
    if animate.as_bool() {
        picker.swing.set(Some((Instant::now(), from)));
        SetTimer(Some(hwnd), TIMER_ANIMATE, 10, None);
    } else {
        picker.swing.set(None);
    }
    invalidate(hwnd);
}

/// Carry out a click on a button. Off, Cancel and OK free `picker`.
unsafe fn activate(hwnd: HWND, picker: &Picker, hit: Hit) {
    match hit {
        Hit::Readout(mode) => set_mode(hwnd, picker, mode),
        Hit::Half(pm) => {
            picker.set_half(pm);
            invalidate(hwnd);
        }
        Hit::Dial => {}
        Hit::Off => finish(picker, None),
        Hit::Cancel => close(),
        Hit::Ok => finish(picker, Some(picker.time.get())),
    }
}

/// Step the hour, or the minute by `minutes`.
fn step(hwnd: HWND, picker: &Picker, minutes: i32, up: bool) {
    let mode = picker.mode.get();
    let by = if mode == Mode::Hours { 1 } else { minutes };
    picker.time.set(stepped(picker.time.get(), mode, by, up));
    invalidate(hwnd);
}

/// Handle a key press. `picker` may be freed afterwards.
unsafe fn on_key(hwnd: HWND, picker: &Picker, key: u16, auto_repeat: bool) {
    match key {
        k if k == VK_UP.0 => step(hwnd, picker, 5, true),
        k if k == VK_DOWN.0 => step(hwnd, picker, 5, false),
        k if k == VK_RIGHT.0 => step(hwnd, picker, 1, true),
        k if k == VK_LEFT.0 => step(hwnd, picker, 1, false),
        // The key that opened the picker may still be held down.
        _ if auto_repeat => {}
        k if picker.twelve && (k == VK_A.0 || k == VK_P.0) => {
            activate(hwnd, picker, Hit::Half(k == VK_P.0))
        }
        k if k == VK_TAB.0 => set_mode(hwnd, picker, picker.mode.get().other()),
        k if k == VK_RETURN.0 => activate(hwnd, picker, Hit::Ok),
        k if k == VK_ESCAPE.0 => activate(hwnd, picker, Hit::Cancel),
        k if k == VK_DELETE.0 || k == VK_BACK.0 => activate(hwnd, picker, Hit::Off),
        _ => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(picker) = picker_ref(hwnd) else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let Layout { width, height, .. } = picker.layout.get();
            if let Some(mut canvas) = Canvas::new(width, height) {
                paint(picker, &mut canvas);
                let _ = BitBlt(hdc, 0, 0, width, height, Some(canvas.dc), 0, 0, SRCCOPY);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER if wp.0 == TIMER_ANIMATE => {
            if picker.swing_progress() >= 1.0 {
                picker.swing.set(None);
                let _ = KillTimer(Some(hwnd), TIMER_ANIMATE);
            }
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let pt = point_from(lp);
            if picker.pressed.get() == Some(Hit::Dial) {
                picker.point_at(pt, shift_held());
                invalidate(hwnd);
            }
            let hit = picker.layout.get().hit(pt);
            if picker.hover.replace(hit) != hit {
                invalidate(hwnd);
            }
            if !picker.tracking_mouse.replace(true) {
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
            picker.tracking_mouse.set(false);
            picker.hover.set(None);
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let pt = point_from(lp);
            let hit = picker.layout.get().hit(pt);
            picker.pressed.set(hit);
            if hit.is_some() {
                SetCapture(hwnd);
            }
            if hit == Some(Hit::Dial) {
                picker.picked.set(false);
                picker.point_at(pt, shift_held());
            }
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            // Taken before ReleaseCapture, which sends WM_CAPTURECHANGED.
            if let Some(pressed) = picker.pressed.take() {
                let _ = ReleaseCapture();
                invalidate(hwnd);
                if pressed == Hit::Dial {
                    if picker.picked.get() {
                        set_mode(hwnd, picker, Mode::Minutes);
                    }
                } else if picker.layout.get().hit(point_from(lp)) == Some(pressed) {
                    activate(hwnd, picker, pressed);
                }
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if picker.pressed.take().is_some() {
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let units = picker.wheel_rest.get() + ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
            let notch = WHEEL_DELTA as i32;
            picker.wheel_rest.set(units % notch);
            let minutes = if shift_held() { 1 } else { 5 };
            for _ in 0..(units / notch).abs() {
                step(hwnd, picker, minutes, units > 0);
            }
            LRESULT(0)
        }
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
            // Sent before WM_MOUSEMOVE updates `hover`, so test the live position.
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = ScreenToClient(hwnd, &mut pt);
            let over_target = picker.layout.get().hit(pt).is_some();
            let shape = if over_target { IDC_HAND } else { IDC_ARROW };
            SetCursor(LoadCursorW(None, shape).ok());
            LRESULT(1)
        }
        WM_KEYDOWN => {
            on_key(hwnd, picker, wp.0 as u16, lp.0 & (1 << 30) != 0);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            // `close` clears OPEN first, so this is only about losing activation.
            if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE && OPEN.get() == Some(hwnd) {
                DISMISSED.set(Some((picker.field, Instant::now())));
                // Destroying a window while it loses activation confuses Windows
                // about which one to activate next, so close it afterwards.
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            place(hwnd, picker);
            LRESULT(0)
        }
        // The anchor may have moved.
        WM_DISPLAYCHANGE => {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            LRESULT(0)
        }
        WM_NCDESTROY => {
            if OPEN.get() == Some(hwnd) {
                OPEN.set(None);
            }
            let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut Picker;
            drop(Box::from_raw(ptr));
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
/// Text on amber.
const INK: u32 = 0x111216;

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
    surface: u32,
    border: u32,
    dial: u32,
    text: u32,
    text_dim: u32,
    button: u32,
    /// Background and text of the readout half being set.
    active: (u32, u32),
}

impl Palette {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                surface: 0x1E2028,
                border: 0x383C4B,
                dial: 0x111319,
                text: 0xF3F4F6,
                text_dim: 0x9BA1B0,
                button: 0x2A2D38,
                active: (0x4A3A25, 0xFFC36B),
            }
        } else {
            Self {
                surface: 0xFCFBF9,
                border: 0xD8D5CD,
                dial: 0xF1EDE4,
                text: 0x18181B,
                text_dim: 0x646873,
                button: 0xEFECE6,
                active: (0xFCE4BF, 0x7A4300),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

fn scale(logical: i32, dpi: i32) -> i32 {
    (logical * dpi + 48) / 96
}

struct Fonts {
    readout: HFONT,
    /// Buttons and the selected ring's numbers.
    strong: HFONT,
    outer: HFONT,
    small: HFONT,
}

impl Fonts {
    fn new(dpi: i32) -> Self {
        let regular = "Segoe UI";
        let semibold = "Segoe UI Semibold";
        Self {
            readout: create_font(semibold, 34, 600, dpi),
            strong: create_font(semibold, 13, 600, dpi),
            outer: create_font(regular, 14, 400, dpi),
            small: create_font(regular, 12, 400, dpi),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for font in [self.readout, self.strong, self.outer, self.small] {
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
        self.fill_shape(rect, color, |x, y| {
            let dx = (x - cx).abs() - (half_w - radius);
            let dy = (y - cy).abs() - (half_h - radius);
            dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
        });
    }

    fn fill_circle(&mut self, centre: (f32, f32), radius: f32, color: u32) {
        self.fill_line(centre, centre, 2.0 * radius, color);
    }

    /// A line with round ends.
    fn fill_line(&mut self, from: (f32, f32), to: (f32, f32), thickness: f32, color: u32) {
        let radius = thickness / 2.0;
        let bounds = RECT {
            left: (from.0.min(to.0) - radius).floor() as i32 - 1,
            top: (from.1.min(to.1) - radius).floor() as i32 - 1,
            right: (from.0.max(to.0) + radius).ceil() as i32 + 1,
            bottom: (from.1.max(to.1) + radius).ceil() as i32 + 1,
        };
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length_sq = (dx * dx + dy * dy).max(f32::EPSILON);
        self.fill_shape(bounds, color, |x, y| {
            let (px, py) = (x - from.0, y - from.1);
            let t = ((px * dx + py * dy) / length_sq).clamp(0.0, 1.0);
            (px - dx * t).hypot(py - dy * t) - radius
        });
    }

    /// One line of text centred in `rect`.
    fn text(&self, text: &str, rect: RECT, font: HFONT, color: u32) {
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rect = rect;
        unsafe {
            let old = SelectObject(self.dc, HGDIOBJ(font.0));
            SetTextColor(self.dc, colorref(color));
            let format = DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX;
            DrawTextW(self.dc, &mut wide, &mut rect, format);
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

fn paint(picker: &Picker, canvas: &mut Canvas) {
    let palette = Palette::new(picker.dark);
    let layout = picker.layout.get();
    let fonts = picker.fonts.borrow();
    let px = |logical| scale(logical, layout.dpi);

    let full = RECT {
        right: layout.width,
        bottom: layout.height,
        ..Default::default()
    };
    canvas.pixels().fill(palette.surface);
    if !picker.native_border {
        canvas.pixels().fill(palette.border);
        let line = px(1);
        let inside = RECT {
            left: line,
            top: line,
            right: full.right - line,
            bottom: full.bottom - line,
        };
        canvas.fill_rounded(inside, 0.0, palette.surface);
    }
    canvas.text(picker.title, layout.title, fonts.small, palette.text_dim);
    // Text sits a little high so it looks centred despite its descenders.
    let raised = |rect: RECT, by: i32| RECT {
        bottom: rect.bottom - px(by),
        ..rect
    };
    canvas.text(
        ":",
        raised(layout.colon, 6),
        fonts.readout,
        palette.text_dim,
    );

    let time = picker.time.get();
    for (hit, rect) in layout.buttons() {
        let pressed = picker.pressed.get();
        let lit = picker.hover.get() == Some(hit) && (pressed.is_none() || pressed == Some(hit));
        let shade = match (lit, pressed.is_some()) {
            (true, true) => 0.14,
            (true, false) => 0.07,
            _ => 0.0,
        };
        let radius = px(if matches!(hit, Hit::Readout(_)) { 8 } else { 6 }) as f32;
        let mut button = |label: &str, font, (fill, text), rise| {
            canvas.fill_rounded(rect, radius, blend(fill, palette.text, shade));
            canvas.text(label, raised(rect, rise), font, text);
        };
        let plain = (palette.button, palette.text);
        match hit {
            Hit::Readout(mode) => {
                let value = match mode {
                    Mode::Hours if picker.twelve => crate::clock::hour_of_12(time / 60).to_string(),
                    Mode::Hours => format!("{:02}", time / 60),
                    Mode::Minutes => format!("{:02}", time % 60),
                };
                let active = picker.mode.get() == mode;
                let colors = if active { palette.active } else { plain };
                button(&value, fonts.readout, colors, 3);
            }
            Hit::Half(pm) => {
                let active = (time >= DAY as u32 / 2) == pm;
                let colors = if active { palette.active } else { plain };
                button(if pm { "PM" } else { "AM" }, fonts.strong, colors, 1);
            }
            Hit::Off => {
                let subtle = (palette.surface, palette.text_dim);
                button("Off", fonts.strong, subtle, 1);
            }
            Hit::Cancel => button("Cancel", fonts.strong, plain, 1),
            Hit::Ok => button("OK", fonts.strong, (AMBER, INK), 1),
            Hit::Dial => {}
        }
    }
    paint_dial(picker, canvas, &palette, &fonts, &layout);
}

fn paint_dial(
    picker: &Picker,
    canvas: &mut Canvas,
    palette: &Palette,
    fonts: &Fonts,
    layout: &Layout,
) {
    let unit = layout.dpi as f32 / 96.0;
    let centre = layout.dial_centre;
    let at = |(dx, dy): (f32, f32)| (centre.0 + dx * unit, centre.1 + dy * unit);
    canvas.fill_circle(centre, DIAL_R * unit, palette.border);
    canvas.fill_circle(centre, (DIAL_R - 1.0) * unit, palette.dial);

    // Under the numbers, so the inner ones stay readable when it crosses them.
    let hand = picker.hand();
    let tip = at(hand.offset());
    let radius = hand.disc_r() * unit;
    canvas.fill_line(centre, tip, 2.0 * unit, AMBER);
    canvas.fill_circle(centre, HUB_R * unit, AMBER);

    // While the mode changes, one set of numbers fades into the other.
    let mode = picker.mode.get();
    let shown = picker.swing_progress();
    let rings = [(mode.other(), 1.0 - shown), (mode, shown)];
    let print = |canvas: &Canvas, background: u32, selected: bool| {
        for (mode, alpha) in rings.into_iter().filter(|(_, alpha)| *alpha > 0.0) {
            for mark in marks(mode) {
                let place = Hand::at(mark, mode);
                if picker.twelve && place.reach == INNER_RING {
                    continue;
                }
                let (font, color) = if place.reach == INNER_RING {
                    (fonts.small, palette.text_dim)
                } else {
                    (fonts.outer, palette.text)
                };
                let color = if selected { INK } else { color };
                let (x, y) = at(place.offset());
                let half = 16.0 * unit;
                let rect = RECT {
                    left: (x - half).round() as i32,
                    top: (y - half - 0.5 * unit).round() as i32,
                    right: (x + half).round() as i32,
                    bottom: (y + half - 0.5 * unit).round() as i32,
                };
                let color = blend(background, color, alpha);
                canvas.text(&mark_label(mark, mode), rect, font, color);
            }
        }
    };
    print(canvas, palette.dial, false);

    canvas.fill_circle(tip, radius, AMBER);
    if shown >= 1.0 && mode == Mode::Minutes && !picker.time.get().is_multiple_of(5) {
        canvas.fill_circle(tip, 2.5 * unit, INK);
    }
    // Reprint whatever the disc covers in dark ink.
    unsafe {
        let disc = CreateEllipticRgn(
            (tip.0 - radius).round() as i32,
            (tip.1 - radius).round() as i32,
            (tip.0 + radius).round() as i32 + 1,
            (tip.1 + radius).round() as i32 + 1,
        );
        SelectClipRgn(canvas.dc, Some(disc));
        print(canvas, AMBER, true);
        SelectClipRgn(canvas.dc, None);
        let _ = DeleteObject(HGDIOBJ(disc.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Offset from the centre at a clock position (0 to 12) and distance.
    fn polar(position: f32, distance: f32) -> (f32, f32) {
        let (sin, cos) = (position / 12.0 * std::f32::consts::TAU).sin_cos();
        (sin * distance, -cos * distance)
    }

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn outer_ring_is_1_to_12_and_inner_ring_is_13_to_00() {
        for (position, outer, inner) in [
            (0.0, 12, 0),
            (1.0, 1, 13),
            (3.0, 3, 15),
            (6.0, 6, 18),
            (10.0, 10, 22),
            (11.0, 11, 23),
        ] {
            let at = |distance| {
                let (dx, dy) = polar(position, distance);
                hour_at(dx, dy)
            };
            assert_eq!(at(OUTER_RING), Some(outer));
            assert_eq!(at(INNER_RING), Some(inner));
            // Dragging past the rim stays on the outer ring.
            assert_eq!(at(DIAL_R * 3.0), Some(outer));
            assert_eq!(at(DEAD_R + 1.0), Some(inner));
        }
    }

    #[test]
    fn hours_change_halfway_between_numbers() {
        for (position, hour) in [(11.6, 12), (0.4, 12), (0.6, 1), (11.4, 11)] {
            let (dx, dy) = polar(position, OUTER_RING);
            assert_eq!(hour_at(dx, dy), Some(hour), "{position}");
        }
    }

    #[test]
    fn minutes_snap_to_the_step() {
        let at = |minute: f32, step| {
            let (dx, dy) = polar(minute / 5.0, OUTER_RING);
            minute_at(dx, dy, step)
        };
        for minute in (0..60).step_by(5) {
            assert_eq!(at(minute as f32, 5), Some(minute));
        }
        assert_eq!(at(32.0, 5), Some(30));
        assert_eq!(at(33.0, 5), Some(35));
        assert_eq!(at(58.0, 5), Some(0));
        for minute in 0..60 {
            assert_eq!(at(minute as f32, 1), Some(minute));
        }
        assert_eq!(at(59.6, 1), Some(0));
    }

    #[test]
    fn the_hub_selects_nothing() {
        assert_eq!(hour_at(0.0, 0.0), None);
        assert_eq!(minute_at(3.0, -3.0, 5), None);
    }

    #[test]
    fn every_number_is_picked_by_clicking_it() {
        for mark in marks(Mode::Hours) {
            let (dx, dy) = Hand::at(mark, Mode::Hours).offset();
            assert_eq!(hour_at(dx, dy), Some(mark / 60));
        }
        for mark in marks(Mode::Minutes) {
            let (dx, dy) = Hand::at(mark, Mode::Minutes).offset();
            assert_eq!(minute_at(dx, dy, 5), Some(mark));
        }
        assert_eq!(mark_label(0, Mode::Hours), "00");
        assert_eq!(mark_label(18 * 60, Mode::Hours), "18");
        assert_eq!(mark_label(5, Mode::Minutes), "05");
    }

    #[test]
    fn the_hand_swings_the_short_way_round() {
        let from = Hand::at(11 * 60, Mode::Hours);
        let to = Hand::at(5, Mode::Minutes);
        let halfway = from.towards(to, 0.5);
        assert!(halfway.turn < 0.01 || halfway.turn > 0.99);
        assert!((from.towards(to, 1.0).turn - to.turn).abs() < 1e-5);
        assert_eq!(from.towards(to, 0.0), from);
    }

    #[test]
    fn steps_wrap_without_carrying() {
        let time = |h: u32, m: u32| h * 60 + m;
        let (hours, minutes) = (Mode::Hours, Mode::Minutes);
        assert_eq!(stepped(time(23, 30), hours, 1, true), time(0, 30));
        assert_eq!(stepped(time(0, 30), hours, 1, false), time(23, 30));
        assert_eq!(stepped(time(9, 55), minutes, 5, true), time(9, 0));
        assert_eq!(stepped(time(9, 0), minutes, 1, false), time(9, 59));
        assert_eq!(stepped(time(9, 12), minutes, 5, true), time(9, 15));
        assert_eq!(stepped(time(9, 12), minutes, 5, false), time(9, 10));
    }

    #[test]
    fn replies_carry_a_time_or_off() {
        assert_eq!(picked_time(LPARAM(18 * 60 + 30)), Some(1110));
        assert_eq!(picked_time(LPARAM(0)), Some(0));
        assert_eq!(picked_time(LPARAM(-1)), None);
        assert_eq!(picked_time(LPARAM(DAY as isize)), None);
        assert_eq!(format_hhmm(1110), "18:30");
        assert_eq!(format_hhmm(5), "00:05");
    }

    #[test]
    fn popup_opens_below_or_above_and_stays_in_the_work_area() {
        let work = rect(-1920, 0, 0, 1040);
        let size = (268, 388);
        let origin = |anchor| popup_origin(anchor, work, size, 6);
        // Centred below.
        assert_eq!(
            origin(rect(-1000, 300, -800, 332)),
            (-1034, 338) // 332 + gap
        );
        // Above when the bottom is too close.
        assert_eq!(origin(rect(-1000, 800, -800, 832)), (-1034, 406));
        // Clamped at the sides.
        assert_eq!(origin(rect(-1910, 300, -1800, 332)).0, -1920);
        assert_eq!(origin(rect(-100, 300, -10, 332)).0, -268);
        // Room on neither side: pushed up to fit.
        let short = rect(0, 0, 800, 500);
        assert_eq!(
            popup_origin(rect(300, 240, 500, 272), short, size, 6),
            (266, 112)
        );
        // Taller than the screen: the top stays visible.
        let tiny = rect(0, 0, 800, 300);
        assert_eq!(
            popup_origin(rect(300, 100, 500, 132), tiny, size, 6),
            (266, 0)
        );
    }

    #[test]
    fn everything_fits_and_is_hit_at_its_centre() {
        for (dpi, twelve) in [96, 120, 144, 192]
            .into_iter()
            .flat_map(|dpi| [(dpi, false), (dpi, true)])
        {
            let layout = Layout::compute(dpi, twelve);
            for (hit, r) in layout.buttons() {
                assert!(r.left >= 0 && r.right <= layout.width && r.bottom < layout.height);
                let centre = POINT {
                    x: (r.left + r.right) / 2,
                    y: (r.top + r.bottom) / 2,
                };
                assert_eq!(layout.hit(centre), Some(hit), "at {dpi}");
            }
            let (cx, cy) = layout.dial_centre;
            let radius = DIAL_R * dpi as f32 / 96.0;
            assert!(cx - radius > 0.0 && cx + radius < layout.width as f32);
            assert!(cy - radius > layout.hours.bottom as f32);
            assert!(cy + radius < layout.ok.top as f32);
            let near_rim = POINT {
                x: cx as i32,
                y: (cy - radius) as i32 + 3,
            };
            assert_eq!(layout.hit(near_rim), Some(Hit::Dial));
        }
    }
}

//! Native settings window (pure Win32 + GDI/DWM).
//!
//! A real top-level window on the app's existing message loop (no extra
//! thread). The parent paints everything except the text boxes, which stay native borderless child controls so typing, IME, selection and the
//! clipboard keep working. Saving writes `config.toml` and posts `saved_msg`
//! back to the main window so the running app reloads live.
//!
//! The process has no DPI manifest, so `open` creates the window under
//! per-monitor awareness (`DpiScope`). Windows then runs `wndproc` in that same
//! context, and all coordinates here are physical pixels.

use core::ffi::c_void;
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateRectRgn, CreateSolidBrush, DeleteObject, EndPaint,
    MonitorFromPoint, MonitorFromRect, MonitorFromWindow, RedrawWindow, ScreenToClient, SetBkColor,
    SetTextColor, SetWindowRgn, UpdateWindow, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT,
    DT_VCENTER, HBRUSH, HDC, HFONT, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
    PAINTSTRUCT, RDW_ALLCHILDREN, RDW_INVALIDATE, RDW_UPDATENOW,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{EM_SETMARGINS, EM_SETSEL, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_0, VK_BACK, VK_CONTROL,
    VK_DELETE, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_NUMPAD0, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE,
    VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::account::AccountInfo;
use crate::config::Config;
use crate::edge::{RailPrefs, ShowName};
use crate::time_picker;
use crate::ui::gdi::{
    contains, create_font, delete_fonts, inflate, line_height, scale, text_width, Canvas,
};
use crate::ui::pointer::{client_cursor_pos, point_from, track_leave};
use crate::ui::theme::{blend, colorref, is_dark_theme, Theme, AMBER, GREEN, INK};
use crate::ui::window::{
    animations_enabled, invalidate, monitor_dpi, progress, set_dwm_attribute, wide, work_area,
    DpiScope,
};

const CLASS: PCWSTR = w!("ClockedSettingsWindow");
const WINDOW_STYLES: WINDOW_STYLE = WINDOW_STYLE(
    WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_CLIPCHILDREN.0,
);
const WINDOW_EX_STYLES: WINDOW_EX_STYLE = WS_EX_DLGMODALFRAME;

// Child control ids.
const ID_WORKER_URL: i32 = 1001;
const ID_TOKEN: i32 = 1002;

const CHILDREN: &[i32] = &[ID_WORKER_URL, ID_TOKEN];

/// Posted to an open settings window after a sign-in attempt ends. WPARAM: 1 if it worked.
const WM_ACCOUNT_CHANGED: u32 = WM_APP + 1;
/// Posted by the account lookup once the cached name and email are up to date.
const WM_ACCOUNT_INFO: u32 = WM_APP + 2;
/// Reply from the time picker. WPARAM: which `Schedule::times` entry it sets.
const WM_TIME_PICKED: u32 = WM_APP + 3;

/// Embedded by build.rs; shown in the taskbar and Alt+Tab.
const ICON_RESOURCE: usize = 1;

const TIMER_ANIMATE: usize = 1;
/// Repeats the step while a stepper button is held down.
const TIMER_REPEAT: usize = 2;
const REPEAT_DELAY_MS: u32 = 400;
const REPEAT_EVERY_MS: u32 = 70;
/// While scrolling, a schedule field that slides under the pointer must not
/// take over the wheel and change its value.
const WHEEL_GUARD: Duration = Duration::from_millis(600);
const RESIZE_TIME: Duration = Duration::from_millis(160);
const SWITCH_TIME: Duration = Duration::from_millis(120);

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// Something that reacts to the mouse or takes keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    SignIn,
    /// A native child control, by id.
    Child(i32),
    Stepper(Amount),
    /// The − or + (true) button inside a stepper. Not a tab stop of its own.
    Step(Amount, bool),
    /// Personal work start (0) or end (1).
    Time(usize),
    Day(usize),
    Autostart,
    KeepRunning,
    Projects,
    Rail,
    RailRing,
    /// Index into [`ShowName::ALL`].
    RailName(usize),
    /// Index into [`Theme::ALL`].
    Theme(usize),
    Advanced,
    Cancel,
    Save,
    Scrollbar,
}

/// A number set with a stepper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Amount {
    IdleTimeout,
    DailyGoal,
}

const MAX_IDLE_MINUTES: u64 = 240;
const MAX_GOAL_HOURS: f64 = 24.0;
const MINUTES_PER_DAY: i32 = 24 * 60;
/// What a personal work time starts from when it is turned back on.
const DEFAULT_TIMES: [u32; 2] = [9 * 60, 17 * 60];
const TIME_LABELS: [&str; 2] = ["Personal work start", "Personal work end"];

/// The values on the Schedule card that have no native control behind them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Schedule {
    /// Kept in seconds so that a hand-written value survives an unrelated Save.
    idle_secs: u64,
    goal_hours: f64,
    /// Personal work start and end in minutes since midnight; `None` is off.
    times: [Option<u32>; 2],
}

impl Schedule {
    fn from_config(c: &Config) -> Self {
        // "nan" and "inf" are valid TOML, but `Config::to_toml` cannot write them back.
        let goal_ok = c.target_hours.is_finite() && c.target_hours > 0.0;
        Self {
            idle_secs: c.idle_timeout_secs,
            goal_hours: if goal_ok { c.target_hours } else { 0.0 },
            times: [&c.work_start, &c.work_end].map(|time| parse_hhmm(time)),
        }
    }

    /// `HH:MM` for the config file, or blank when off.
    fn time_text(&self, i: usize) -> String {
        self.times[i]
            .map(time_picker::format_hhmm)
            .unwrap_or_default()
    }

    /// The text shown in a schedule field, and whether the field is off.
    fn label(&self, hit: Hit, twelve: bool) -> (String, bool) {
        match hit {
            Hit::Stepper(Amount::IdleTimeout) if self.idle_secs > 0 => {
                (format!("{} min", self.idle_secs.div_ceil(60)), false)
            }
            Hit::Stepper(Amount::DailyGoal) if self.goal_hours > 0.0 => {
                (format!("{} h", fmt_hours(self.goal_hours)), false)
            }
            Hit::Stepper(Amount::DailyGoal) => ("Hidden".to_string(), true),
            Hit::Time(i) => match self.times[i] {
                Some(time) => (crate::clock::format(time, twelve), false),
                None => ("Off".to_string(), true),
            },
            _ => ("Off".to_string(), true),
        }
    }

    /// Move a field one step up or down. Returns whether it changed.
    fn step(&mut self, hit: Hit, up: bool) -> bool {
        let before = *self;
        match hit {
            Hit::Stepper(Amount::IdleTimeout) => {
                let minutes = self.idle_secs.div_ceil(60);
                if up && minutes < MAX_IDLE_MINUTES {
                    self.idle_secs = (minutes / 5 + 1) * 5 * 60;
                } else if !up {
                    let below = minutes.saturating_sub(1) / 5 * 5;
                    self.idle_secs = below.min(MAX_IDLE_MINUTES) * 60;
                }
            }
            Hit::Stepper(Amount::DailyGoal) => {
                let halves = self.goal_hours * 2.0;
                if up && self.goal_hours < MAX_GOAL_HOURS {
                    self.goal_hours = (halves.floor() + 1.0) / 2.0;
                } else if !up {
                    let below = (halves.ceil() - 1.0) / 2.0;
                    self.goal_hours = below.clamp(0.0, MAX_GOAL_HOURS);
                }
            }
            Hit::Time(i) => {
                let time = match self.times[i] {
                    Some(time) => time_picker::step_to_multiple(time as i32, 15, up)
                        .rem_euclid(MINUTES_PER_DAY) as u32,
                    None => DEFAULT_TIMES[i],
                };
                self.times[i] = Some(time);
            }
            _ => {}
        }
        *self != before
    }

    fn turn_off(&mut self, hit: Hit) {
        match hit {
            Hit::Stepper(Amount::IdleTimeout) => self.idle_secs = 0,
            Hit::Stepper(Amount::DailyGoal) => self.goal_hours = 0.0,
            Hit::Time(i) => self.times[i] = None,
            _ => {}
        }
    }
}

/// The on/off choices, which have no native control behind them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Switches {
    days: [bool; 7],
    autostart: bool,
    keep_running: bool,
    projects: bool,
    rail: bool,
    rail_ring: bool,
    /// Index into [`ShowName::ALL`]; one is always chosen.
    rail_name: usize,
    /// Index into [`Theme::ALL`]; one is always chosen.
    theme: usize,
}

impl Switches {
    fn slot(&mut self, hit: Hit) -> Option<&mut bool> {
        match hit {
            Hit::Day(i) => self.days.get_mut(i),
            Hit::Autostart => Some(&mut self.autostart),
            Hit::KeepRunning => Some(&mut self.keep_running),
            Hit::Projects => Some(&mut self.projects),
            Hit::Rail => Some(&mut self.rail),
            Hit::RailRing => Some(&mut self.rail_ring),
            _ => None,
        }
    }

    /// Whether `hit` is on; `None` when it is not a switch.
    fn get(mut self, hit: Hit) -> Option<bool> {
        match hit {
            Hit::RailName(i) => Some(self.rail_name == i),
            Hit::Theme(i) => Some(self.theme == i),
            _ => self.slot(hit).copied(),
        }
    }

    /// Flip or choose `hit`. Returns false when it is not a switch.
    fn toggle(&mut self, hit: Hit) -> bool {
        match hit {
            Hit::RailName(i) => {
                self.rail_name = i;
                return true;
            }
            Hit::Theme(i) => {
                self.theme = i;
                return true;
            }
            _ => {}
        }
        match self.slot(hit) {
            Some(on) => {
                *on = !*on;
                true
            }
            None => false,
        }
    }

    fn work_days(&self) -> Vec<String> {
        DAYS.iter()
            .zip(self.days)
            .filter(|(_, on)| *on)
            .map(|(day, _)| day.to_string())
            .collect()
    }
}

#[derive(Default)]
struct Account {
    connected: bool,
    status: &'static str,
    /// Waiting for the browser; shows `status` instead of who is signed in.
    signing_in: bool,
    token_hint: String,
}

impl Account {
    fn from_config(c: &Config) -> Self {
        let token = c.bearer_token.trim();
        if token.is_empty() {
            return Self {
                connected: false,
                status: "Time stays on this computer until you sign in.",
                signing_in: false,
                token_hint: "Paste a clk_… token from the website".to_string(),
            };
        }
        let prefix: String = token.chars().take(12).collect();
        Self {
            connected: true,
            status: "This computer is connected to your account.",
            signing_in: false,
            token_hint: format!("Saved token: {prefix}… · Leave blank to keep"),
        }
    }
}

/// A window height change in progress, with the scroll offset that goes with it.
#[derive(Clone, Copy)]
struct Resize {
    start: Instant,
    from: RECT,
    to: RECT,
    scroll_from: i32,
    scroll_to: i32,
}

/// Per-window state, owned by `GWLP_USERDATA`. Win32 calls re-enter `wndproc`,
/// so nothing may stay mutably borrowed across one.
struct Ctx {
    main_hwnd: isize,
    saved_msg: u32,
    sign_in_msg: u32,

    dpi: Cell<i32>,
    dark: Cell<bool>,
    assets: RefCell<Assets>,
    input_brush: RefCell<Brush>,

    advanced: Cell<bool>,
    layout: RefCell<Layout>,
    client_h: Cell<i32>,
    scroll: Cell<i32>,
    /// Wheel movement too small to have scrolled a whole pixel yet.
    wheel_rest: Cell<i32>,
    /// The schedule field last stepped with the wheel, and its unused movement.
    step_rest: Cell<(Option<Hit>, i32)>,
    last_scroll: Cell<Option<Instant>>,
    /// Ids of the children that currently carry a clipping region.
    clipped: RefCell<Vec<i32>>,

    hover: Cell<Option<Hit>>,
    pressed: Cell<Option<Hit>>,
    /// Pointer y and scroll offset when the scrollbar thumb was grabbed.
    drag: Cell<(i32, i32)>,
    tracking_mouse: Cell<bool>,
    /// Focused painted control. Its ring only shows after keyboard navigation.
    focus: Cell<Option<Hit>>,
    focus_visible: Cell<bool>,
    focused_child: Cell<Option<i32>>,
    /// Child to refocus when the window is activated again.
    restore_focus: Cell<Option<HWND>>,
    resize: Cell<Option<Resize>>,
    switch_anim: Cell<Option<(Hit, Instant)>>,

    switches: Cell<Switches>,
    /// Whether Projects were on when the window opened. A sync can change that.
    projects_before: Cell<bool>,
    schedule: Cell<Schedule>,
    account: RefCell<Account>,
    /// Who is signed in, once known.
    account_info: RefCell<Option<AccountInfo>>,
}

impl Ctx {
    fn px(&self, logical: i32) -> i32 {
        scale(logical, self.dpi.get())
    }

    fn viewport(&self) -> Viewport {
        Viewport {
            client_h: self.client_h.get(),
            scroll: self.scroll.get(),
        }
    }

    fn hit(&self, pt: POINT) -> Option<Hit> {
        self.layout.borrow().hit(pt, self.viewport())
    }
}

unsafe fn ctx_ref<'a>(hwnd: HWND) -> Option<&'a Ctx> {
    (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Ctx).as_ref()
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Open the settings window (or focus it if already open).
pub fn open(main_hwnd_raw: isize, saved_msg: u32, sign_in_msg: u32) {
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return;
        };
        let hinst = HINSTANCE(module.0);
        ensure_class(hinst);

        if let Ok(existing) = FindWindowW(CLASS, PCWSTR::null()) {
            if !existing.is_invalid() {
                if IsIconic(existing).as_bool() {
                    let _ = ShowWindow(existing, SW_RESTORE);
                }
                let _ = SetForegroundWindow(existing);
                return;
            }
        }

        let _dpi_scope = DpiScope::enter();
        let mut cursor = POINT::default();
        let monitor = match GetCursorPos(&mut cursor) {
            Ok(()) => MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST),
            Err(_) => MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY),
        };
        let Some(work) = work_area(monitor) else {
            crate::logln!("settings: no monitor to open on");
            return;
        };
        let dpi = monitor_dpi(monitor).unwrap_or(96);

        let dark = is_dark_theme();
        let layout = Layout::compute(false, dpi);
        let (w, h) = outer_size(layout.width, layout.height(), dpi);
        let rect = fit_window(
            work,
            (
                work.left + (work.right - work.left - w) / 2,
                work.top + (work.bottom - work.top - h) / 2,
            ),
            (w, h),
        );

        let ctx = Box::into_raw(Box::new(Ctx {
            main_hwnd: main_hwnd_raw,
            saved_msg,
            sign_in_msg,
            dpi: Cell::new(dpi),
            dark: Cell::new(dark),
            assets: RefCell::new(Assets::new(dpi)),
            input_brush: RefCell::new(Brush::new(Palette::new(dark).input)),
            advanced: Cell::new(false),
            layout: RefCell::new(layout),
            client_h: Cell::new(0),
            scroll: Cell::new(0),
            wheel_rest: Cell::new(0),
            step_rest: Cell::new((None, 0)),
            last_scroll: Cell::new(None),
            clipped: RefCell::new(Vec::new()),
            hover: Cell::new(None),
            pressed: Cell::new(None),
            drag: Cell::new((0, 0)),
            tracking_mouse: Cell::new(false),
            focus: Cell::new(None),
            focus_visible: Cell::new(false),
            focused_child: Cell::new(None),
            restore_focus: Cell::new(None),
            resize: Cell::new(None),
            switch_anim: Cell::new(None),
            switches: Cell::new(Switches::default()),
            projects_before: Cell::new(false),
            schedule: Cell::new(Schedule::default()),
            account: RefCell::new(Account::default()),
            account_info: RefCell::new(None),
        }));

        match CreateWindowExW(
            WINDOW_EX_STYLES,
            CLASS,
            w!("clocked settings"),
            WINDOW_STYLES,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            None,
            None,
            Some(hinst),
            Some(ctx as *const c_void),
        ) {
            Ok(hwnd) => {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = UpdateWindow(hwnd);
                let _ = SetForegroundWindow(hwnd);
            }
            Err(e) => {
                crate::logln!("settings window error: {e}");
                drop(Box::from_raw(ctx));
            }
        }
    }
}

/// Tell the settings window, if it is open, that a sign-in attempt ended.
pub fn refresh_account(signed_in: bool) {
    unsafe {
        if let Ok(hwnd) = FindWindowW(CLASS, PCWSTR::null()) {
            let _ = PostMessageW(
                Some(hwnd),
                WM_ACCOUNT_CHANGED,
                WPARAM(signed_in as usize),
                LPARAM(0),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Window plumbing
// ---------------------------------------------------------------------------

fn ensure_class(hinst: HINSTANCE) {
    use std::sync::Once;
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| unsafe {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(Some(hinst), PCWSTR(ICON_RESOURCE as *const u16)).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
}

/// Window size, frame included, for a client area of the given size.
fn outer_size(client_w: i32, client_h: i32, dpi: i32) -> (i32, i32) {
    let mut rect = RECT {
        right: client_w,
        bottom: client_h,
        ..Default::default()
    };
    unsafe {
        let _ = AdjustWindowRectExForDpi(
            &mut rect,
            WINDOW_STYLES,
            false,
            WINDOW_EX_STYLES,
            dpi as u32,
        );
    }
    (rect.right - rect.left, rect.bottom - rect.top)
}

/// Place a window of `size` as close to `pos` as the work area allows,
/// shortening it when it is taller than the work area.
fn fit_window(work: RECT, pos: (i32, i32), size: (i32, i32)) -> RECT {
    let h = size.1.min(work.bottom - work.top);
    let left = pos.0.min(work.right - size.0).max(work.left);
    let top = pos.1.min(work.bottom - h).max(work.top);
    RECT {
        left,
        top,
        right: left + size.0,
        bottom: top + h,
    }
}

/// Match the title bar to the theme. Windows 10 ignores the parts it lacks.
fn apply_chrome(hwnd: HWND, dark: bool) {
    let palette = Palette::new(dark);
    set_dwm_attribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND);
    set_dwm_attribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, dark as i32);
    set_dwm_attribute(hwnd, DWMWA_CAPTION_COLOR, colorref(palette.window));
    set_dwm_attribute(hwnd, DWMWA_TEXT_COLOR, colorref(palette.text));
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lp.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        if let Some(ctx) = ctx_ref(hwnd) {
            create(hwnd, ctx);
        }
        return LRESULT(0);
    }
    let Some(ctx) = ctx_ref(hwnd) else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let (w, h) = (ctx.layout.borrow().width, ctx.client_h.get());
            if let Some(mut canvas) = Canvas::new(w, h) {
                paint(ctx, &mut canvas);
                canvas.copy_to(hdc, 0, 0);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            let hdc = HDC(wp.0 as *mut c_void);
            let palette = Palette::new(ctx.dark.get());
            SetTextColor(hdc, colorref(palette.text));
            SetBkColor(hdc, colorref(palette.input));
            LRESULT(ctx.input_brush.borrow().0 .0 as isize)
        }
        WM_COMMAND => {
            let id = (wp.0 & 0xFFFF) as i32;
            let notify = ((wp.0 >> 16) & 0xFFFF) as u32;
            on_child_notify(hwnd, ctx, id, notify);
            LRESULT(0)
        }
        WM_ACCOUNT_CHANGED => {
            let c = Config::load();
            if wp.0 == 1 {
                // The server may have moved; Save must not restore the old address.
                set_text(hwnd, ID_WORKER_URL, c.effective_worker_url());
            }
            show_account(hwnd, ctx, &c);
            LRESULT(0)
        }
        WM_ACCOUNT_INFO => {
            let info = known_account(&Config::load());
            ctx.account_info.replace(info);
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_TIME_PICKED => {
            let mut schedule = ctx.schedule.get();
            if let Some(time) = schedule.times.get_mut(wp.0) {
                *time = time_picker::picked_time(lp);
                ctx.schedule.set(schedule);
                invalidate(hwnd);
            }
            LRESULT(0)
        }

        WM_MOUSEMOVE => {
            let pt = point_from(lp);
            if ctx.pressed.get() == Some(Hit::Scrollbar) {
                let (start_y, start_scroll) = ctx.drag.get();
                let moved = ctx
                    .layout
                    .borrow()
                    .drag_distance(pt.y - start_y, ctx.viewport());
                scroll_to(hwnd, ctx, start_scroll + moved);
            }
            let hit = ctx.hit(pt);
            if ctx.hover.replace(hit) != hit {
                invalidate(hwnd);
            }
            if !ctx.tracking_mouse.replace(true) {
                track_leave(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            ctx.tracking_mouse.set(false);
            if ctx.hover.take().is_some() {
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let pt = point_from(lp);
            let hit = ctx.hit(pt);
            if let Some(Hit::Child(id)) = hit {
                // The frame around a child is painted here but acts as part of it.
                if let Ok(child) = GetDlgItem(Some(hwnd), id) {
                    let _ = SetFocus(Some(child));
                }
                return LRESULT(0);
            }
            ctx.focus.set(match hit {
                Some(Hit::Step(amount, _)) => Some(Hit::Stepper(amount)),
                Some(Hit::Scrollbar) => None,
                other => other,
            });
            ctx.focus_visible.set(false);
            let _ = SetFocus(Some(hwnd));
            if matches!(hit, Some(Hit::Time(i)) if time_picker::just_dismissed(i)) {
                invalidate(hwnd);
                return LRESULT(0);
            }
            ctx.pressed.set(hit);
            if hit.is_some() {
                ctx.drag.set((pt.y, ctx.scroll.get()));
                SetCapture(hwnd);
            }
            if let Some(Hit::Step(amount, up)) = hit {
                step_field(hwnd, ctx, Hit::Stepper(amount), up);
                SetTimer(Some(hwnd), TIMER_REPEAT, REPEAT_DELAY_MS, None);
            }
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            // Taken before ReleaseCapture, which sends WM_CAPTURECHANGED.
            if let Some(pressed) = ctx.pressed.take() {
                let _ = ReleaseCapture();
                invalidate(hwnd);
                if ctx.hit(point_from(lp)) == Some(pressed) {
                    activate(hwnd, ctx, pressed);
                }
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if ctx.pressed.take().is_some() {
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
            if wheel_step(hwnd, ctx, point_from(lp), delta) {
                return LRESULT(0);
            }
            let units = ctx.wheel_rest.get() + delta * ctx.px(60);
            ctx.wheel_rest.set(units % WHEEL_DELTA as i32);
            let before = ctx.scroll.get();
            scroll_to(hwnd, ctx, before - units / WHEEL_DELTA as i32);
            if ctx.scroll.get() != before {
                ctx.last_scroll.set(Some(Instant::now()));
            }
            LRESULT(0)
        }
        // Children forward this to the parent first; theirs must fall through.
        WM_SETCURSOR if wp.0 == hwnd.0 as usize && (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
            // Sent before WM_MOUSEMOVE updates `hover`, so test the live position.
            let pt = client_cursor_pos(hwnd);
            let shape = match ctx.hit(pt) {
                Some(Hit::Child(_)) => IDC_IBEAM,
                None | Some(Hit::Stepper(_) | Hit::Scrollbar) => IDC_ARROW,
                Some(_) => IDC_HAND,
            };
            SetCursor(LoadCursorW(None, shape).ok());
            LRESULT(1)
        }

        WM_KEYDOWN => {
            if on_key(hwnd, ctx, wp.0 as u16, lp, None) {
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let focused = GetFocus();
                ctx.restore_focus
                    .set(IsChild(hwnd, focused).as_bool().then_some(focused));
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_SETFOCUS => {
            if let Some(child) = ctx.restore_focus.take() {
                let _ = SetFocus(Some(child));
            }
            LRESULT(0)
        }

        WM_TIMER if wp.0 == TIMER_ANIMATE => {
            animate(hwnd, ctx);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_REPEAT => {
            match ctx.pressed.get() {
                Some(hit @ Hit::Step(amount, up)) => {
                    // Pauses while the pointer is dragged off the button.
                    if ctx.hover.get() == Some(hit) {
                        step_field(hwnd, ctx, Hit::Stepper(amount), up);
                    }
                    SetTimer(Some(hwnd), TIMER_REPEAT, REPEAT_EVERY_MS, None);
                }
                _ => {
                    let _ = KillTimer(Some(hwnd), TIMER_REPEAT);
                }
            }
            LRESULT(0)
        }
        WM_SIZE => {
            if wp.0 as u32 != SIZE_MINIMIZED {
                ctx.client_h.set(point_from(lp).y);
                if ctx.resize.get().is_none() {
                    scroll_to(hwnd, ctx, ctx.scroll.get());
                }
                sync_children(hwnd, ctx);
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            let dark = is_dark_theme();
            if ctx.dark.replace(dark) != dark {
                apply_theme(hwnd, ctx);
            }
            LRESULT(0)
        }
        WM_GETDPISCALEDSIZE => {
            // Ask for our own layout's size instead of a linearly scaled one.
            let dpi = wp.0 as i32;
            let layout = Layout::compute(ctx.advanced.get(), dpi);
            let (cx, cy) = outer_size(layout.width, layout.height(), dpi);
            *(lp.0 as *mut SIZE) = SIZE { cx, cy };
            LRESULT(1)
        }
        WM_DPICHANGED => {
            on_dpi_changed(hwnd, ctx, (wp.0 & 0xFFFF) as i32, &*(lp.0 as *const RECT));
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            time_picker::close();
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut Ctx;
            drop(Box::from_raw(ptr));
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn create(hwnd: HWND, ctx: &Ctx) {
    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
    ctx.client_h.set(client.bottom);

    for &id in CHILDREN {
        create_child(hwnd, id);
    }
    set_child_fonts(hwnd, &ctx.assets.borrow());
    apply_theme(hwnd, ctx);
    populate(hwnd, ctx);
    sync_children(hwnd, ctx);
}

/// Re-read colours after a theme change (and once at creation).
unsafe fn apply_theme(hwnd: HWND, ctx: &Ctx) {
    let dark = ctx.dark.get();
    ctx.input_brush
        .replace(Brush::new(Palette::new(dark).input));
    apply_chrome(hwnd, dark);
    let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_ALLCHILDREN);
}

unsafe fn on_dpi_changed(hwnd: HWND, ctx: &Ctx, dpi: i32, suggested: &RECT) {
    ctx.resize.set(None);
    ctx.dpi.set(dpi);
    let assets = Assets::new(dpi);
    set_child_fonts(hwnd, &assets);
    ctx.assets.replace(assets);

    let layout = Layout::compute(ctx.advanced.get(), dpi);
    let (w, mut h) = outer_size(layout.width, layout.height(), dpi);
    if let Some(work) = work_area(MonitorFromRect(suggested, MONITOR_DEFAULTTONEAREST)) {
        h = h.min(work.bottom - work.top);
    }
    ctx.layout.replace(layout);
    let _ = SetWindowPos(
        hwnd,
        None,
        suggested.left,
        suggested.top,
        w,
        h,
        SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
    );
    scroll_to(hwnd, ctx, ctx.scroll.get());
    sync_children(hwnd, ctx);
    let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_ALLCHILDREN);
}

/// Rebuild the layout after an Advanced toggle and resize to fit.
unsafe fn apply_view(hwnd: HWND, ctx: &Ctx, scroll_target: i32) {
    let layout = Layout::compute(ctx.advanced.get(), ctx.dpi.get());
    let shown = |hit: Hit| layout.items.iter().any(|item| item.hit == hit);
    let blur = ctx
        .focused_child
        .get()
        .is_some_and(|id| !shown(Hit::Child(id)));
    if ctx.focus.get().is_some_and(|hit| !shown(hit)) {
        ctx.focus.set(None);
    }
    ctx.hover.set(None);

    let mut from = RECT::default();
    let _ = GetWindowRect(hwnd, &mut from);
    let size = outer_size(layout.width, layout.height(), ctx.dpi.get());
    let frame_h = size.1 - layout.height();
    let to = match work_area(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)) {
        // Only the height changes, so leave a window parked off the side alone.
        Some(work) => RECT {
            left: from.left,
            right: from.right,
            ..fit_window(work, (from.left, from.top), size)
        },
        None => from,
    };
    let max_scroll = layout.max_scroll(to.bottom - to.top - frame_h);
    ctx.layout.replace(layout);
    if blur {
        let _ = SetFocus(Some(hwnd));
    }

    let resize = Resize {
        start: Instant::now(),
        from,
        to,
        scroll_from: ctx.scroll.get(),
        scroll_to: scroll_target.clamp(0, max_scroll),
    };
    if animations_enabled() && !IsIconic(hwnd).as_bool() {
        ctx.resize.set(Some(resize));
        sync_children(hwnd, ctx);
        invalidate(hwnd);
        SetTimer(Some(hwnd), TIMER_ANIMATE, 10, None);
    } else {
        ctx.resize.set(None);
        apply_resize(hwnd, ctx, &resize, 1.0);
    }
}

fn lerp(from: i32, to: i32, t: f32) -> i32 {
    from + ((to - from) as f32 * t).round() as i32
}

unsafe fn animate(hwnd: HWND, ctx: &Ctx) {
    let mut running = false;
    if let Some(resize) = ctx.resize.get() {
        let t = progress(resize.start, RESIZE_TIME);
        if t < 1.0 {
            running = true;
        } else {
            ctx.resize.set(None);
        }
        apply_resize(hwnd, ctx, &resize, t);
    }
    if let Some((_, start)) = ctx.switch_anim.get() {
        if progress(start, SWITCH_TIME) < 1.0 {
            running = true;
        } else {
            ctx.switch_anim.set(None);
        }
        invalidate(hwnd);
    }
    if !running {
        let _ = KillTimer(Some(hwnd), TIMER_ANIMATE);
    }
}

unsafe fn apply_resize(hwnd: HWND, ctx: &Ctx, resize: &Resize, t: f32) {
    let (from, to) = (resize.from, resize.to);
    ctx.scroll
        .set(lerp(resize.scroll_from, resize.scroll_to, t));
    let top = lerp(from.top, to.top, t);
    let _ = SetWindowPos(
        hwnd,
        None,
        to.left,
        top,
        to.right - to.left,
        lerp(from.bottom, to.bottom, t) - top,
        SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
    );
    // No WM_SIZE arrives when only the scroll offset changed.
    sync_children(hwnd, ctx);
    redraw_now(hwnd);
}

/// Repaint the window and its children together so they never look torn apart.
unsafe fn redraw_now(hwnd: HWND) {
    let _ = RedrawWindow(
        Some(hwnd),
        None,
        None,
        RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_UPDATENOW,
    );
}

unsafe fn scroll_to(hwnd: HWND, ctx: &Ctx, offset: i32) {
    let max = ctx.layout.borrow().max_scroll(ctx.client_h.get());
    let offset = offset.clamp(0, max);
    if ctx.scroll.replace(offset) != offset {
        sync_children(hwnd, ctx);
        redraw_now(hwnd);
    }
}

// ---------------------------------------------------------------------------
// Child controls
// ---------------------------------------------------------------------------

/// Create a borderless, hidden child; `sync_children` positions and shows it.
unsafe fn create_child(parent: HWND, id: i32) {
    let kind = if id == ID_TOKEN { ES_PASSWORD } else { 0 };
    let child = match CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("EDIT"),
        PCWSTR::null(),
        WS_CHILD | WS_TABSTOP | WINDOW_STYLE((ES_AUTOHSCROLL | kind) as u32),
        0,
        0,
        0,
        0,
        Some(parent),
        Some(HMENU(id as usize as *mut c_void)),
        None,
        None,
    ) {
        Ok(child) => child,
        Err(e) => {
            crate::logln!("settings control {id} error: {e}");
            return;
        }
    };
    // Edits do not use their own GWLP_USERDATA, so the original wndproc lives there.
    let original = SetWindowLongPtrW(child, GWLP_WNDPROC, child_proc as *const () as isize);
    SetWindowLongPtrW(child, GWLP_USERDATA, original);
}

/// Adds dialog-style keys to the native controls: the app's message loop has no
/// `IsDialogMessage`, so Tab, Enter and Esc would otherwise do nothing.
unsafe extern "system" fn child_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let original = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if let (Ok(parent), id) = (GetParent(hwnd), GetDlgCtrlID(hwnd)) {
        match msg {
            WM_KEYDOWN => {
                if let Some(ctx) = ctx_ref(parent) {
                    if on_key(parent, ctx, wp.0 as u16, lp, Some(id)) {
                        return LRESULT(0);
                    }
                }
            }
            // The characters of the keys handled above; an edit beeps at them.
            WM_CHAR if matches!(wp.0, 0x09 | 0x0D | 0x1B) => return LRESULT(0),
            WM_MOUSEWHEEL => return SendMessageW(parent, msg, Some(wp), Some(lp)),
            _ => {}
        }
    }
    let original: WNDPROC = std::mem::transmute(original);
    CallWindowProcW(original, hwnd, msg, wp, lp)
}

unsafe fn set_child_fonts(hwnd: HWND, assets: &Assets) {
    for &id in CHILDREN {
        let Ok(child) = GetDlgItem(Some(hwnd), id) else {
            continue;
        };
        SendMessageW(
            child,
            WM_SETFONT,
            Some(WPARAM(assets.body.0 as usize)),
            Some(LPARAM(0)),
        );
        // The painted frame provides the padding.
        let both = WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize);
        SendMessageW(child, EM_SETMARGINS, Some(both), Some(LPARAM(0)));
    }
}

/// A child's rectangle and the top and bottom of its visible part within it.
type Placement = (RECT, i32, i32);

/// Move every child into its painted frame, hiding those not in this view.
/// Children scrolled under the header or footer are clipped rather than hidden,
/// because hiding one would take its keyboard focus away.
unsafe fn sync_children(hwnd: HWND, ctx: &Ctx) {
    // Collected first: positioning a child can re-enter `wndproc`.
    let placed: Vec<(i32, Option<Placement>)> = {
        let layout = ctx.layout.borrow();
        let vp = ctx.viewport();
        let (view_top, view_bottom) = layout.content_band(vp);
        let line_h = ctx.assets.borrow().line_h;
        CHILDREN
            .iter()
            .map(|&id| {
                let item = layout.items.iter().find(|i| i.hit == Hit::Child(id));
                let place = item.map(|item| {
                    let r = item.child_rect(layout.client_rect(item, vp), ctx.dpi.get(), line_h);
                    let h = r.bottom - r.top;
                    let clip_top = (view_top - r.top).clamp(0, h);
                    let clip_bottom = (view_bottom - r.top).clamp(0, h);
                    (r, clip_top, clip_bottom)
                });
                (id, place)
            })
            .collect()
    };
    for (id, place) in placed {
        let Ok(child) = GetDlgItem(Some(hwnd), id) else {
            continue;
        };
        let Some((r, clip_top, clip_bottom)) = place else {
            let _ = ShowWindow(child, SW_HIDE);
            continue;
        };
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let was_clipped = ctx.clipped.borrow().contains(&id);
        if clip_top > 0 || clip_bottom < h {
            let region = CreateRectRgn(0, clip_top, w, clip_bottom.max(clip_top));
            // Windows owns the region once this succeeds.
            if SetWindowRgn(child, Some(region), false) == 0 {
                let _ = DeleteObject(HGDIOBJ(region.0));
            } else if !was_clipped {
                ctx.clipped.borrow_mut().push(id);
            }
        } else if was_clipped {
            SetWindowRgn(child, None, false);
            ctx.clipped.borrow_mut().retain(|c| *c != id);
        }
        let _ = SetWindowPos(
            child,
            None,
            r.left,
            r.top,
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS | SWP_SHOWWINDOW,
        );
    }
}

unsafe fn on_child_notify(hwnd: HWND, ctx: &Ctx, id: i32, notify: u32) {
    if notify == EN_SETFOCUS {
        ctx.focused_child.set(Some(id));
        ctx.focus.set(None);
        invalidate(hwnd);
    } else if notify == EN_KILLFOCUS {
        ctx.focused_child.set(None);
        invalidate(hwnd);
    }
}

unsafe fn set_text(parent: HWND, id: i32, text: &str) {
    if let Ok(h) = GetDlgItem(Some(parent), id) {
        let t = wide(text);
        let _ = SetWindowTextW(h, PCWSTR(t.as_ptr()));
    }
}

unsafe fn get_text(parent: HWND, id: i32) -> String {
    let Ok(h) = GetDlgItem(Some(parent), id) else {
        return String::new();
    };
    let len = GetWindowTextLengthW(h);
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize + 1];
    let n = GetWindowTextW(h, &mut buf);
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

/// Carry out a click on (or keyboard press of) a painted control. Cancel and
/// Save destroy the window, which frees `ctx`.
unsafe fn activate(hwnd: HWND, ctx: &Ctx, hit: Hit) {
    match hit {
        Hit::Advanced => {
            let open = !ctx.advanced.get();
            ctx.advanced.set(open);
            // Reveal as much of the new card as fits, keeping the toggle in view.
            let target = if open {
                let layout = ctx.layout.borrow();
                let toggle = layout.items.iter().find(|i| i.hit == Hit::Advanced);
                toggle.map_or(0, |item| item.rect.top)
            } else {
                ctx.scroll.get()
            };
            apply_view(hwnd, ctx, target);
        }
        Hit::Day(_)
        | Hit::Autostart
        | Hit::KeepRunning
        | Hit::Projects
        | Hit::Rail
        | Hit::RailRing
        | Hit::RailName(_)
        | Hit::Theme(_) => {
            let mut switches = ctx.switches.get();
            switches.toggle(hit);
            ctx.switches.set(switches);
            if animations_enabled() {
                ctx.switch_anim.set(Some((hit, Instant::now())));
                SetTimer(Some(hwnd), TIMER_ANIMATE, 10, None);
            }
            invalidate(hwnd);
        }
        Hit::SignIn => start_sign_in(hwnd, ctx),
        Hit::Time(i) => open_time_picker(hwnd, ctx, i),
        // A stepper button already acted when it was pressed.
        Hit::Child(_) | Hit::Stepper(_) | Hit::Step(..) | Hit::Scrollbar => {}
        Hit::Cancel => {
            let _ = DestroyWindow(hwnd);
        }
        Hit::Save => save_and_close(hwnd, ctx),
    }
}

unsafe fn open_time_picker(hwnd: HWND, ctx: &Ctx, i: usize) {
    let anchor = {
        let layout = ctx.layout.borrow();
        let Some(item) = layout.items.iter().find(|item| item.hit == Hit::Time(i)) else {
            return;
        };
        let rect = layout.client_rect(item, ctx.viewport());
        let mut origin = POINT::default();
        let _ = ClientToScreen(hwnd, &mut origin);
        RECT {
            left: rect.left + origin.x,
            top: rect.top + origin.y,
            right: rect.right + origin.x,
            bottom: rect.bottom + origin.y,
        }
    };
    let initial = ctx.schedule.get().times[i].unwrap_or(DEFAULT_TIMES[i]);
    let (title, dark) = (TIME_LABELS[i], ctx.dark.get());
    time_picker::open(hwnd, WM_TIME_PICKED, i, anchor, title, initial, dark);
}

/// Step a schedule field and repaint it.
unsafe fn step_field(hwnd: HWND, ctx: &Ctx, field: Hit, up: bool) {
    let mut schedule = ctx.schedule.get();
    if schedule.step(field, up) {
        ctx.schedule.set(schedule);
        invalidate(hwnd);
    }
}

/// Let the wheel change the schedule field under the pointer. `pt` is in screen
/// pixels. Returns false when the wheel should scroll the window instead.
unsafe fn wheel_step(hwnd: HWND, ctx: &Ctx, pt: POINT, delta: i32) -> bool {
    let mut pt = pt;
    let _ = ScreenToClient(hwnd, &mut pt);
    let field = match ctx.hit(pt) {
        Some(Hit::Step(amount, _)) => Hit::Stepper(amount),
        Some(hit @ (Hit::Stepper(_) | Hit::Time(_))) => hit,
        _ => return false,
    };
    let scrolling = ctx.last_scroll.get();
    if scrolling.is_some_and(|at| at.elapsed() < WHEEL_GUARD) {
        return false;
    }
    let (last, rest) = ctx.step_rest.get();
    let units = delta + if last == Some(field) { rest } else { 0 };
    let notch = WHEEL_DELTA as i32;
    ctx.step_rest.set((Some(field), units % notch));
    for _ in 0..(units / notch).abs() {
        step_field(hwnd, ctx, field, units > 0);
    }
    true
}

/// Keys that change the focused schedule field. Returns false for the others.
unsafe fn on_schedule_key(hwnd: HWND, ctx: &Ctx, field: Hit, key: u16) -> bool {
    if [VK_UP.0, VK_RIGHT.0].contains(&key) {
        step_field(hwnd, ctx, field, true);
    } else if [VK_DOWN.0, VK_LEFT.0].contains(&key) {
        step_field(hwnd, ctx, field, false);
    } else if [VK_0.0, VK_NUMPAD0.0, VK_DELETE.0, VK_BACK.0].contains(&key) {
        let mut schedule = ctx.schedule.get();
        schedule.turn_off(field);
        ctx.schedule.set(schedule);
        invalidate(hwnd);
    } else {
        return false;
    }
    true
}

/// Handle a key pressed in the window or, with `child`, in one of its controls.
/// Returns false for keys the caller should process normally. The window (and
/// `ctx`) may be gone afterwards.
unsafe fn on_key(hwnd: HWND, ctx: &Ctx, key: u16, lp: LPARAM, child: Option<i32>) -> bool {
    let auto_repeat = lp.0 & (1 << 30) != 0;
    let held = |vk: u16| GetKeyState(vk as i32) < 0;
    if key == VK_TAB.0 {
        if !held(VK_CONTROL.0) {
            focus_next(hwnd, ctx, held(VK_SHIFT.0));
        }
    } else if key == VK_ESCAPE.0 {
        if ctx.pressed.get().is_some() {
            let _ = ReleaseCapture();
        } else if !auto_repeat {
            // A repeat is the tail of the press that closed the time picker.
            let _ = DestroyWindow(hwnd);
        }
    } else if key == VK_RETURN.0 {
        if auto_repeat {
            return true;
        }
        let focused_button = ctx.focus.get().filter(|hit| match hit {
            // Its focus always shows, like that of a text box.
            Hit::Time(_) => true,
            Hit::Stepper(_) => false,
            _ => ctx.focus_visible.get() && ctx.switches.get().get(*hit).is_none(),
        });
        match (child, focused_button) {
            (None, Some(hit)) => activate(hwnd, ctx, hit),
            _ => save_and_close(hwnd, ctx),
        }
    } else if key == VK_SPACE.0 && child.is_none() {
        if let (Some(hit), false) = (ctx.focus.get(), auto_repeat) {
            activate(hwnd, ctx, hit);
        }
    } else if let (Some(hit @ (Hit::Stepper(_) | Hit::Time(_))), None) = (ctx.focus.get(), child) {
        return on_schedule_key(hwnd, ctx, hit, key);
    } else {
        return false;
    }
    true
}

unsafe fn focus_next(hwnd: HWND, ctx: &Ctx, backwards: bool) {
    let stops: Vec<Hit> = {
        let layout = ctx.layout.borrow();
        layout.items.iter().map(|item| item.hit).collect()
    };
    let current = ctx.focused_child.get().map(Hit::Child).or(ctx.focus.get());
    let current = current.and_then(|hit| stops.iter().position(|stop| *stop == hit));
    let next = match (current, backwards) {
        (None, false) => 0,
        (None, true) => stops.len() - 1,
        (Some(i), false) => (i + 1) % stops.len(),
        (Some(i), true) => (i + stops.len() - 1) % stops.len(),
    };
    let hit = stops[next];

    let reveal = {
        let layout = ctx.layout.borrow();
        let item = layout.items.iter().find(|item| item.hit == hit);
        item.map(|item| layout.scroll_to_reveal(item, ctx.viewport(), ctx.px(12)))
    };
    if let Some(offset) = reveal {
        scroll_to(hwnd, ctx, offset);
    }
    if let Hit::Child(id) = hit {
        if let Ok(child) = GetDlgItem(Some(hwnd), id) {
            let _ = SetFocus(Some(child));
            SendMessageW(child, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
    } else {
        let _ = SetFocus(Some(hwnd));
        ctx.focus.set(Some(hit));
        ctx.focus_visible.set(true);
    }
    invalidate(hwnd);
}

// ---------------------------------------------------------------------------
// Theme
// ---------------------------------------------------------------------------

struct Palette {
    window: u32,
    card: u32,
    border: u32,
    input: u32,
    input_border: u32,
    text: u32,
    text_dim: u32,
    button: u32,
    /// Track of a switch that is off.
    switch_off: u32,
    /// Background and text of the green "Connected" pill.
    connected: (u32, u32),
}

impl Palette {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                window: 0x16181F,
                card: 0x1E2028,
                border: 0x2E313D,
                input: 0x14161D,
                input_border: 0x383C4B,
                text: 0xF3F4F6,
                text_dim: 0x9BA1B0,
                button: 0x2A2D38,
                switch_off: 0x4A4F60,
                connected: (0x1B3527, 0x4ADE80),
            }
        } else {
            Self {
                window: 0xF5F3EE,
                card: 0xFCFBF9,
                border: 0xE4E2DC,
                input: 0xFFFFFF,
                input_border: 0xD8D5CD,
                text: 0x18181B,
                text_dim: 0x646873,
                button: 0xEFECE6,
                switch_off: 0xBDB9AE,
                connected: (0xE6F7EC, 0x15803D),
            }
        }
    }
}

/// A brush that is freed on drop.
struct Brush(HBRUSH);

impl Brush {
    fn new(color: u32) -> Self {
        Self(unsafe { CreateSolidBrush(colorref(color)) })
    }
}

impl Drop for Brush {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.0 .0));
        }
    }
}

/// Fonts and logo for one DPI.
struct Assets {
    title: HFONT,
    /// Card headings and buttons.
    strong: HFONT,
    body: HFONT,
    small: HFONT,
    pill: HFONT,
    /// Line height of `body`, which is also the height of the native edits.
    line_h: i32,
    logo: Vec<u8>,
}

const LOGO: i32 = 24;

impl Assets {
    fn new(dpi: i32) -> Self {
        let regular = "Segoe UI";
        let semibold = "Segoe UI Semibold";
        let body = create_font(regular, 13, 400, dpi);
        Self {
            title: create_font(regular, 18, 700, dpi),
            strong: create_font(semibold, 13, 600, dpi),
            body,
            small: create_font(regular, 12, 400, dpi),
            pill: create_font(semibold, 12, 600, dpi),
            line_h: line_height(body),
            logo: crate::tray::render_icon_bgra(scale(LOGO, dpi) as usize, None),
        }
    }
}

impl Drop for Assets {
    fn drop(&mut self) {
        delete_fonts(&[self.title, self.strong, self.body, self.small, self.pill]);
    }
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

// Logical (96 DPI) metrics.
const WIDTH: i32 = 520;
const PAD: i32 = 20;
const CARD_PAD: i32 = 16;
const CARD_GAP: i32 = 10;
const HEADER_H: i32 = 58;
const FOOTER_H: i32 = 60;
/// Left edge and width of the controls inside a card.
const INNER: i32 = PAD + CARD_PAD;
const INNER_W: i32 = WIDTH - 2 * INNER;
const COLUMN_GAP: i32 = 16;
const COLUMN_W: i32 = (INNER_W - COLUMN_GAP) / 2;
const COLUMN_2: i32 = INNER + COLUMN_W + COLUMN_GAP;
const FIELD_H: i32 = 32;
/// Distance from the top of a label to the top of the field under it.
const LABEL_H: i32 = 20;
const STEP_W: i32 = 34;

/// Which band of the window an item belongs to. Header and footer are pinned;
/// the content between them scrolls when the window does not fit the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Zone {
    Header,
    Content,
    Footer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Primary,
    Secondary,
    Day,
    /// A labelled row with a toggle switch and an optional second line.
    Switch(&'static str),
    Disclosure,
    /// A number with − and + buttons at its right end.
    Stepper,
    /// A time that opens the clock-face picker.
    Time,
    /// Frame around a native edit.
    Field,
}

/// An interactive element. `rect` is relative to the top of its zone.
#[derive(Clone, Copy, Debug)]
struct Item {
    zone: Zone,
    hit: Hit,
    kind: Kind,
    label: &'static str,
    rect: RECT,
}

impl Item {
    /// Where the native control goes inside this item's painted frame.
    fn child_rect(&self, frame: RECT, dpi: i32, line_h: i32) -> RECT {
        let top = frame.top + (frame.bottom - frame.top - line_h) / 2;
        RECT {
            left: frame.left + scale(10, dpi),
            top,
            right: frame.right - scale(10, dpi),
            bottom: top + line_h,
        }
    }
}

/// The − and + buttons at the right end of a stepper.
fn step_buttons(frame: RECT, dpi: i32) -> [RECT; 2] {
    let w = scale(STEP_W, dpi);
    [2, 1].map(|from_right| RECT {
        left: frame.right - from_right * w,
        right: frame.right - (from_right - 1) * w,
        ..frame
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextStyle {
    Heading,
    Body,
    Label,
    Hint,
    HintRight,
}

#[derive(Clone, Copy, Debug)]
enum Caption {
    Fixed(&'static str),
    AccountStatus,
    TokenHint,
}

/// How far the content is scrolled and how tall the window currently is.
#[derive(Clone, Copy)]
struct Viewport {
    client_h: i32,
    scroll: i32,
}

/// Painted elements in physical pixels, for one view at one DPI.
#[derive(Default)]
struct Layout {
    dpi: i32,
    width: i32,
    header: i32,
    content: i32,
    footer: i32,
    /// In Tab order.
    items: Vec<Item>,
    cards: Vec<RECT>,
    dividers: Vec<RECT>,
    texts: Vec<(Caption, TextStyle, RECT)>,
    account_pill: Option<RECT>,
}

impl Layout {
    fn compute(advanced: bool, dpi: i32) -> Self {
        let mut l = Self {
            dpi,
            width: scale(WIDTH, dpi),
            header: scale(HEADER_H, dpi),
            footer: scale(FOOTER_H, dpi),
            ..Default::default()
        };
        l.content = scale(l.body(advanced), dpi);
        for (hit, kind, label, left) in [
            (Hit::Cancel, Kind::Secondary, "Cancel", WIDTH - PAD - 200),
            (Hit::Save, Kind::Primary, "Save", WIDTH - PAD - 96),
        ] {
            let rect = l.rect(left, 14, 96, 32);
            l.item(Zone::Footer, hit, kind, label, rect);
        }
        l
    }

    /// Scale a rectangle given as logical position and size.
    fn rect(&self, left: i32, top: i32, width: i32, height: i32) -> RECT {
        RECT {
            left: scale(left, self.dpi),
            top: scale(top, self.dpi),
            right: scale(left + width, self.dpi),
            bottom: scale(top + height, self.dpi),
        }
    }

    fn item(&mut self, zone: Zone, hit: Hit, kind: Kind, label: &'static str, rect: RECT) {
        self.items.push(Item {
            zone,
            hit,
            kind,
            label,
            rect,
        });
    }

    fn card(&mut self, top: i32, bottom: i32) {
        let rect = self.rect(PAD, top, WIDTH - 2 * PAD, bottom - top);
        self.cards.push(rect);
    }

    fn text(&mut self, caption: Caption, style: TextStyle, left: i32, top: i32, width: i32) {
        // Taller than the 16 px line so centring never clips descenders.
        let rect = self.rect(left, top - 2, width, 20);
        self.texts.push((caption, style, rect));
    }

    fn heading(&mut self, label: &'static str, top: i32) {
        self.text(
            Caption::Fixed(label),
            TextStyle::Heading,
            INNER,
            top,
            INNER_W,
        );
    }

    /// A native edit in a painted frame.
    fn field(&mut self, id: i32, left: i32, top: i32, width: i32) {
        let rect = self.rect(left, top, width, FIELD_H);
        self.item(Zone::Content, Hit::Child(id), Kind::Field, "", rect);
    }

    /// A stepper or time field in one of the two columns, under its label.
    fn schedule_field(&mut self, hit: Hit, kind: Kind, label: &'static str, x: i32, y: i32) {
        self.text(Caption::Fixed(label), TextStyle::Label, x, y, COLUMN_W);
        let rect = self.rect(x, y + LABEL_H, COLUMN_W, FIELD_H);
        self.item(Zone::Content, hit, kind, label, rect);
    }

    fn button(&mut self, hit: Hit, label: &'static str, left: i32, top: i32, width: i32) {
        let rect = self.rect(left, top, width, FIELD_H);
        self.item(Zone::Content, hit, Kind::Secondary, label, rect);
    }

    /// A full-width switch row. Returns the y below it.
    fn switch(&mut self, hit: Hit, label: &'static str, note: &'static str, top: i32) -> i32 {
        let height = if note.is_empty() { 38 } else { 48 };
        let rect = self.rect(INNER, top, INNER_W, height);
        self.item(Zone::Content, hit, Kind::Switch(note), label, rect);
        top + height
    }

    /// A row of choices of which one is on. Returns the y below it.
    fn choices(
        &mut self,
        label: &'static str,
        options: [(&'static str, i32); 3],
        hit: fn(usize) -> Hit,
        top: i32,
    ) -> i32 {
        let gap = 6;
        let taken: i32 = options.iter().map(|(_, width)| width + gap).sum();
        let mut left = INNER + INNER_W - taken + gap;
        self.text(
            Caption::Fixed(label),
            TextStyle::Body,
            INNER,
            top + 16,
            INNER_W - taken,
        );
        for (i, (option, width)) in options.into_iter().enumerate() {
            let rect = self.rect(left, top + 9, width, 30);
            self.item(Zone::Content, hit(i), Kind::Day, option, rect);
            left += width + gap;
        }
        top + 49
    }

    fn divider(&mut self, top: i32) {
        let line = self.rect(INNER, top, INNER_W, 0);
        self.dividers.push(RECT {
            bottom: line.top + scale(1, self.dpi),
            ..line
        });
    }

    /// Lay out the scrolling content. Returns its logical height.
    fn body(&mut self, advanced: bool) -> i32 {
        // Account
        self.card(0, 66);
        self.account_pill = Some(self.rect(INNER, 12, INNER_W, 22));
        self.text(
            Caption::AccountStatus,
            TextStyle::Hint,
            INNER,
            40,
            INNER_W - 130,
        );
        self.button(Hit::SignIn, "", INNER + INNER_W - 114, 17, 114);

        // Schedule
        let top = 66 + CARD_GAP;
        self.heading("Schedule", top + 14);
        let mut y = top + 40;
        for (amount, label, x) in [
            (Amount::IdleTimeout, "Idle timeout", INNER),
            (Amount::DailyGoal, "Daily goal", COLUMN_2),
        ] {
            self.schedule_field(Hit::Stepper(amount), Kind::Stepper, label, x, y);
        }
        y += LABEL_H + FIELD_H + 12;
        for (i, x) in [INNER, COLUMN_2].into_iter().enumerate() {
            self.schedule_field(Hit::Time(i), Kind::Time, TIME_LABELS[i], x, y);
        }
        y += LABEL_H + FIELD_H + 14;
        self.text(
            Caption::Fixed("Personal days · team hours override after sync"),
            TextStyle::Label,
            INNER,
            y,
            INNER_W,
        );
        y += LABEL_H + 2;
        let gap = 6;
        for (i, day) in DAYS.into_iter().enumerate() {
            let edge = |i: i32| INNER + i * (INNER_W + gap) / DAYS.len() as i32;
            let left = edge(i as i32);
            let rect = self.rect(left, y, edge(i as i32 + 1) - gap - left, 30);
            self.item(Zone::Content, Hit::Day(i), Kind::Day, day, rect);
        }
        y += 30 + CARD_PAD;
        self.card(top, y);

        // Behavior
        let top = y + CARD_GAP;
        self.heading("Behavior", top + 14);
        y = self.switch(
            Hit::Autostart,
            "Start clocked automatically at login",
            "",
            top + 34,
        );
        self.divider(y);
        y = self.switch(
            Hit::KeepRunning,
            "Keep clocked running",
            "Relaunch on unlock too",
            y + 1,
        );
        self.divider(y);
        y = self.choices(
            "Colors",
            [("Match Windows", 116), ("Light", 70), ("Dark", 70)],
            Hit::Theme,
            y,
        );
        self.card(top, y);

        // Projects
        let top = y + CARD_GAP;
        y = self.switch(
            Hit::Projects,
            "Enable projects",
            "Pick what you are working on at the edge of the screen",
            top + 6,
        );
        self.divider(y);
        y = self.switch(
            Hit::Rail,
            "Show the side rail",
            "Ctrl+Alt+P opens it even when it is hidden",
            y + 1,
        );
        self.divider(y);
        y = self.switch(
            Hit::RailRing,
            "Show today's time on the rail (hours in a ring of minutes)",
            "",
            y + 1,
        );
        self.divider(y);
        y = self.choices(
            "Show project name",
            [("Always", 78), ("After switching", 116), ("Never", 70)],
            Hit::RailName,
            y,
        );
        self.card(top, y);

        // Advanced
        y += 6;
        let rect = self.rect(PAD, y, 170, 32);
        self.item(Zone::Content, Hit::Advanced, Kind::Disclosure, "", rect);
        y += 32 + 6;
        if !advanced {
            return y;
        }
        let top = y;
        y += 14;
        self.text(
            Caption::Fixed("Worker URL"),
            TextStyle::Label,
            INNER,
            y,
            120,
        );
        self.text(
            Caption::Fixed("Defaults to clocked.easytomanage.com"),
            TextStyle::HintRight,
            INNER + 120,
            y,
            INNER_W - 120,
        );
        self.field(ID_WORKER_URL, INNER, y + LABEL_H, INNER_W);
        y += LABEL_H + FIELD_H + 12;
        self.text(Caption::Fixed("Sync token"), TextStyle::Label, INNER, y, 90);
        self.text(
            Caption::Fixed("Only if you can't sign in"),
            TextStyle::HintRight,
            INNER + 90,
            y,
            INNER_W - 90,
        );
        self.field(ID_TOKEN, INNER, y + LABEL_H, INNER_W);
        y += LABEL_H + FIELD_H + 6;
        self.text(Caption::TokenHint, TextStyle::Hint, INNER, y, INNER_W);
        y += 16 + 14;
        self.card(top, y);
        y + 10
    }

    /// Client height that shows everything without scrolling.
    fn height(&self) -> i32 {
        self.header + self.content + self.footer
    }

    fn max_scroll(&self, client_h: i32) -> i32 {
        (self.height() - client_h).max(0)
    }

    /// Top and bottom of the scrolling band between header and footer.
    fn content_band(&self, vp: Viewport) -> (i32, i32) {
        (self.header, (vp.client_h - self.footer).max(self.header))
    }

    fn zone_top(&self, zone: Zone, vp: Viewport) -> i32 {
        match zone {
            Zone::Header => 0,
            Zone::Content => self.header - vp.scroll,
            Zone::Footer => vp.client_h - self.footer,
        }
    }

    fn client_rect(&self, item: &Item, vp: Viewport) -> RECT {
        offset(item.rect, self.zone_top(item.zone, vp))
    }

    /// The scrollbar thumb, when the content does not fit.
    fn scroll_thumb(&self, vp: Viewport) -> Option<RECT> {
        let max = self.max_scroll(vp.client_h);
        let (top, bottom) = self.content_band(vp);
        let px = |v| scale(v, self.dpi);
        let track = bottom - top;
        if max == 0 || track <= 0 {
            return None;
        }
        let length = (track * track / self.content.max(1)).clamp(px(28).min(track), track);
        let top = top + (track - length) * vp.scroll.clamp(0, max) / max;
        Some(RECT {
            left: self.width - px(12),
            top,
            right: self.width - px(4),
            bottom: top + length,
        })
    }

    /// Content distance to scroll when the thumb is dragged by `dy` pixels.
    fn drag_distance(&self, dy: i32, vp: Viewport) -> i32 {
        let Some(thumb) = self.scroll_thumb(vp) else {
            return 0;
        };
        let (top, bottom) = self.content_band(vp);
        let travel = (bottom - top - (thumb.bottom - thumb.top)).max(1);
        dy * self.max_scroll(vp.client_h) / travel
    }

    /// Smallest scroll change that brings `item` fully into view.
    fn scroll_to_reveal(&self, item: &Item, vp: Viewport, margin: i32) -> i32 {
        if item.zone != Zone::Content {
            return vp.scroll;
        }
        let (top, bottom) = self.content_band(vp);
        let lowest = item.rect.bottom + margin - (bottom - top);
        let highest = item.rect.top - LABEL_H * self.dpi / 96 - margin;
        vp.scroll.max(lowest).min(highest.max(0))
    }

    fn hit(&self, pt: POINT, vp: Viewport) -> Option<Hit> {
        if self.scroll_thumb(vp).is_some_and(|r| contains(r, pt)) {
            return Some(Hit::Scrollbar);
        }
        let (top, bottom) = self.content_band(vp);
        let zone = if pt.y < top {
            Zone::Header
        } else if pt.y < bottom {
            Zone::Content
        } else {
            Zone::Footer
        };
        self.items
            .iter()
            .map(|item| (item, self.client_rect(item, vp)))
            .find(|(item, rect)| item.zone == zone && contains(*rect, pt))
            .map(|(item, rect)| match item.hit {
                Hit::Stepper(amount) => {
                    let buttons = step_buttons(rect, self.dpi);
                    match buttons.iter().position(|r| contains(*r, pt)) {
                        Some(i) => Hit::Step(amount, i == 1),
                        None => item.hit,
                    }
                }
                hit => hit,
            })
    }
}

fn offset(rect: RECT, dy: i32) -> RECT {
    RECT {
        top: rect.top + dy,
        bottom: rect.bottom + dy,
        ..rect
    }
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

fn paint(ctx: &Ctx, canvas: &mut Canvas) {
    let palette = Palette::new(ctx.dark.get());
    let layout = ctx.layout.borrow();
    let vp = ctx.viewport();
    let dy = layout.zone_top(Zone::Content, vp);
    let line = ctx.px(1);

    canvas.clear(palette.window);
    for card in &layout.cards {
        let radius = ctx.px(8) as f32;
        canvas.framed(
            offset(*card, dy),
            radius,
            line,
            palette.border,
            palette.card,
        );
    }
    for divider in &layout.dividers {
        canvas.fill_rect(offset(*divider, dy), palette.border);
    }
    if let Some(pill) = layout.account_pill {
        paint_account_pill(ctx, canvas, &palette, offset(pill, dy));
    }
    for (caption, style, rect) in &layout.texts {
        paint_text(ctx, canvas, &palette, *caption, *style, offset(*rect, dy));
    }
    let of_zone = |zone| layout.items.iter().filter(move |item| item.zone == zone);
    for item in of_zone(Zone::Content) {
        paint_item(ctx, canvas, &palette, item, layout.client_rect(item, vp));
    }

    // The pinned bands cover whatever content is scrolled beneath them.
    let (top, bottom) = layout.content_band(vp);
    let band = |top, bottom| RECT {
        left: 0,
        top,
        right: layout.width,
        bottom,
    };
    canvas.fill_rect(band(0, top), palette.window);
    canvas.fill_rect(band(bottom, vp.client_h), palette.window);
    canvas.fill_rect(band(bottom, bottom + line), palette.border);
    if vp.scroll > 0 {
        canvas.fill_rect(band(top - line, top), palette.border);
    }
    paint_header(ctx, canvas, &palette, &layout);
    for item in of_zone(Zone::Header).chain(of_zone(Zone::Footer)) {
        paint_item(ctx, canvas, &palette, item, layout.client_rect(item, vp));
    }

    // While the window is still growing the content only overflows briefly.
    if let (Some(thumb), None) = (layout.scroll_thumb(vp), ctx.resize.get()) {
        let active = [ctx.hover.get(), ctx.pressed.get()].contains(&Some(Hit::Scrollbar));
        let inset = if active { ctx.px(1) } else { ctx.px(2) };
        let thumb = RECT {
            left: thumb.left + inset,
            right: thumb.right - inset,
            ..thumb
        };
        let strength = if active { 0.45 } else { 0.25 };
        let color = blend(palette.window, palette.text, strength);
        canvas.fill_rounded(thumb, ctx.px(4) as f32, color);
    }
}

fn paint_header(ctx: &Ctx, canvas: &mut Canvas, palette: &Palette, layout: &Layout) {
    let assets = ctx.assets.borrow();
    let logo = ctx.px(LOGO);
    let left = ctx.px(PAD);
    canvas.draw_bgra(left, (layout.header - logo) / 2, logo, &assets.logo);
    let title = RECT {
        left: left + logo + ctx.px(10),
        top: 0,
        right: layout.width,
        bottom: layout.header - ctx.px(2),
    };
    canvas.text(
        "Settings",
        title,
        assets.title,
        palette.text,
        DT_LEFT | DT_VCENTER,
    );
}

fn paint_account_pill(ctx: &Ctx, canvas: &mut Canvas, palette: &Palette, area: RECT) {
    let (label, (bg, text), dot) = if ctx.account.borrow().connected {
        ("Connected", palette.connected, GREEN)
    } else {
        (
            "Not signed in",
            (palette.button, palette.text_dim),
            palette.text_dim,
        )
    };
    let font = ctx.assets.borrow().pill;
    let pill = RECT {
        right: area.left + ctx.px(29) + text_width(canvas.dc, font, label),
        ..area
    };
    let half_h = (pill.bottom - pill.top) as f32 / 2.0;
    canvas.fill_rounded(pill, half_h, bg);
    canvas.fill_circle(
        (pill.left + ctx.px(12)) as f32,
        pill.top as f32 + half_h,
        3.0 * ctx.dpi.get() as f32 / 96.0,
        dot,
    );
    let label_rect = RECT {
        left: pill.left + ctx.px(19),
        bottom: pill.bottom - ctx.px(1),
        ..pill
    };
    canvas.text(label, label_rect, font, text, DT_LEFT | DT_VCENTER);
}

fn paint_text(
    ctx: &Ctx,
    canvas: &mut Canvas,
    palette: &Palette,
    caption: Caption,
    style: TextStyle,
    rect: RECT,
) {
    let account = ctx.account.borrow();
    if let (Caption::AccountStatus, true, false) = (caption, account.connected, account.signing_in)
    {
        if let Some(info) = &*ctx.account_info.borrow() {
            return paint_identity(ctx, canvas, palette, info, rect);
        }
    }
    let text = match caption {
        Caption::Fixed(text) => text,
        Caption::AccountStatus => account.status,
        Caption::TokenHint => &account.token_hint,
    };
    let assets = ctx.assets.borrow();
    let (font, color, align) = match style {
        TextStyle::Heading => (assets.strong, palette.text, DT_LEFT),
        TextStyle::Body => (assets.body, palette.text, DT_LEFT),
        TextStyle::Label => (assets.small, palette.text, DT_LEFT),
        TextStyle::Hint => (assets.small, palette.text_dim, DT_LEFT),
        TextStyle::HintRight => (assets.small, palette.text_dim, DT_RIGHT),
    };
    canvas.text(
        text,
        rect,
        font,
        color,
        align | DT_VCENTER | DT_END_ELLIPSIS,
    );
}

/// Who is signed in: the name in bold, then the email if it fits.
fn paint_identity(
    ctx: &Ctx,
    canvas: &mut Canvas,
    palette: &Palette,
    info: &AccountInfo,
    rect: RECT,
) {
    let assets = ctx.assets.borrow();
    let format = DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS;
    let primary = info.display_primary().unwrap_or_default();
    canvas.text(primary, rect, assets.pill, palette.text, format);
    let rest = RECT {
        left: rect.left + text_width(canvas.dc, assets.pill, primary),
        ..rect
    };
    if let Some(secondary) = info.display_secondary() {
        if rest.right - rest.left >= ctx.px(60) {
            let text = format!(" · {secondary}");
            canvas.text(&text, rest, assets.small, palette.text_dim, format);
        }
    }
}

/// A line with round ends.
fn fill_line(canvas: &mut Canvas, from: (f32, f32), to: (f32, f32), thickness: f32, color: u32) {
    let radius = thickness / 2.0;
    let bounds = RECT {
        left: (from.0.min(to.0) - radius).floor() as i32 - 1,
        top: (from.1.min(to.1) - radius).floor() as i32 - 1,
        right: (from.0.max(to.0) + radius).ceil() as i32 + 1,
        bottom: (from.1.max(to.1) + radius).ceil() as i32 + 1,
    };
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length_sq = (dx * dx + dy * dy).max(f32::EPSILON);
    canvas.fill_shape(bounds, color, |x, y| {
        let (px, py) = (x - from.0, y - from.1);
        let t = ((px * dx + py * dy) / length_sq).clamp(0.0, 1.0);
        (px - dx * t).hypot(py - dy * t) - radius
    });
}

/// A stepper or time field: its value on the left, its controls on the right.
fn paint_schedule_field(
    ctx: &Ctx,
    canvas: &mut Canvas,
    palette: &Palette,
    item: &Item,
    rect: RECT,
) {
    let assets = ctx.assets.borrow();
    let schedule = ctx.schedule.get();
    let (hover, pressed) = (ctx.hover.get(), ctx.pressed.get());
    let line = ctx.px(1);
    let unit = ctx.dpi.get() as f32 / 96.0;
    // Like a text box, these show their focus even after a click.
    let (thickness, border) = if ctx.focus.get() == Some(item.hit) {
        (line.max(ctx.px(3) / 2), AMBER)
    } else {
        (line, palette.input_border)
    };
    let shade = |hit: Hit| match (hover == Some(hit), pressed) {
        (true, Some(p)) if p == hit => 0.14,
        (true, None) => 0.07,
        _ => 0.0,
    };
    let fill = if item.kind == Kind::Time {
        blend(palette.input, palette.text, shade(item.hit) / 2.0)
    } else {
        palette.input
    };
    canvas.framed(rect, ctx.px(6) as f32, thickness, border, fill);

    let (label, off) = schedule.label(item.hit, crate::clock::twelve_hour());
    let color = if off { palette.text_dim } else { palette.text };
    let text_rect = RECT {
        left: rect.left + ctx.px(10),
        right: rect.right
            - ctx.px(if item.kind == Kind::Time {
                36
            } else {
                2 * STEP_W
            }),
        bottom: rect.bottom - line,
        ..rect
    };
    let format = DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS;
    canvas.text(&label, text_rect, assets.body, color, format);

    let mid_y = (rect.top + rect.bottom) as f32 / 2.0;
    if let Hit::Time(i) = item.hit {
        let centre = (rect.right as f32 - 18.0 * unit, mid_y);
        let color = if off {
            palette.text_dim
        } else {
            blend(palette.text_dim, palette.text, 0.4)
        };
        canvas.fill_circle(centre.0, centre.1, 7.5 * unit, color);
        canvas.fill_circle(centre.0, centre.1, 6.1 * unit, fill);
        // The little clock shows the chosen time.
        let time = schedule.times[i].unwrap_or(DEFAULT_TIMES[i]) as f32;
        for (turn, reach) in [(time / 720.0, 2.9), (time / 60.0, 4.4)] {
            let (sin, cos) = (turn * std::f32::consts::TAU).sin_cos();
            let tip = (centre.0 + sin * reach * unit, centre.1 - cos * reach * unit);
            fill_line(canvas, centre, tip, 1.3 * unit, color);
        }
        return;
    }

    let Hit::Stepper(amount) = item.hit else {
        return;
    };
    for (i, button) in step_buttons(rect, ctx.dpi.get()).into_iter().enumerate() {
        let up = i == 1;
        let separator = RECT {
            left: button.left,
            top: rect.top + ctx.px(7),
            right: button.left + line,
            bottom: rect.bottom - ctx.px(7),
        };
        canvas.fill_rect(separator, palette.input_border);
        let shade = shade(Hit::Step(amount, up));
        if shade > 0.0 {
            let lit = inflate(button, -ctx.px(3));
            let lit = RECT {
                left: lit.left + line,
                ..lit
            };
            let fill = blend(palette.input, palette.text, shade);
            canvas.fill_rounded(lit, ctx.px(4) as f32, fill);
        }
        let mut stepped = schedule;
        let color = if stepped.step(item.hit, up) {
            palette.text
        } else {
            blend(palette.input, palette.text_dim, 0.5)
        };
        // Whole pixels keep the bars sharp.
        let (thick, reach) = (line.max(ctx.px(3) / 2), ctx.px(5));
        let x = (button.left + line + button.right - thick) / 2;
        let y = (button.top + button.bottom - thick) / 2;
        let bar = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        canvas.fill_rect(bar(x - reach, y, x + reach + thick, y + thick), color);
        if up {
            canvas.fill_rect(bar(x, y - reach, x + thick, y + reach + thick), color);
        }
    }
}

fn paint_item(ctx: &Ctx, canvas: &mut Canvas, palette: &Palette, item: &Item, rect: RECT) {
    let assets = ctx.assets.borrow();
    let over = ctx.hover.get() == Some(item.hit);
    let pressed = ctx.pressed.get() == Some(item.hit);
    let lit = over && (pressed || ctx.pressed.get().is_none());
    let on = ctx.switches.get().get(item.hit).unwrap_or(false);
    let line = ctx.px(1);
    let mut ring = ctx.px(8);
    // Text sits a pixel high so it looks centred despite its descenders.
    let centred = RECT {
        bottom: rect.bottom - line,
        ..rect
    };
    let centre = DT_CENTER | DT_VCENTER;

    let amber = match (lit, pressed) {
        (true, true) => blend(AMBER, 0x000000, 0.12),
        (true, false) => blend(AMBER, 0xFFFFFF, 0.16),
        _ => AMBER,
    };
    let secondary = match (lit, pressed) {
        (true, true) => blend(palette.button, palette.text, 0.14),
        (true, false) => blend(palette.button, palette.text, 0.07),
        _ => palette.button,
    };

    match item.kind {
        Kind::Primary | Kind::Secondary => {
            let connected = ctx.account.borrow().connected;
            let (label, primary) = match item.hit {
                Hit::SignIn if connected => ("Sign in again", false),
                Hit::SignIn => ("Sign in", true),
                _ => (item.label, item.kind == Kind::Primary),
            };
            let radius = ctx.px(6) as f32;
            let text = if primary {
                canvas.fill_rounded(rect, radius, amber);
                INK
            } else {
                canvas.framed(rect, radius, line, palette.border, secondary);
                palette.text
            };
            canvas.text(label, centred, assets.strong, text, centre);
        }
        Kind::Day => {
            let radius = (rect.bottom - rect.top) as f32 / 2.0;
            ring = rect.bottom - rect.top;
            let text = if on {
                canvas.fill_rounded(rect, radius, amber);
                INK
            } else {
                let fill = if lit { secondary } else { palette.card };
                canvas.framed(rect, radius, line, palette.input_border, fill);
                palette.text_dim
            };
            canvas.text(item.label, centred, assets.pill, text, centre);
        }
        Kind::Switch(note) => {
            let switch = switch_rect(ctx, rect);
            let text_rect = RECT {
                right: switch.left - ctx.px(12),
                ..centred
            };
            let left = DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS;
            if note.is_empty() {
                canvas.text(item.label, text_rect, assets.body, palette.text, left);
            } else {
                let split = rect.top + ctx.px(25);
                let label = RECT {
                    top: rect.top + ctx.px(5),
                    bottom: split + ctx.px(2),
                    ..text_rect
                };
                let below = RECT {
                    top: split - ctx.px(2),
                    bottom: split + ctx.px(18),
                    ..text_rect
                };
                canvas.text(item.label, label, assets.body, palette.text, left);
                canvas.text(note, below, assets.small, palette.text_dim, left);
            }
            paint_switch(ctx, canvas, palette, item.hit, switch, on, lit);
        }
        Kind::Disclosure => {
            let open = ctx.advanced.get();
            let color = if lit { palette.text } else { palette.text_dim };
            let unit = ctx.dpi.get() as f32 / 96.0;
            canvas.chevron(
                rect.left as f32 + 11.0 * unit,
                (rect.top + rect.bottom) as f32 / 2.0,
                3.5 * unit,
                1.5 * unit,
                open,
                color,
            );
            let label = if open {
                "Hide advanced"
            } else {
                "Advanced settings"
            };
            let label_rect = RECT {
                left: rect.left + ctx.px(24),
                ..centred
            };
            canvas.text(
                label,
                label_rect,
                assets.strong,
                color,
                DT_LEFT | DT_VCENTER,
            );
        }
        Kind::Stepper | Kind::Time => {
            return paint_schedule_field(ctx, canvas, palette, item, rect);
        }
        Kind::Field => {
            let focused = ctx.focused_child.get().map(Hit::Child) == Some(item.hit);
            let (thickness, border) = if focused {
                (line.max(ctx.px(3) / 2), AMBER)
            } else {
                (line, palette.input_border)
            };
            let radius = ctx.px(6) as f32;
            canvas.framed(rect, radius, thickness, border, palette.input);
        }
    }

    if ctx.focus_visible.get() && ctx.focus.get() == Some(item.hit) {
        let color = blend(palette.card, palette.text, 0.8);
        let width = 1.5 * ctx.dpi.get() as f32 / 96.0;
        canvas.stroke_rounded(inflate(rect, ctx.px(2)), ring as f32, width, color);
    }
}

fn switch_rect(ctx: &Ctx, row: RECT) -> RECT {
    let (w, h) = (ctx.px(38), ctx.px(20));
    let top = row.top + (row.bottom - row.top - h) / 2;
    RECT {
        left: row.right - w,
        top,
        right: row.right,
        bottom: top + h,
    }
}

fn paint_switch(
    ctx: &Ctx,
    canvas: &mut Canvas,
    palette: &Palette,
    hit: Hit,
    rect: RECT,
    on: bool,
    lit: bool,
) {
    let moved = match ctx.switch_anim.get() {
        Some((moving, start)) if moving == hit => progress(start, SWITCH_TIME),
        _ => 1.0,
    };
    // 0 is off, 1 is on.
    let position = if on { moved } else { 1.0 - moved };
    let track = blend(palette.switch_off, AMBER, position);
    let track = if lit {
        blend(track, palette.text, 0.08)
    } else {
        track
    };
    let radius = (rect.bottom - rect.top) as f32 / 2.0;
    canvas.fill_rounded(rect, radius, track);
    let left = rect.left as f32 + radius;
    let travel = (rect.right - rect.left) as f32 - 2.0 * radius;
    let knob = 7.0 * ctx.dpi.get() as f32 / 96.0;
    canvas.fill_circle(
        left + travel * position,
        rect.top as f32 + radius,
        knob,
        0xFFFFFF,
    );
}

// ---------------------------------------------------------------------------
// Loading and saving
// ---------------------------------------------------------------------------

/// Parse a 24-hour `H:MM` or `HH:MM` time into minutes since midnight.
fn parse_hhmm(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m) = (h.trim(), m.trim());
    let digits = |v: &str| v.bytes().all(|b| b.is_ascii_digit());
    if !(1..=2).contains(&h.len()) || m.len() != 2 || !digits(h) || !digits(m) {
        return None;
    }
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Hours with at most two decimals, and none when whole.
fn fmt_hours(h: f64) -> String {
    ((h * 100.0).round() / 100.0).to_string()
}

fn known_account(c: &Config) -> Option<AccountInfo> {
    crate::account::cached_for_config(c).filter(|info| !info.is_empty())
}

/// Show the connection in `c` with whatever is known about its account, and look
/// up the current name and email in the background.
unsafe fn show_account(hwnd: HWND, ctx: &Ctx, c: &Config) {
    ctx.account.replace(Account::from_config(c));
    ctx.account_info.replace(known_account(c));
    invalidate(hwnd);
    if c.bearer_token.trim().is_empty() {
        return;
    }
    let c = c.clone();
    let settings = hwnd.0 as isize;
    std::thread::spawn(move || {
        crate::account::fetch_and_cache(&c);
        // The window rereads the cache, which is keyed by account, so a late
        // answer cannot show the wrong one. It may be closed by now.
        let settings = HWND(settings as *mut c_void);
        let _ = PostMessageW(Some(settings), WM_ACCOUNT_INFO, WPARAM(0), LPARAM(0));
    });
}

/// Sign in to the server in the Worker URL box, which may not be saved yet.
unsafe fn start_sign_in(hwnd: HWND, ctx: &Ctx) {
    let target = Config {
        worker_url: get_text(hwnd, ID_WORKER_URL),
        ..Default::default()
    };
    let url = Box::into_raw(Box::new(target.effective_worker_url().to_string()));
    let main = HWND(ctx.main_hwnd as *mut c_void);
    if PostMessageW(Some(main), ctx.sign_in_msg, WPARAM(url as usize), LPARAM(0)).is_err() {
        drop(Box::from_raw(url));
        return;
    }
    {
        let mut account = ctx.account.borrow_mut();
        account.status = "Finish signing in in your browser.";
        account.signing_in = true;
    }
    invalidate(hwnd);
}

/// Fill controls from the current config.
unsafe fn populate(hwnd: HWND, ctx: &Ctx) {
    let c = Config::load();
    set_text(hwnd, ID_WORKER_URL, c.effective_worker_url());
    // The token box stays empty so the saved token is never shown and Save keeps it.
    show_account(hwnd, ctx, &c);
    ctx.schedule.set(Schedule::from_config(&c));
    let projects = projects_enabled();
    ctx.projects_before.set(projects);
    let rail = rail_prefs();
    let theme = crate::db::open().and_then(|conn| Theme::load(&conn));
    let theme = theme.unwrap_or_default();
    ctx.switches.set(Switches {
        days: DAYS.map(|day| c.work_days.iter().any(|w| w.eq_ignore_ascii_case(day))),
        // The actual HKCU\...\Run registry entry and scheduled task, not config.
        autostart: crate::autostart::is_enabled(),
        keep_running: crate::keepalive::is_enabled(),
        projects,
        rail: !rail.hidden,
        rail_ring: rail.ring,
        rail_name: ShowName::ALL
            .iter()
            .position(|n| *n == rail.name)
            .unwrap_or(0),
        theme: Theme::ALL.iter().position(|t| *t == theme).unwrap_or(0),
    });
}

fn rail_prefs() -> RailPrefs {
    crate::db::open()
        .and_then(|conn| RailPrefs::load(&conn))
        .unwrap_or_default()
}

fn projects_enabled() -> bool {
    crate::db::open()
        .and_then(|conn| crate::projects::view(&conn))
        .is_ok_and(|view| view.enabled)
}

/// Read controls, write config.toml, tell the app to reload, then close.
unsafe fn save_and_close(hwnd: HWND, ctx: &Ctx) {
    let schedule = ctx.schedule.get();
    let switches = ctx.switches.get();

    let existing = Config::load();
    let token_field = get_text(hwnd, ID_TOKEN).trim().to_string();
    // Empty password field = keep existing DPAPI token (never re-displayed).
    let bearer_token = if token_field.is_empty() {
        existing.bearer_token
    } else {
        token_field
    };
    let cfg = Config {
        worker_url: get_text(hwnd, ID_WORKER_URL).trim().to_string(),
        bearer_token,
        idle_timeout_secs: schedule.idle_secs,
        target_hours: schedule.goal_hours,
        work_start: schedule.time_text(0),
        work_end: schedule.time_text(1),
        work_days: switches.work_days(),
    };

    // Apply the "start at login" choice (registry, not config.toml).
    if switches.autostart != crate::autostart::is_enabled() {
        let r = if switches.autostart {
            crate::autostart::enable()
        } else {
            crate::autostart::disable()
        };
        if let Err(e) = r {
            crate::logln!("autostart update error: {e}");
        }
    }

    // Apply the "keep running" choice (scheduled task).
    if switches.keep_running != crate::keepalive::is_enabled() {
        let r = if switches.keep_running {
            crate::keepalive::enable()
        } else {
            crate::keepalive::disable()
        };
        if let Err(e) = r {
            crate::logln!("keepalive update error: {e}");
        }
    }

    if switches.projects != ctx.projects_before.get() {
        let saved = crate::db::open()
            .and_then(|conn| crate::projects::set_enabled(&conn, switches.projects));
        if let Err(e) = saved {
            crate::logln!("projects update error: {e}");
        }
    }

    let rail = RailPrefs {
        hidden: !switches.rail,
        ring: switches.rail_ring,
        name: ShowName::ALL[switches.rail_name],
    };
    if let Err(e) = crate::db::open().and_then(|conn| rail.save(&conn)) {
        crate::logln!("rail update error: {e}");
    }
    let theme = Theme::ALL[switches.theme];
    if let Err(e) = crate::db::open().and_then(|conn| theme.save(&conn)) {
        crate::logln!("theme update error: {e}");
    }

    match cfg.save() {
        Ok(()) => {
            crate::logln!("settings saved");
            let main = HWND(ctx.main_hwnd as *mut c_void);
            let _ = PostMessageW(Some(main), ctx.saved_msg, WPARAM(0), LPARAM(0));
        }
        Err(e) => crate::logln!("settings save error: {e}"),
    }
    let _ = DestroyWindow(hwnd);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Advanced settings closed and open.
    const VIEWS: [bool; 2] = [false, true];

    fn unscrolled(layout: &Layout) -> Viewport {
        Viewport {
            client_h: layout.height(),
            scroll: 0,
        }
    }

    fn find(layout: &Layout, hit: Hit) -> Option<&Item> {
        layout.items.iter().find(|item| item.hit == hit)
    }

    fn centre(r: RECT) -> POINT {
        POINT {
            x: (r.left + r.right) / 2,
            y: (r.top + r.bottom) / 2,
        }
    }

    fn overlaps(a: RECT, b: RECT) -> bool {
        a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
    }

    const IDLE: Hit = Hit::Stepper(Amount::IdleTimeout);
    const GOAL: Hit = Hit::Stepper(Amount::DailyGoal);

    #[test]
    fn parses_times() {
        for (text, minutes) in [
            ("9:00", 540),
            ("09:00", 540),
            (" 17 : 30 ", 1050),
            ("0:00", 0),
            ("23:59", 1439),
        ] {
            assert_eq!(parse_hhmm(text), Some(minutes), "{text}");
        }
        for text in [
            "", "9", "0900", "24:00", "12:60", "9:5", "123:00", ":30", "9:", "+9:00", "9am:00",
            "09:00:00", "-1:00", "٩:00",
        ] {
            assert_eq!(parse_hhmm(text), None, "{text}");
        }
    }

    #[test]
    fn schedule_round_trips_the_config() {
        let schedule = |config: Config| Schedule::from_config(&config);
        let saved = schedule(Config {
            idle_timeout_secs: 90,
            target_hours: 7.25,
            work_start: "8:30".into(),
            work_end: "soon".into(),
            ..Default::default()
        });
        assert_eq!(saved.idle_secs, 90);
        assert_eq!(saved.goal_hours, 7.25);
        assert_eq!(saved.time_text(0), "08:30");
        assert_eq!(saved.time_text(1), "");
        for hours in [f64::NAN, f64::INFINITY, -2.0] {
            let c = Config {
                target_hours: hours,
                ..Default::default()
            };
            assert_eq!(schedule(c).goal_hours, 0.0);
        }
    }

    #[test]
    fn schedule_values_are_labelled() {
        let mut schedule = Schedule {
            idle_secs: 15 * 60,
            goal_hours: 7.5,
            times: [Some(600), None],
        };
        let text = |schedule: &Schedule, hit| schedule.label(hit, false).0;
        assert_eq!(text(&schedule, IDLE), "15 min");
        assert_eq!(text(&schedule, GOAL), "7.5 h");
        assert_eq!(schedule.label(Hit::Time(0), false), ("10:00".into(), false));
        let morning = schedule.label(Hit::Time(0), true);
        assert_eq!(morning, ("10:00 AM".into(), false));
        assert_eq!(schedule.label(Hit::Time(1), false), ("Off".into(), true));

        schedule.goal_hours = 8.0;
        assert_eq!(text(&schedule, GOAL), "8 h");
        schedule.goal_hours = 22.0 / 3.0;
        assert_eq!(text(&schedule, GOAL), "7.33 h");
        // Under a minute is still on.
        schedule.idle_secs = 30;
        assert_eq!(text(&schedule, IDLE), "1 min");

        for hit in [IDLE, GOAL, Hit::Time(0)] {
            schedule.turn_off(hit);
        }
        assert_eq!(schedule, Schedule::default());
        assert_eq!(schedule.label(IDLE, false), ("Off".into(), true));
        assert_eq!(schedule.label(GOAL, false), ("Hidden".into(), true));
    }

    #[test]
    fn idle_timeout_steps_by_five_minutes() {
        let step = |minutes: u64, up| {
            let mut schedule = Schedule {
                idle_secs: minutes * 60,
                ..Default::default()
            };
            let changed = schedule.step(IDLE, up);
            assert_eq!(changed, schedule.idle_secs != minutes * 60);
            schedule.idle_secs / 60
        };
        assert_eq!((step(15, true), step(15, false)), (20, 10));
        assert_eq!((step(12, true), step(12, false)), (15, 10));
        assert_eq!((step(0, true), step(0, false)), (5, 0));
        assert_eq!((step(240, true), step(240, false)), (240, 235));
        // A larger value from the config file only comes down.
        assert_eq!((step(600, true), step(600, false)), (600, 240));
    }

    #[test]
    fn daily_goal_steps_by_half_an_hour() {
        let step = |hours, up| {
            let mut schedule = Schedule {
                goal_hours: hours,
                ..Default::default()
            };
            schedule.step(GOAL, up);
            schedule.goal_hours
        };
        assert_eq!((step(8.0, true), step(8.0, false)), (8.5, 7.5));
        assert_eq!((step(7.25, true), step(7.25, false)), (7.5, 7.0));
        assert_eq!((step(0.0, true), step(0.0, false)), (0.5, 0.0));
        assert_eq!((step(24.0, true), step(24.0, false)), (24.0, 23.5));
        assert_eq!((step(30.0, true), step(30.0, false)), (30.0, 24.0));
    }

    #[test]
    fn times_step_by_a_quarter_hour_round_the_clock() {
        let step = |time, up| {
            let mut schedule = Schedule {
                times: [None, time],
                ..Default::default()
            };
            assert!(schedule.step(Hit::Time(1), up));
            assert_eq!(schedule.times[0], None);
            schedule.time_text(1)
        };
        assert_eq!(step(Some(1080), true), "18:15");
        assert_eq!(step(Some(1087), false), "18:00");
        assert_eq!(step(Some(23 * 60 + 50), true), "00:00");
        assert_eq!(step(Some(0), false), "23:45");
        assert_eq!(step(None, true), "17:00");
    }

    #[test]
    fn stepper_buttons_are_hit_inside_the_field() {
        for dpi in [96, 120, 144, 192] {
            let layout = Layout::compute(false, dpi);
            let vp = unscrolled(&layout);
            for amount in [Amount::IdleTimeout, Amount::DailyGoal] {
                let item = find(&layout, Hit::Stepper(amount)).unwrap();
                let frame = layout.client_rect(item, vp);
                let [minus, plus] = step_buttons(frame, dpi);
                assert_eq!(plus.right, frame.right);
                assert_eq!(minus.right, plus.left);
                assert_eq!(
                    layout.hit(centre(minus), vp),
                    Some(Hit::Step(amount, false))
                );
                assert_eq!(layout.hit(centre(plus), vp), Some(Hit::Step(amount, true)));
            }
        }
    }

    #[test]
    fn heights_follow_the_view() {
        let height = |advanced| Layout::compute(advanced, 96).height();
        assert!(height(false) + 100 < height(true));
        // A 1080p screen at 100% shows everything without scrolling.
        assert!(height(true) <= 1050, "{}", height(true));
    }

    #[test]
    fn heights_scale_with_dpi() {
        for advanced in VIEWS {
            let base = Layout::compute(advanced, 96).height();
            for dpi in [120, 144, 192] {
                let scaled = Layout::compute(advanced, dpi).height();
                assert!(
                    (scaled - base * dpi / 96).abs() <= 2,
                    "advanced {advanced} at {dpi}"
                );
            }
        }
    }

    #[test]
    fn content_ends_just_below_its_last_card() {
        for advanced in VIEWS {
            let layout = Layout::compute(advanced, 96);
            let last_card = layout.cards.iter().map(|r| r.bottom).max().unwrap();
            let last_item = layout
                .items
                .iter()
                .filter(|item| item.zone == Zone::Content)
                .map(|item| item.rect.bottom)
                .max()
                .unwrap();
            let gap = layout.content - last_card.max(last_item);
            assert!((0..=16).contains(&gap), "advanced {advanced}: {gap}");
        }
    }

    #[test]
    fn items_stay_in_the_window_and_never_overlap() {
        for advanced in VIEWS {
            for dpi in [96, 120, 144, 192] {
                let layout = Layout::compute(advanced, dpi);
                let vp = unscrolled(&layout);
                let rects: Vec<RECT> = layout
                    .items
                    .iter()
                    .map(|item| layout.client_rect(item, vp))
                    .collect();
                for (i, a) in rects.iter().enumerate() {
                    assert!(a.left >= 0 && a.right <= layout.width);
                    assert!(a.top >= 0 && a.bottom <= layout.height());
                    for (j, b) in rects.iter().enumerate().skip(i + 1) {
                        let pair = (layout.items[i].hit, layout.items[j].hit);
                        assert!(!overlaps(*a, *b), "advanced {advanced} at {dpi}: {pair:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn every_item_is_hit_at_its_centre() {
        for advanced in VIEWS {
            let layout = Layout::compute(advanced, 144);
            let vp = unscrolled(&layout);
            for item in &layout.items {
                let pt = centre(layout.client_rect(item, vp));
                assert_eq!(layout.hit(pt, vp), Some(item.hit));
            }
            assert_eq!(layout.hit(POINT { x: 1, y: 1 }, vp), None);
        }
    }

    #[test]
    fn advanced_controls_only_show_when_open() {
        let closed = Layout::compute(false, 96);
        for hit in [IDLE, GOAL, Hit::Time(0), Hit::Time(1)] {
            assert!(find(&closed, hit).is_some());
        }
        for id in [ID_WORKER_URL, ID_TOKEN] {
            assert!(find(&closed, Hit::Child(id)).is_none());
        }
        let open = Layout::compute(true, 96);
        for id in CHILDREN {
            assert!(find(&open, Hit::Child(*id)).is_some());
        }
    }

    #[test]
    fn a_short_window_scrolls_under_pinned_header_and_footer() {
        let layout = Layout::compute(true, 96);
        let client_h = 500;
        let max = layout.max_scroll(client_h);
        assert_eq!(max, layout.height() - client_h);
        let at = |scroll| Viewport { client_h, scroll };

        // The token field starts out of reach, and scrolling to the end shows it.
        let token = find(&layout, Hit::Child(ID_TOKEN)).unwrap();
        let (_, bottom) = layout.content_band(at(0));
        assert!(layout.client_rect(token, at(0)).top > bottom);
        let pt = centre(layout.client_rect(token, at(max)));
        assert_eq!(layout.hit(pt, at(max)), Some(Hit::Child(ID_TOKEN)));

        // Save never moves, and content behind it cannot be clicked.
        let save = find(&layout, Hit::Save).unwrap();
        for scroll in [0, max / 2, max] {
            let vp = at(scroll);
            let pt = centre(layout.client_rect(save, vp));
            assert_eq!(layout.hit(pt, vp), Some(Hit::Save));
        }

        let reveal = layout.scroll_to_reveal(token, at(0), 12);
        assert!((1..=max).contains(&reveal));
        assert!(layout.client_rect(token, at(reveal)).bottom <= bottom);
        assert_eq!(layout.scroll_to_reveal(token, at(max), 12), max);
        let first = find(&layout, Hit::SignIn).unwrap();
        assert_eq!(layout.scroll_to_reveal(first, at(max), 12), 0);
        assert_eq!(layout.scroll_to_reveal(save, at(5), 12), 5);
    }

    #[test]
    fn scroll_thumb_spans_the_track() {
        let layout = Layout::compute(true, 96);
        assert!(layout.scroll_thumb(unscrolled(&layout)).is_none());

        let client_h = 500;
        let max = layout.max_scroll(client_h);
        let at = |scroll| Viewport { client_h, scroll };
        let (top, bottom) = layout.content_band(at(0));
        let first = layout.scroll_thumb(at(0)).unwrap();
        let last = layout.scroll_thumb(at(max)).unwrap();
        assert_eq!(first.top, top);
        assert_eq!(last.bottom, bottom);
        assert_eq!(layout.hit(centre(last), at(max)), Some(Hit::Scrollbar));
        assert_eq!(layout.drag_distance(last.top - first.top, at(0)), max);
    }

    #[test]
    fn windows_are_kept_inside_the_work_area() {
        let work = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        let fit = |pos, size| {
            let r = fit_window(work, pos, size);
            (r.left, r.top, r.right - r.left, r.bottom - r.top)
        };
        assert_eq!(fit((-1200, 200), (520, 600)), (-1200, 200, 520, 600));
        // Growing near the bottom moves the window up.
        assert_eq!(fit((-1200, 700), (520, 600)), (-1200, 440, 520, 600));
        assert_eq!(fit((-1200, 200), (520, 1500)), (-1200, 0, 520, 1040));
        assert_eq!(fit((-100, -50), (520, 600)), (-520, 0, 520, 600));
    }

    #[test]
    fn switches_toggle_independently() {
        let mut switches = Switches::default();
        for hit in [
            Hit::Autostart,
            Hit::KeepRunning,
            Hit::Projects,
            Hit::Rail,
            Hit::RailRing,
            Hit::Day(6),
        ] {
            let before = switches;
            assert_eq!(switches.get(hit), Some(false));
            assert!(switches.toggle(hit));
            assert_eq!(switches.get(hit), Some(true));
            assert!(switches.toggle(hit));
            assert_eq!(switches, before);
        }
        for hit in [Hit::Save, Hit::Day(7), Hit::Child(ID_TOKEN)] {
            assert!(!switches.toggle(hit));
            assert_eq!(switches.get(hit), None);
        }
        assert_eq!(switches, Switches::default());

        switches.toggle(Hit::Day(4));
        switches.toggle(Hit::Day(0));
        assert_eq!(switches.work_days(), ["Mon", "Fri"]);

        // The name choices exclude each other.
        switches.toggle(Hit::RailName(2));
        switches.toggle(Hit::RailName(2));
        let chosen = [0, 1, 2].map(|i| switches.get(Hit::RailName(i)));
        assert_eq!(chosen, [Some(false), Some(false), Some(true)]);
    }

    #[test]
    fn every_painted_switch_is_backed_by_state() {
        for advanced in VIEWS {
            for item in Layout::compute(advanced, 96).items {
                let is_switch = matches!(item.kind, Kind::Switch(_) | Kind::Day);
                let state = Switches::default().get(item.hit);
                assert_eq!(state.is_some(), is_switch, "{:?}", item.hit);
            }
        }
    }

    #[test]
    fn account_never_exposes_the_whole_token() {
        let token = "clk_0123456789abcdef";
        let account = Account::from_config(&Config {
            bearer_token: token.into(),
            ..Default::default()
        });
        assert!(account.connected);
        assert!(account.token_hint.contains("clk_01234567…"));
        assert!(!account.token_hint.contains("clk_012345678"));
        assert!(!Account::from_config(&Config::default()).connected);
    }
}

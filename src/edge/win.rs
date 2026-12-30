//! Popups at the right edge of the screen: the open question, the idle countdown
//! and short status messages.
//!
//! One small window that never takes focus, so it cannot interrupt typing or
//! block the message loop. It stays out of screen shares and recordings, and
//! hides while something runs full screen. Clicks are posted to the main window
//! as (prompt id, answer).
//!
//! [`Board`] decides what to show and knows nothing about windows. One card is
//! up at a time, in this order: the after-hours question, the idle countdown, the
//! away-time question, a status message, then the `?` tab of a question that was
//! tucked away, then the Projects rail (see [`rail`]). The rail stays for good,
//! and its text box is the one thing here that takes the keyboard, when asked.
//!
//! All coordinates are physical pixels (see [`DpiScope`]).

#[path = "paint.rs"]
pub(super) mod paint;
use super::*;
use crate::projects::{Today, View};
use crate::ui::gdi::{
    contains, create_font, create_grey_font, delete_fonts, inflate, line_height, scale, text_width,
    wrapped_text_height, Canvas, MemoryDc,
};
use crate::ui::hand::Hands;
use crate::ui::pointer::{client_cursor_pos, cursor_pos, point_from, track_leave, Pointer};
use crate::ui::theme::{blend, colorref, is_dark_theme, Palette, AMBER, INK};
use crate::ui::window::{
    animations_enabled, ease, invalidate, monitor_dpi, progress, set_dwm_attribute, work_area,
    DpiScope,
};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmFlush, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, GetDC, MonitorFromPoint, ReleaseDC,
    SetBkColor, SetTextColor, UpdateWindow, DT_CENTER, DT_VCENTER, HBRUSH, HDC, HFONT, HGDIOBJ,
    HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{EM_LIMITTEXT, EM_SETCUEBANNER, EM_SETSEL, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, RegisterHotKey, ReleaseCapture, SetCapture, SetFocus, UnregisterHotKey,
    MOD_NOREPEAT, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_NOT_PRESENT, QUNS_PRESENTATION_MODE,
    QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("ClockedEdgeWindow");
const TIMER_TICK: usize = 1;
/// One shot: open the rail under the pointer, or close it once left.
const TIMER_RAIL: usize = 3;
/// A button of the start time is held down.
const TIMER_STEP: usize = 4;
/// The screen was refreshed: time for the next step of an animation.
const WM_FRAME: u32 = WM_APP + 1;
const HOTKEY_ESCAPE: i32 = 1;

// Logical (96 DPI) metrics.
const WIDTH: i32 = 360;
const PAD: i32 = 16;
const EDGE_MARGIN: i32 = 12;
const LOGO: i32 = 18;
const CORNER_BUTTON: i32 = 24;
const BUTTON_H: i32 = 34;
const BUTTON_GAP: i32 = 8;
const TAB_W: i32 = 32;
const TAB_H: i32 = 52;
// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

pub(super) struct Fonts {
    title: HFONT,
    body: HFONT,
    button: HFONT,
    tab: HFONT,
    small: HFONT,
    /// The rail's times.
    ring: HFONT,
    /// The hours inside two rings.
    ring_small: HFONT,
    /// The closed rail's name, drawn turned.
    upright: HFONT,
}

impl Fonts {
    pub(super) fn new(dpi: i32) -> Self {
        Self {
            title: create_font("Segoe UI Semibold", 15, 600, dpi),
            body: create_font("Segoe UI", 13, 400, dpi),
            button: create_font("Segoe UI Semibold", 13, 600, dpi),
            tab: create_font("Segoe UI", 20, 700, dpi),
            small: create_font("Segoe UI", 12, 400, dpi),
            ring: create_font("Segoe UI Semibold", 12, 600, dpi),
            ring_small: create_font("Segoe UI Semibold", 11, 600, dpi),
            upright: create_grey_font("Segoe UI", 12, 400, dpi),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        delete_fonts(&[
            self.title,
            self.body,
            self.button,
            self.tab,
            self.small,
            self.ring,
            self.ring_small,
            self.upright,
        ]);
    }
}

#[derive(Debug, Default)]
pub(super) struct Layout {
    pub(super) width: i32,
    pub(super) height: i32,
    logo: RECT,
    title: RECT,
    body: RECT,
    pub(super) targets: Vec<(Hit, RECT)>,
}

impl Layout {
    fn compute(card: Card, content: &Content, fonts: &Fonts, dpi: i32) -> Self {
        let px = |v: i32| scale(v, dpi);
        if let Card::Tab(_) = card {
            let (width, height) = (px(TAB_W), px(TAB_H));
            let all = RECT {
                right: width,
                bottom: height,
                ..Default::default()
            };
            return Self {
                width,
                height,
                targets: vec![(Hit::Tab, all)],
                ..Default::default()
            };
        }
        if let Some(content) = &content.rail {
            return paint::layout(content, fonts, dpi);
        }
        let Some(dc) = MemoryDc::new() else {
            return Self::default();
        };
        let width = px(WIDTH);
        let (left, right) = (px(PAD), width - px(PAD));
        let mut targets = Vec::new();

        let logo = RECT {
            left,
            top: px(PAD) + px(1),
            right: left + px(LOGO),
            bottom: px(PAD) + px(1) + px(LOGO),
        };
        let mut title_right = right;
        if let Some(corner) = content.corner {
            let rect = RECT {
                left: width - px(10) - px(CORNER_BUTTON),
                top: px(12),
                right: width - px(10),
                bottom: px(12) + px(CORNER_BUTTON),
            };
            title_right = rect.left - px(6);
            targets.push((Hit::Corner(corner), rect));
        }
        let title_left = logo.right + px(10);
        let title_h =
            wrapped_text_height(*dc, fonts.title, &content.title, title_right - title_left);
        let title = RECT {
            left: title_left,
            top: px(PAD),
            right: title_right,
            bottom: px(PAD) + title_h,
        };
        let mut y = title.bottom.max(logo.bottom);

        let mut body = RECT::default();
        if !content.body.is_empty() {
            y += px(6);
            let height = wrapped_text_height(*dc, fonts.body, &content.body, right - left);
            body = RECT {
                left,
                top: y,
                right,
                bottom: y + height,
            };
            y = body.bottom;
        }

        if !content.options.is_empty() {
            y += px(14);
            let widths: Vec<i32> = content
                .options
                .iter()
                .map(|(_, label)| text_width(*dc, fonts.button, label) + px(14))
                .collect();
            let (height, gap) = (px(BUTTON_H), px(BUTTON_GAP));
            let rects = place_buttons(&widths, (left, right), y, height, gap);
            y = rects.last().map_or(y, |rect| rect.bottom);
            let answers = content.options.iter().map(|(answer, _)| *answer);
            targets.extend(answers.map(Hit::Answer).zip(rects));
        }

        Self {
            width,
            height: y + px(PAD),
            logo,
            title,
            body,
            targets,
        }
    }

    pub(super) fn hit(&self, pt: POINT) -> Option<Hit> {
        self.targets
            .iter()
            .find(|(_, rect)| contains(*rect, pt))
            .map(|(hit, _)| *hit)
    }
}

/// Side by side when the labels fit, sharing the spare width; stacked otherwise.
fn place_buttons(
    widths: &[i32],
    (left, right): (i32, i32),
    top: i32,
    height: i32,
    gap: i32,
) -> Vec<RECT> {
    let count = widths.len() as i32;
    let spare = right - left - gap * (count - 1) - widths.iter().sum::<i32>();
    if spare < 0 {
        return (0..count)
            .map(|i| top + i * (height + gap))
            .map(|top| RECT {
                left,
                top,
                right,
                bottom: top + height,
            })
            .collect();
    }
    let mut x = left;
    widths
        .iter()
        .enumerate()
        .map(|(i, width)| {
            let end = if i + 1 == widths.len() {
                right
            } else {
                x + width + spare / count
            };
            let rect = RECT {
                left: x,
                top,
                right: end,
                bottom: top + height,
            };
            x = end + gap;
            rect
        })
        .collect()
}

/// Where the window goes with a fraction `shown` of its slide done. It uncovers
/// from the edge and is never wider than the space it has, so it does not spill
/// onto a monitor to the right.
fn slide_rect(work: RECT, size: (i32, i32), margin: i32, shown: f32) -> RECT {
    let (w, h) = size;
    let distance = ((w + margin) as f32 * shown).round() as i32;
    let left = (work.right - distance).max(work.left);
    let top = work.top + (work.bottom - work.top - h).max(0) / 2;
    RECT {
        left,
        top,
        right: work.right.min(left + w).max(left + 1),
        bottom: top + h,
    }
}

// ---------------------------------------------------------------------------
// Window state
// ---------------------------------------------------------------------------

/// How the look before a change of size gives way to the one after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fade {
    /// The old one goes, then the new one comes.
    Through,
    /// The new one appears on top of the old.
    Cross,
    None,
}

/// What of the pointer a look depends on.
type LookKey = (Option<Hit>, Option<Hit>);

/// The rail on its way from one size to another.
struct Morph {
    from: RECT,
    /// What was on screen when it began.
    old: Canvas,
    /// The look it is heading for, with the hover and press it was painted for.
    new: Option<(LookKey, Canvas)>,
    fade: Fade,
    closing: bool,
    /// Set once the first frame is up, so that a slow one costs no motion.
    begun: bool,
    start: Instant,
    length: Duration,
}

impl Morph {
    /// Linear progress in 0..=1.
    fn time(&self) -> f32 {
        (self.start.elapsed().as_secs_f32() / self.length.as_secs_f32()).min(1.0)
    }

    fn rect(&self, to: RECT) -> RECT {
        let t = self.time();
        let eased = if self.closing {
            ease(t, 0.4, 0.7)
        } else {
            ease(t, 0.35, 0.15)
        };
        let between = |a: i32, b: i32| a + ((b - a) as f32 * eased).round() as i32;
        RECT {
            left: between(self.from.left, to.left),
            top: between(self.from.top, to.top),
            right: to.right,
            bottom: between(self.from.bottom, to.bottom),
        }
    }

    /// How visible the old and the new look are.
    fn alphas(&self) -> (f32, f32) {
        let t = self.time();
        let part = |from: f32, to: f32| ((t - from) / (to - from)).clamp(0.0, 1.0);
        match self.fade {
            Fade::Through if self.closing => (1.0 - part(0.0, 0.5), part(0.4, 1.0)),
            Fade::Through => (1.0 - part(0.0, 0.3), part(0.25, 0.85)),
            Fade::Cross => (1.0, part(0.0, 0.8)),
            Fade::None => (0.0, 1.0),
        }
    }

    /// Too early to aim at anything in the new look.
    fn unsettled(&self) -> bool {
        self.fade == Fade::Through && self.time() < 0.85
    }
}

/// The card on screen, or hidden behind something full screen.
struct Shown {
    card: Card,
    content: Content,
    layout: Layout,
    fonts: Fonts,
    colors: Palette,
    work: RECT,
    dpi: i32,
    /// Top edge; centred when `None`.
    top: Option<i32>,
    /// Where the window was last put.
    placed: Option<RECT>,
    since: Instant,
    slide: bool,
    morph: Option<Morph>,
    visible: bool,
    /// Where the pointer was at first: a card appearing under it is not a hover.
    cursor_at_start: POINT,
}

impl Shown {
    fn px(&self, logical: i32) -> i32 {
        scale(logical, self.dpi)
    }

    fn moving(&self) -> bool {
        self.morph.is_some() || self.slide && self.since.elapsed() < SLIDE_TIME
    }

    /// What is at `pt`, in client coordinates.
    fn hit(&self, pt: POINT) -> Option<Hit> {
        let mut pt = pt;
        if let Some(morph) = &self.morph {
            if morph.unsettled() {
                return None;
            }
            // Its look is drawn from the right edge while the width changes.
            let width = self.placed.map_or(0, |r| r.right - r.left);
            pt.x += self.layout.width - width;
        }
        self.layout.hit(pt)
    }

    /// Where the window belongs now.
    fn rect(&self) -> RECT {
        let target = self.target();
        match &self.morph {
            Some(morph) => morph.rect(target),
            None => target,
        }
    }

    /// Switch to a new look, on the way there if `animate`.
    fn change(
        &mut self,
        content: Content,
        pointer: &Pointer<Hit>,
        native_border: bool,
        animate: bool,
    ) {
        let layout = Layout::compute(self.card, &content, &self.fonts, self.dpi);
        let resized = (layout.width, layout.height) != (self.layout.width, self.layout.height);
        if resized {
            let kinds = self.content.rail.as_ref().zip(content.rail.as_ref());
            let from = self.placed.filter(|_| animate);
            self.morph = match (kinds, from) {
                (Some((old, new)), Some(from)) => {
                    let (fade, length) = match (old.same_kind(new), new.is_open()) {
                        (true, true) => (Fade::None, RESIZE_TIME),
                        (true, false) => (Fade::Cross, RESIZE_TIME),
                        (false, true) => (Fade::Through, OPEN_TIME),
                        (false, false) => (Fade::Through, CLOSE_TIME),
                    };
                    // Turning back halfway takes half as long.
                    let left = (from.right - from.left - layout.width).abs() as f32;
                    let whole = (self.layout.width - layout.width).abs() as f32;
                    let share = if whole > 0.0 {
                        (left / whole).clamp(0.4, 1.0)
                    } else {
                        1.0
                    };
                    self.frame(pointer, native_border).map(|old| Morph {
                        from,
                        old,
                        new: None,
                        fade,
                        closing: !new.is_open() && fade == Fade::Through,
                        begun: false,
                        start: Instant::now(),
                        length: length.mul_f32(share),
                    })
                }
                _ => None,
            };
            self.slide = false;
        }
        self.layout = layout;
        self.content = content;
        // Painted for the content before.
        if let Some(morph) = &mut self.morph {
            morph.new = None;
        }
    }

    fn look(&self, pointer: &Pointer<Hit>, native_border: bool) -> Option<Canvas> {
        let mut look = Canvas::new(self.layout.width, self.layout.height)?;
        paint(self, pointer, native_border, &mut look);
        Some(look)
    }

    /// The window's picture as of now.
    fn frame(&mut self, pointer: &Pointer<Hit>, native_border: bool) -> Option<Canvas> {
        let placed = self.placed?;
        let Some(morph) = &mut self.morph else {
            return self.look(pointer, native_border);
        };
        let (old, new) = morph.alphas();
        let (width, height) = (placed.right - placed.left, placed.bottom - placed.top);
        let mut canvas = Canvas::new(width, height)?;
        canvas.clear(self.colors.card);
        canvas.overlay(&mut morph.old, old);
        if new > 0.0 {
            let key = (pointer.hover, pointer.pressed);
            if morph
                .new
                .as_ref()
                .is_none_or(|(painted, _)| *painted != key)
            {
                let look = self.look(pointer, native_border)?;
                self.morph.as_mut()?.new = Some((key, look));
            }
            let (_, look) = self.morph.as_mut()?.new.as_mut()?;
            canvas.overlay(look, new);
        }
        if !native_border {
            square_border(&mut canvas, width, height, self.colors.border);
        }
        Some(canvas)
    }

    fn target(&self) -> RECT {
        let shown = if self.slide {
            progress(self.since, SLIDE_TIME)
        } else {
            1.0
        };
        let margin = match self.card {
            Card::Tab(_) | Card::Rail => 0,
            _ => self.px(EDGE_MARGIN),
        };
        let size = (self.layout.width, self.layout.height);
        let rect = slide_rect(self.work, size, margin, shown);
        match self.top {
            Some(top) => RECT {
                top,
                bottom: top + self.layout.height,
                ..rect
            },
            None => rect,
        }
    }
}

struct Edge {
    hwnd: HWND,
    main_hwnd: HWND,
    answer_msg: u32,
    rail_msg: u32,
    /// Windows 11 draws the border and rounds the corners; Windows 10 does neither.
    native_border: bool,
    dark: bool,
    board: Board,
    shown: Option<Shown>,
    pointer: Pointer<Hit>,
    wheel: i32,
    escape_registered: bool,
    locked: bool,
    last_tick: Instant,
    /// The rail's text box, hidden unless it is being typed in.
    edit: HWND,
    edit_brush: HBRUSH,
    /// The window to give the keyboard back to.
    typed_from: Option<HWND>,
    drag: Option<Drag>,
    /// Made when the grip is first pointed at.
    hands: Option<Hands>,
}

/// The rail held by the mouse.
#[derive(Debug, Clone, Copy)]
struct Drag {
    from: POINT,
    /// Distance from the window's top to the pointer.
    grip: i32,
    moved: bool,
}

thread_local! {
    static EDGE: RefCell<Option<Edge>> = const { RefCell::new(None) };
}

/// Run `f` on the edge window's state, if it exists. `f` must not call anything
/// that sends window messages: those re-enter `wndproc`, which borrows the same
/// cell.
fn with_edge<R>(f: impl FnOnce(&mut Edge) -> R) -> Option<R> {
    EDGE.with(|cell| match cell.try_borrow_mut() {
        Ok(mut edge) => edge.as_mut().map(f),
        Err(_) => {
            crate::logln!("edge state re-entered");
            None
        }
    })
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Create the hidden window. Clicked answers arrive at `main_hwnd` as
/// `answer_msg`; read them with [`decode_answer`]. What is done on the rail
/// arrives as `rail_msg` with a `Box<RailAction>` in WPARAM. Returns false when
/// Windows refuses, and every other function here then does nothing.
pub fn create(main_hwnd: HWND, answer_msg: u32, rail_msg: u32) -> bool {
    let _dpi_scope = DpiScope::enter();
    let hwnd = match create_window() {
        Ok(hwnd) => hwnd,
        Err(e) => {
            crate::logln!("edge window error: {e}");
            return false;
        }
    };
    unsafe {
        // Windows 10 before 2004 lacks the first one and shows a black box instead.
        if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_err() {
            if let Err(e) = SetWindowDisplayAffinity(hwnd, WDA_MONITOR) {
                crate::logln!("edge capture protection unavailable: {e}");
            }
        }
    }
    set_dwm_attribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND);
    let dark = is_dark_theme();
    let colors = Palette::new(dark);
    let native_border = apply_chrome(hwnd, dark);
    let edit = create_edit(hwnd);
    EDGE.with(|cell| {
        cell.replace(Some(Edge {
            hwnd,
            main_hwnd,
            answer_msg,
            rail_msg,
            native_border,
            dark,
            board: Board::default(),
            shown: None,
            pointer: Pointer::default(),
            wheel: 0,
            escape_registered: false,
            locked: false,
            last_tick: Instant::now(),
            edit,
            edit_brush: unsafe { CreateSolidBrush(colorref(colors.hover)) },
            typed_from: None,
            drag: None,
            hands: None,
        }))
    });
    true
}

/// Tell Windows which colours the frame has. Returns whether it draws the border.
fn apply_chrome(hwnd: HWND, dark: bool) -> bool {
    set_dwm_attribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, dark as i32);
    let border = colorref(Palette::new(dark).border);
    set_dwm_attribute(hwnd, DWMWA_BORDER_COLOR, border)
}

/// Take over a change between light and dark.
pub fn refresh_theme() {
    let dark = is_dark_theme();
    let changed = with_edge(|e| {
        if std::mem::replace(&mut e.dark, dark) == dark {
            return None;
        }
        let colors = Palette::new(dark);
        if let Some(shown) = &mut e.shown {
            shown.colors = colors;
            // Its old look has the other colours.
            shown.morph = None;
        }
        let brush = unsafe { CreateSolidBrush(colorref(colors.hover)) };
        let old = std::mem::replace(&mut e.edit_brush, brush);
        Some((e.hwnd, e.edit, old))
    });
    let Some((hwnd, edit, old)) = changed.flatten() else {
        return;
    };
    unsafe {
        let _ = DeleteObject(HGDIOBJ(old.0));
    }
    apply_chrome(hwnd, dark);
    let _dpi_scope = DpiScope::enter();
    present();
    invalidate(hwnd);
    if !edit.is_invalid() {
        invalidate(edit);
    }
}

/// Show `prompt`, or take the current one down.
pub fn set_prompt(prompt: Option<Prompt>) {
    update(|board| board.set_prompt(prompt));
}

/// Count down to `deadline`, or stop.
pub fn set_idle_warning(deadline: Option<DateTime<Utc>>) {
    update(|board| board.idle_deadline = deadline);
}

/// Show a short message for a few seconds. It replaces an earlier one.
pub fn toast(title: &str, body: &str) {
    update(|board| board.set_toast(title, body, Instant::now()));
}

/// Show what the rail offers, or take it away with `None`.
pub fn set_projects(
    view: Option<View>,
    today: Today,
    goal: i64,
    tracking: bool,
    paused: bool,
    manual: bool,
) {
    let changed = with_edge(|e| {
        let rail = &mut e.board.rail;
        let changed = rail.view != view
            || (rail.tracking, rail.paused, rail.manual) != (tracking, paused, manual)
            || (&rail.today, rail.goal) != (&today, goal);
        rail.set_view(view);
        rail.today = today;
        rail.goal = goal;
        rail.tracking = tracking;
        rail.paused = paused;
        rail.manual = manual;
        changed
    });
    if changed == Some(true) {
        update(|_| {});
    }
}

/// Restore where the rail was left, whether it stays open, and how it looks.
pub fn restore_rail(anchor: Option<(i32, i32)>, pinned: bool, prefs: RailPrefs) {
    update(|board| {
        board.rail.anchor = anchor.map(|(x, y)| POINT { x, y });
        board.rail.pinned = pinned;
        if pinned {
            board.rail.expand();
        }
        board.rail.set_prefs(prefs);
    });
}

/// Change how the rail looks. While hidden, the shortcut still opens it.
pub fn set_rail_prefs(prefs: RailPrefs) {
    let _dpi_scope = DpiScope::enter();
    if prefs.hidden {
        stop_typing();
    }
    update(|board| board.rail.set_prefs(prefs));
}

/// Whether Ctrl+Alt+P works, so that the rail can say so.
pub fn set_rail_hotkey(works: bool) {
    update(|board| board.rail.hotkey = works);
}

/// Offer to undo what was just removed, or withdraw the offer.
pub fn show_strip(strip: Option<Strip>) {
    update(|board| board.rail.set_strip(strip));
}

/// Offer to correct when a switch began, or withdraw the offer.
pub fn set_start(start: Option<Start>) {
    update(|board| board.rail.set_start(start));
}

/// Ask "still on this project?" for a moment.
pub fn peek_project() {
    update(|board| board.rail.peek());
}

/// The shortcut: open the rail and type, or put it away again.
pub fn toggle_rail_input() {
    let _dpi_scope = DpiScope::enter();
    match with_edge(|e| e.board.rail.typing) {
        Some(true) => dismiss_input(),
        Some(false) => {
            // Asking for the rail also puts away a message in front of it.
            update(|board| {
                board.toast = None;
                if board.rail.prefs.hidden {
                    board.rail.expand();
                }
            });
            start_typing(false);
            // Behind a question or a full-screen app, a hidden rail stays hidden.
            update(|board| {
                if board.rail.prefs.hidden && !board.rail.typing {
                    board.rail.collapse();
                }
            });
        }
        None => {}
    }
}

pub fn destroy() {
    if let Some(hwnd) = with_edge(|e| e.hwnd) {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn encode_answer(id: u64, answer: PromptAnswer) -> (WPARAM, LPARAM) {
    let index = match answer {
        PromptAnswer::SinceAsked => 0,
        PromptAnswer::FromNow => 1,
        PromptAnswer::CountAway => 2,
        PromptAnswer::NotWorking => 3,
        PromptAnswer::Count => 4,
        PromptAnswer::LeaveOut => 5,
    };
    (WPARAM(id as usize), LPARAM(index))
}

/// The prompt id and answer carried by `answer_msg`.
pub fn decode_answer(wp: WPARAM, lp: LPARAM) -> Option<(u64, PromptAnswer)> {
    let answer = ANSWERS.get(usize::try_from(lp.0).ok()?)?;
    Some((wp.0 as u64, *answer))
}

const ANSWERS: [PromptAnswer; 6] = [
    PromptAnswer::SinceAsked,
    PromptAnswer::FromNow,
    PromptAnswer::CountAway,
    PromptAnswer::NotWorking,
    PromptAnswer::Count,
    PromptAnswer::LeaveOut,
];

// ---------------------------------------------------------------------------
// Presenting
// ---------------------------------------------------------------------------

fn update(change: impl FnOnce(&mut Board)) {
    let _dpi_scope = DpiScope::enter();
    with_edge(|e| change(&mut e.board));
    present();
}

/// Someone is presenting, playing or watching full screen, or is not at the
/// desktop at all.
fn hidden_by_system() -> bool {
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|state| {
        [
            QUNS_NOT_PRESENT,
            QUNS_BUSY,
            QUNS_RUNNING_D3D_FULL_SCREEN,
            QUNS_PRESENTATION_MODE,
        ]
        .contains(&state)
    })
}

pub fn set_locked(locked: bool) {
    with_edge(|e| e.locked = locked);
    update(|_| {});
}

/// Full-screen transitions can happen without any change to the projects.
pub fn check_visibility() {
    let visible = with_edge(|e| {
        (!e.locked && e.board.current().is_some())
            .then(|| e.shown.as_ref().is_some_and(|s| s.visible))
    });
    if visible
        .flatten()
        .is_some_and(|visible| visible == hidden_by_system())
    {
        update(|_| {});
    }
}

fn needs_tick(board: &Board, hidden: bool) -> bool {
    !hidden
        && (board.toast.is_some()
            || match board.current() {
                Some(Card::IdleWarning) => true,
                Some(Card::Rail) => board.rail.needs_seconds(),
                _ => false,
            })
}

fn tick_period(board: &Board, locked: bool, system_hidden: bool) -> Option<u32> {
    if locked || (board.current().is_none() && board.toast.is_none()) {
        None
    } else if system_hidden {
        Some(3000)
    } else {
        Some(1000)
    }
}

/// Window calls decided on while the state was borrowed, made after it is not.
enum Change {
    Hide,
    /// Move to `rect`, showing the window if it is hidden.
    Place {
        /// `None` when it is already there.
        rect: Option<RECT>,
        moving: bool,
        repaint: bool,
    },
}

/// Bring the window in line with the board.
fn present() {
    let system_hidden = hidden_by_system();
    let cursor = cursor_pos();
    let monitor = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
    let place = place_on(monitor);
    let anchor = with_edge(|e| e.board.rail.anchor).flatten();
    let rail_place = place_on(rail_monitor(anchor));
    let animate = animations_enabled();

    let planned = with_edge(|e| {
        let hidden = e.locked || system_hidden;
        if !hidden && !e.shown.as_ref().is_some_and(|s| s.visible) {
            // A queued message may have expired while the timer was parked.
            e.board.age_toast(Instant::now(), Duration::ZERO, None);
        }
        if !e.board.rail.open {
            e.wheel = 0;
        }
        let period = tick_period(&e.board, e.locked, system_hidden);
        let card = e.board.current();
        if card.is_none() || hidden {
            if let Some(shown) = &mut e.shown {
                shown.visible = false;
            }
            if card.is_none() {
                e.shown = None;
            }
            if let Some(shown) = &mut e.shown {
                shown.morph = None;
            }
            e.pointer = Pointer::default();
            e.drag = None;
            return Some((e.hwnd, period, Change::Hide));
        }
        let card = card?;
        let content = e.board.content(card);
        let mut repaint = true;
        match &mut e.shown {
            Some(shown) if shown.card == card && shown.visible => {
                repaint = shown.content != content;
                if repaint {
                    let rows_moved = match (&shown.content.rail, &content.rail) {
                        (Some(old), Some(new)) => !old.same_rows(new),
                        _ => false,
                    };
                    if rows_moved {
                        e.pointer.retain(|_| false);
                    }
                    // The text box cannot follow a moving picture, and what the
                    // hand holds must not move by itself.
                    let animate = animate && !e.board.rail.typing && e.drag.is_none();
                    shown.change(content, &e.pointer, e.native_border, animate);
                }
            }
            shown => {
                let (work, dpi) = if card == Card::Rail {
                    rail_place?
                } else {
                    place?
                };
                let fonts = Fonts::new(dpi);
                let layout = Layout::compute(card, &content, &fonts, dpi);
                *shown = Some(Shown {
                    card,
                    content,
                    layout,
                    fonts,
                    colors: Palette::new(e.dark),
                    work,
                    dpi,
                    top: None,
                    placed: None,
                    since: Instant::now(),
                    slide: animate,
                    morph: None,
                    visible: true,
                    cursor_at_start: cursor,
                });
                e.pointer = Pointer::default();
            }
        }
        let shown = e.shown.as_mut()?;
        if card == Card::Rail {
            let rail = &mut e.board.rail;
            shown.top = Some(rail.place(shown.work, shown.layout.height, shown.dpi));
        }
        if shown.morph.as_ref().is_some_and(|m| m.time() >= 1.0) {
            shown.morph = None;
            repaint = true;
        }
        let rect = shown.rect();
        // The rail stays up for good, so it must not keep climbing over menus.
        let settled = card == Card::Rail && shown.placed == Some(rect);
        shown.placed = Some(rect);
        let change = Change::Place {
            rect: (!settled).then_some(rect),
            moving: shown.moving(),
            repaint,
        };
        Some((e.hwnd, period, change))
    });
    let Some((hwnd, period, change)) = planned.flatten() else {
        return;
    };
    sync_escape_key();
    unsafe {
        if let Some(ms) = period {
            SetTimer(Some(hwnd), TIMER_TICK, ms, None);
        } else {
            let _ = KillTimer(Some(hwnd), TIMER_TICK);
        }
        match change {
            Change::Hide => {
                ANIMATING.store(false, Ordering::SeqCst);
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            Change::Place {
                rect,
                moving,
                repaint,
            } => {
                if let Some(rect) = rect {
                    place_window(hwnd, rect);
                }
                if repaint {
                    invalidate(hwnd);
                    let _ = UpdateWindow(hwnd);
                }
                if moving {
                    start_frames(hwnd);
                }
            }
        }
    }
    sync_edit();
}

fn place_on(monitor: HMONITOR) -> Option<(RECT, i32)> {
    work_area(monitor).map(|work| (work, monitor_dpi(monitor).unwrap_or(96)))
}

fn rail_monitor(anchor: Option<POINT>) -> HMONITOR {
    unsafe {
        match anchor {
            Some(at) => MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST),
            None => MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY),
        }
    }
}

fn place_window(hwnd: HWND, rect: RECT) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

/// An animation is running; read by the thread that times it.
static ANIMATING: AtomicBool = AtomicBool::new(false);
/// A `WM_FRAME` is waiting, so another would only pile up.
static FRAME_DUE: AtomicBool = AtomicBool::new(false);

/// Post `WM_FRAME` right after each screen refresh until [`ANIMATING`] is cleared.
/// Window timers are too coarse and uneven for this.
fn start_frames(hwnd: HWND) {
    if ANIMATING.swap(true, Ordering::SeqCst) {
        return;
    }
    let raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        let hwnd = HWND(raw as *mut core::ffi::c_void);
        while ANIMATING.load(Ordering::SeqCst) {
            if unsafe { DwmFlush() }.is_err() {
                std::thread::sleep(Duration::from_millis(10));
            }
            if !FRAME_DUE.swap(true, Ordering::SeqCst)
                && unsafe { PostMessageW(Some(hwnd), WM_FRAME, WPARAM(0), LPARAM(0)) }.is_err()
            {
                // The window is gone.
                FRAME_DUE.store(false, Ordering::SeqCst);
                ANIMATING.store(false, Ordering::SeqCst);
            }
        }
    });
}

/// Move the window one step along. The picture is ready before the window moves,
/// so that both change within one screen refresh.
fn next_frame(hwnd: HWND) {
    FRAME_DUE.store(false, Ordering::SeqCst);
    let step = with_edge(|e| {
        let shown = e.shown.as_mut().filter(|shown| shown.visible)?;
        if let Some(morph) = shown.morph.as_mut().filter(|m| !m.begun) {
            morph.begun = true;
            morph.start = Instant::now();
        }
        let done = !shown.moving() || shown.morph.as_ref().is_some_and(|m| m.time() >= 1.0);
        if done {
            shown.morph = None;
        }
        let rect = shown.rect();
        let resized = shown.placed.replace(rect).is_some();
        let picture = shown.frame(&e.pointer, e.native_border).filter(|_| resized);
        Some((rect, picture, done))
    });
    let Some((rect, picture, done)) = step.flatten() else {
        ANIMATING.store(false, Ordering::SeqCst);
        return;
    };
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOCOPYBITS | SWP_NOREDRAW,
        );
        if let Some(picture) = picture {
            let hdc = GetDC(Some(hwnd));
            picture.copy_to(hdc, 0, 0);
            ReleaseDC(Some(hwnd), hdc);
        }
    }
    if done {
        ANIMATING.store(false, Ordering::SeqCst);
        // The pointer may rest on something that only now can be clicked.
        let pt = client_cursor_pos(hwnd);
        with_edge(|e| {
            if e.pointer.is_inside() {
                e.pointer.hover = e.shown.as_ref().and_then(|s| s.hit(pt));
            }
        });
        invalidate(hwnd);
        sync_edit();
    }
}

fn tick() {
    let refresh = with_edge(|e| {
        let reading = e.shown.as_ref().filter(|s| s.visible).map(|s| s.card);
        if !needs_tick(&e.board, e.locked || reading.is_none()) {
            return false;
        }
        let now = Instant::now();
        let elapsed = now.duration_since(std::mem::replace(&mut e.last_tick, now));
        // The timer may have been off, so one tick never counts for more than itself.
        let elapsed = elapsed.min(Duration::from_millis(1200));
        // Pointing at a message keeps it up.
        if !e.pointer.is_inside() {
            e.board.age_toast(now, elapsed, reading);
        }
        if reading == Some(Card::Rail) {
            let (hover, inside) = (e.pointer.hover, e.pointer.is_inside());
            e.board.rail.age(elapsed, hover, inside);
        }
        true
    });
    if refresh == Some(true) {
        present();
    } else {
        check_visibility();
    }
}

/// Esc tucks a question away, but only while the pointer is on it: the window has
/// no keyboard focus, and Esc belongs to the app that does.
fn sync_escape_key() {
    if crate::paths::isolated() {
        return;
    }
    let change = with_edge(|e| {
        let on_prompt = e
            .shown
            .as_ref()
            .is_some_and(|s| s.visible && matches!(s.card, Card::Prompt(_)));
        let wanted = on_prompt && e.pointer.is_inside();
        let had = std::mem::replace(&mut e.escape_registered, wanted);
        (had != wanted).then_some((e.hwnd, wanted))
    });
    if let Some((hwnd, wanted)) = change.flatten() {
        unsafe {
            if !wanted {
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ESCAPE);
            } else if RegisterHotKey(Some(hwnd), HOTKEY_ESCAPE, MOD_NOREPEAT, VK_ESCAPE.0 as u32)
                .is_err()
            {
                // Another app owns it; the corner button does the same.
                with_edge(|e| e.escape_registered = false);
            }
        }
    }
}

fn tuck() {
    update(|board| board.tucked = true);
}

fn perform(hit: Hit) {
    match hit {
        Hit::Answer(answer) => {
            let target = with_edge(|e| {
                let id = e.board.prompt?.id;
                Some((e.main_hwnd, e.answer_msg, encode_answer(id, answer)))
            });
            if let Some((main, msg, (wp, lp))) = target.flatten() {
                if let Err(e) = unsafe { PostMessageW(Some(main), msg, wp, lp) } {
                    crate::logln!("edge answer error: {e}");
                }
            }
        }
        Hit::Corner(Corner::Tuck) => tuck(),
        Hit::Corner(Corner::Close) => update(|board| board.toast = None),
        Hit::Tab => update(|board| board.tucked = false),
        Hit::Rail(hit @ (RailHit::Input | RailHit::StartTime)) => {
            let start = hit == RailHit::StartTime;
            let there = with_edge(|e| {
                let rail = &e.board.rail;
                rail.typing && rail.typing_start == start
            });
            if there != Some(true) {
                commit_start();
                stop_typing();
                start_typing(start);
            }
        }
        Hit::Rail(hit) => {
            commit_start();
            let typing = with_edge(|e| e.board.rail.typing) == Some(true);
            let action = with_edge(|e| e.board.rail.click(hit)).flatten();
            if typing && !matches!(hit, RailHit::Pin | RailHit::Header) {
                stop_typing();
            }
            present();
            post_rail_action(action);
        }
    }
}

// ---------------------------------------------------------------------------
// The rail's input
// ---------------------------------------------------------------------------

fn post_rail_action(action: Option<RailAction>) {
    let target = with_edge(|e| (e.main_hwnd, e.rail_msg));
    let (Some(action), Some((main, msg))) = (action, target) else {
        return;
    };
    let raw = Box::into_raw(Box::new(action));
    unsafe {
        if let Err(e) = PostMessageW(Some(main), msg, WPARAM(raw as usize), LPARAM(0)) {
            crate::logln!("rail action error: {e}");
            drop(Box::from_raw(raw));
        }
    }
}

fn arm_rail_timer(hwnd: HWND, delay_ms: u32) {
    unsafe {
        SetTimer(Some(hwnd), TIMER_RAIL, delay_ms, None);
    }
}

fn wheel_rows(remainder: &mut i32, delta: i32) -> i32 {
    let units = *remainder + delta;
    *remainder = units % WHEEL_DELTA as i32;
    -units / WHEEL_DELTA as i32
}

/// The pointer has rested on the pill, or has been gone for a while.
fn rail_timer(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_RAIL);
    }
    with_edge(|e| {
        let on_rail = e.shown.as_ref().is_some_and(|s| s.card == Card::Rail);
        let (inside, rail) = (e.pointer.is_inside(), &mut e.board.rail);
        if !on_rail || e.drag.is_some() {
            return;
        }
        let peeking = matches!(rail.content(), Some(rail::Content::Peek { .. }));
        if inside && !peeking {
            rail.expand();
        } else if !inside && !rail.pinned && !rail.typing {
            rail.collapse();
        }
    });
    present();
}

fn create_edit(parent: HWND) -> HWND {
    unsafe {
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR::null(),
            WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            0,
            0,
            Some(parent),
            None,
            None,
            None,
        );
        let edit = match edit {
            Ok(edit) => edit,
            Err(e) => {
                crate::logln!("rail text box error: {e}");
                return HWND::default();
            }
        };
        // Edits do not use their own GWLP_USERDATA, so the original wndproc lives there.
        let original = SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as isize);
        SetWindowLongPtrW(edit, GWLP_USERDATA, original);
        let limit = WPARAM(crate::projects::MAX_NAME);
        SendMessageW(edit, EM_LIMITTEXT, Some(limit), None);
        let hint = LPARAM(w!("Project name").as_ptr() as isize);
        SendMessageW(edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(hint));
        edit
    }
}

unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_KEYDOWN => {
            let key = wp.0 as u16;
            if key == VK_RETURN.0 {
                submit_input();
                return LRESULT(0);
            } else if key == VK_ESCAPE.0 {
                dismiss_input();
                return LRESULT(0);
            } else if key == VK_UP.0 || key == VK_DOWN.0 {
                with_edge(|e| {
                    if !e.board.rail.typing_start {
                        e.board.rail.select(key == VK_DOWN.0);
                    }
                });
                present();
                return LRESULT(0);
            }
        }
        // The characters of those keys and of Tab; an edit beeps at them.
        WM_CHAR if matches!(wp.0, 0x09 | 0x0D | 0x1B) => return LRESULT(0),
        _ => {}
    }
    let original: WNDPROC = std::mem::transmute(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
    CallWindowProcW(original, hwnd, msg, wp, lp)
}

/// Open the rail and give its text box the keyboard, to find a project or to set
/// the `start` time. Only done when asked, since it takes the keyboard from the
/// app in front.
fn start_typing(start: bool) {
    let before = unsafe { GetForegroundWindow() };
    let ready = with_edge(|e| {
        let on_rail = e.shown.as_ref().is_some_and(|s| s.visible);
        if !on_rail || e.board.current() != Some(Card::Rail) || e.edit.is_invalid() {
            return None;
        }
        if !e.board.rail.typing {
            e.typed_from = (before != e.hwnd && !before.is_invalid()).then_some(before);
        }
        e.board.rail.expand();
        e.board.rail.typing = true;
        e.board.rail.typing_start = start;
        if let Some(shown) = &mut e.shown {
            shown.morph = None;
        }
        let time = e.board.rail.start_label().filter(|_| start);
        Some((e.hwnd, e.edit, time))
    });
    let Some((hwnd, edit, time)) = ready.flatten() else {
        return;
    };
    present();
    unsafe {
        if let Some(time) = time {
            let time = HSTRING::from(time);
            let _ = SetWindowTextW(edit, &time);
            SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(edit));
    }
}

/// Put the text box away and hand the keyboard back.
fn stop_typing() {
    let state = with_edge(|e| {
        std::mem::take(&mut e.board.rail.typing).then(|| {
            e.board.rail.stop_typing();
            (e.hwnd, e.edit, e.typed_from.take())
        })
    });
    let Some((hwnd, edit, before)) = state.flatten() else {
        return;
    };
    unsafe {
        // Someone who already moved on to another window stays there.
        if GetForegroundWindow() == hwnd {
            if let Some(before) = before.filter(|w| IsWindow(Some(*w)).as_bool()) {
                let _ = SetForegroundWindow(before);
            }
        }
        let _ = SetWindowTextW(edit, w!(""));
    }
    sync_edit();
}

/// Take over the start time that was being typed, if one was.
fn commit_start() {
    let edit = with_edge(|e| e.board.rail.typing_start.then_some(e.edit));
    let Some(edit) = edit.flatten() else {
        return;
    };
    let text = edit_text(edit);
    with_edge(|e| e.board.rail.enter_start(&text));
    stop_typing();
    present();
    save_start();
}

/// Tell the main window about a start time that moved.
fn save_start() {
    post_rail_action(with_edge(|e| e.board.rail.start_action()).flatten());
}

/// Move the start time while one of its buttons is held. Returns false when none is.
fn step_start() -> bool {
    let held = with_edge(|e| {
        let earlier = match e.pointer.pressed {
            Some(Hit::Rail(RailHit::StartEarlier)) => true,
            Some(Hit::Rail(RailHit::StartLater)) => false,
            _ => return false,
        };
        if e.pointer.hover == e.pointer.pressed {
            e.board.rail.step_start(earlier);
        }
        true
    });
    if held == Some(true) {
        present();
    }
    held == Some(true)
}

fn arm_step_timer(hwnd: HWND, delay_ms: u32) {
    unsafe {
        SetTimer(Some(hwnd), TIMER_STEP, delay_ms, None);
    }
}

fn end_steps(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_STEP);
    }
    save_start();
}

fn submit_input() {
    if with_edge(|e| e.board.rail.typing_start) == Some(true) {
        commit_start();
        if let Some(hwnd) = with_edge(|e| e.hwnd) {
            arm_rail_timer(hwnd, RAIL_KEYBOARD_MS);
        }
        return;
    }
    if with_edge(|e| e.board.rail.stuck()) == Some(true) {
        return;
    }
    let action = with_edge(|e| e.board.rail.enter()).flatten();
    if action.is_none() {
        return dismiss_input();
    }
    stop_typing();
    present();
    post_rail_action(action);
    if let Some(hwnd) = with_edge(|e| e.hwnd) {
        arm_rail_timer(hwnd, RAIL_KEYBOARD_MS);
    }
}

/// Esc: forget what was typed and close, unless pinned.
fn dismiss_input() {
    stop_typing();
    with_edge(|e| {
        if !e.board.rail.pinned {
            e.board.rail.collapse();
        }
    });
    present();
}

/// Show the text box where the rail has room for it, or hide it.
fn sync_edit() {
    let state = with_edge(|e| {
        let shown = e.shown.as_ref().filter(|s| s.visible);
        let shown = shown.filter(|s| s.card == Card::Rail);
        let place = shown.filter(|_| e.board.rail.typing).and_then(|shown| {
            let (on, font) = if e.board.rail.typing_start {
                (RailHit::StartTime, shown.fonts.small)
            } else {
                (RailHit::Input, shown.fonts.body)
            };
            let height = line_height(font);
            Some((
                paint::edit_rect(&shown.layout, on, height, shown.dpi)?,
                font,
            ))
        });
        // Something more urgent took the window over.
        let interrupted = e.board.rail.typing && place.is_none();
        (e.edit, place, interrupted)
    });
    let Some((edit, place, interrupted)) = state.filter(|(edit, ..)| !edit.is_invalid()) else {
        return;
    };
    if interrupted {
        return stop_typing();
    }
    unsafe {
        let Some((r, font)) = place else {
            let _ = ShowWindow(edit, SW_HIDE);
            return;
        };
        let font = WPARAM(font.0 as usize);
        if SendMessageW(edit, WM_GETFONT, None, None).0 as usize != font.0 {
            SendMessageW(edit, WM_SETFONT, Some(font), Some(LPARAM(1)));
        }
        let _ = SetWindowPos(
            edit,
            None,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

fn edit_text(edit: HWND) -> String {
    let mut text = [0u16; crate::projects::MAX_NAME + 1];
    let length = unsafe { GetWindowTextW(edit, &mut text) }.max(0) as usize;
    String::from_utf16_lossy(&text[..length])
}

fn on_edit_changed(edit: HWND) {
    let text = edit_text(edit);
    let typing = with_edge(|e| {
        let typing = e.board.rail.typing && !e.board.rail.typing_start;
        if typing {
            e.board.rail.set_query(text);
        }
        typing
    });
    if typing == Some(true) {
        present();
    }
}

/// The keyboard went elsewhere.
fn on_edit_left() {
    let state = with_edge(|e| (e.hwnd, e.board.rail.typing));
    if let Some((hwnd, true)) = state {
        commit_start();
        stop_typing();
        present();
        arm_rail_timer(hwnd, RAIL_CLOSE_MS);
    }
}

/// Show the hand that can grab, or has grabbed, the rail.
fn show_hand(closed: bool) {
    let cursor = with_edge(|e| {
        let dpi = e.shown.as_ref()?.dpi;
        if e.hands.as_ref().is_none_or(|hands| hands.dpi != dpi) {
            e.hands = Some(Hands::new(dpi));
        }
        e.hands.as_ref()?.get(closed)
    });
    unsafe {
        let cursor = cursor.flatten().or(LoadCursorW(None, IDC_SIZEALL).ok());
        SetCursor(cursor);
    }
}

/// Follow the pointer with a held rail. Returns false when none is held.
fn drag_rail() -> bool {
    let cursor = cursor_pos();
    let place = place_on(unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) });
    let state = with_edge(|e| {
        let drag = e.drag.as_mut()?;
        let shown = e.shown.as_mut()?;
        let far = (cursor.x - drag.from.x)
            .abs()
            .max((cursor.y - drag.from.y).abs());
        drag.moved |= far > scale(DRAG_START, shown.dpi);
        if let (true, Some((work, dpi))) = (drag.moved, place) {
            let height = shown.layout.height;
            e.board.rail.drag_to(work, cursor.y - drag.grip, height);
            shown.work = work;
            if shown.dpi != dpi {
                e.shown = None;
            }
        }
        Some(drag.moved)
    });
    let moved = state.flatten();
    if moved == Some(true) {
        // Windows does not ask for the cursor while the mouse is captured.
        show_hand(true);
        present();
    }
    moved.is_some()
}

fn create_window() -> windows::core::Result<HWND> {
    unsafe {
        let hinst = HINSTANCE(GetModuleHandleW(None)?.0);
        // Registering twice fails harmlessly: the class is already there.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: CLASS,
            ..Default::default()
        });
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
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
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            with_edge(|e| {
                let shown = e.shown.as_mut();
                if let Some(canvas) = shown.and_then(|s| s.frame(&e.pointer, e.native_border)) {
                    canvas.copy_to(hdc, 0, 0);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_FRAME => {
            next_frame(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER => {
            match wp.0 {
                TIMER_TICK => tick(),
                TIMER_RAIL => rail_timer(hwnd),
                TIMER_STEP if step_start() => arm_step_timer(hwnd, STEP_REPEAT_MS),
                TIMER_STEP => end_steps(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            if wp.0 == HOTKEY_ESCAPE as usize {
                tuck();
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let edit = HWND(lp.0 as *mut core::ffi::c_void);
            match ((wp.0 >> 16) & 0xFFFF) as u32 {
                EN_CHANGE => on_edit_changed(edit),
                EN_KILLFOCUS => on_edit_left(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wp.0 as *mut core::ffi::c_void);
            let state = with_edge(|e| (Palette::new(e.dark), e.edit_brush));
            let Some((colors, brush)) = state else {
                return LRESULT(0);
            };
            SetTextColor(hdc, colorref(colors.text));
            SetBkColor(hdc, colorref(colors.hover));
            LRESULT(brush.0 as isize)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
            let scrolled = with_edge(|e| {
                if e.board.current() != Some(Card::Rail)
                    || !e.board.rail.open
                    || e.board.rail.typing_start
                {
                    return false;
                }
                let rows = wheel_rows(&mut e.wheel, delta);
                if rows == 0 {
                    return false;
                }
                e.board.rail.scroll(rows);
                true
            });
            if scrolled == Some(true) {
                present();
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if drag_rail() {
                return LRESULT(0);
            }
            let pt = point_from(lp);
            let cursor = cursor_pos();
            let moved = with_edge(|e| {
                let shown = e.shown.as_ref()?;
                if !e.pointer.is_inside() && cursor == shown.cursor_at_start {
                    return None;
                }
                Some(e.pointer.moved(shown.hit(pt)))
            });
            if let Some((changed, entered)) = moved.flatten() {
                if changed {
                    invalidate(hwnd);
                }
                if entered {
                    track_leave(hwnd);
                    sync_escape_key();
                    arm_rail_timer(hwnd, RAIL_OPEN_MS);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_edge(|e| e.pointer.left());
            sync_escape_key();
            arm_rail_timer(hwnd, RAIL_CLOSE_MS);
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let pressed = with_edge(|e| {
                let shown = e.shown.as_ref()?;
                let guarded =
                    matches!(shown.card, Card::Prompt(_)) && shown.since.elapsed() < CLICK_GUARD;
                let pt = point_from(lp);
                e.pointer.pressed = shown.hit(pt).filter(|_| !guarded);
                if let Some(Hit::Rail(RailHit::Grip)) = e.pointer.pressed {
                    e.drag = Some(Drag {
                        from: cursor_pos(),
                        grip: pt.y,
                        moved: false,
                    });
                }
                e.pointer.pressed
            });
            let pressed = pressed.flatten();
            if pressed == Some(Hit::Rail(RailHit::Grip)) {
                show_hand(true);
            }
            if let Some(Hit::Rail(RailHit::StartEarlier | RailHit::StartLater)) = pressed {
                commit_start();
                step_start();
                arm_step_timer(hwnd, STEP_DELAY_MS);
            }
            if pressed.is_some() {
                SetCapture(hwnd);
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            end_steps(hwnd);
            // Taken before ReleaseCapture, which sends WM_CAPTURECHANGED.
            let dropped = with_edge(|e| {
                let moved = e.drag.take()?.moved;
                if moved {
                    e.pointer.pressed = None;
                }
                let at = e.board.rail.anchor.filter(|_| moved)?;
                Some(RailAction::Moved(at.x, at.y))
            });
            let released = with_edge(|e| {
                let hit = e.shown.as_ref()?.hit(point_from(lp));
                e.pointer.released(hit)
            });
            // The pressed row or even the whole card may have disappeared.
            if GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
            if let Some(action) = dropped.flatten() {
                post_rail_action(Some(action));
                invalidate(hwnd);
            } else if let Some(clicked) = released.flatten() {
                invalidate(hwnd);
                if let Some(hit) = clicked {
                    perform(hit);
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let on_rail = with_edge(|e| e.board.current() == Some(Card::Rail));
            if on_rail == Some(true) {
                post_rail_action(Some(RailAction::Menu));
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            end_steps(hwnd);
            with_edge(|e| e.drag = None);
            if with_edge(|e| e.pointer.pressed.take()).flatten().is_some() {
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
            let pt = client_cursor_pos(hwnd);
            let over_target = with_edge(|e| e.shown.as_ref()?.hit(pt)).flatten();
            if over_target == Some(Hit::Rail(RailHit::Grip)) {
                show_hand(false);
                return LRESULT(1);
            }
            let shape = match over_target {
                Some(Hit::Rail(RailHit::Input)) => IDC_IBEAM,
                None => IDC_ARROW,
                Some(_) => IDC_HAND,
            };
            SetCursor(LoadCursorW(None, shape).ok());
            LRESULT(1)
        }
        // Lay the card out afresh, on whichever monitor the pointer is on now.
        WM_DISPLAYCHANGE => {
            with_edge(|e| e.shown = None);
            present();
            LRESULT(0)
        }
        WM_SETTINGCHANGE if wp.0 != SPI_SETWORKAREA.0 as usize => {
            refresh_theme();
            LRESULT(0)
        }
        // The taskbar moved or changed size.
        WM_SETTINGCHANGE if wp.0 == SPI_SETWORKAREA.0 as usize => {
            with_edge(|e| e.shown = None);
            present();
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = (wp.0 & 0xFFFF) as i32;
            let outdated = with_edge(|e| {
                let outdated = e.shown.as_ref().is_some_and(|shown| shown.dpi != dpi);
                if outdated {
                    e.shown = None;
                }
                outdated
            });
            if outdated == Some(true) {
                present();
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ESCAPE);
            let state = EDGE.with(|cell| cell.try_borrow_mut().ok().and_then(|mut e| e.take()));
            if let Some(edge) = &state {
                let _ = DeleteObject(HGDIOBJ(edge.edit_brush.0));
            }
            drop(state);
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

/// A line of one pixel just inside the edge of a canvas of this size.
fn square_border(canvas: &mut Canvas, width: i32, height: i32, color: u32) {
    for line in [
        paint::rect(0, 0, width, 1),
        paint::rect(0, height - 1, width, height),
        paint::rect(0, 0, 1, height),
        paint::rect(width - 1, 0, width, height),
    ] {
        canvas.fill_rect(line, color);
    }
}

fn paint(shown: &Shown, pointer: &Pointer<Hit>, native_border: bool, canvas: &mut Canvas) {
    let layout = &shown.layout;
    let all = RECT {
        right: layout.width,
        bottom: layout.height,
        ..Default::default()
    };
    if native_border {
        canvas.clear(shown.colors.card);
    } else {
        canvas.clear(shown.colors.border);
        canvas.fill_rect(inflate(all, -1), shown.colors.card);
    }

    if let Some(content) = &shown.content.rail {
        return paint::paint(content, shown, pointer, canvas);
    }
    if let Card::Tab(_) = shown.card {
        let color = if pointer.hover == Some(Hit::Tab) {
            blend(shown.colors.accent, shown.colors.lift, 0.25)
        } else {
            shown.colors.accent
        };
        let mark = RECT {
            bottom: all.bottom - shown.px(2),
            ..all
        };
        canvas.text("?", mark, shown.fonts.tab, color, DT_CENTER | DT_VCENTER);
        return;
    }

    let logo = layout.logo;
    let size = logo.right - logo.left;
    let icon = crate::icon::render_icon_bgra(size as usize, None);
    canvas.draw_bgra(logo.left, logo.top, size, &icon);
    let title_color = if shown.card == Card::IdleWarning {
        shown.colors.accent
    } else {
        shown.colors.text
    };
    let content = &shown.content;
    canvas.wrapped_text(&content.title, layout.title, shown.fonts.title, title_color);
    canvas.wrapped_text(
        &content.body,
        layout.body,
        shown.fonts.body,
        shown.colors.text_dim,
    );

    let primary = content.options.first().map(|(answer, _)| *answer);
    for (hit, rect) in &layout.targets {
        let over = pointer.hover == Some(*hit);
        let pressed = pointer.pressed == Some(*hit);
        let lit = over && (pressed || pointer.pressed.is_none());
        match hit {
            Hit::Answer(answer) => {
                let (fill, text) = if primary == Some(*answer) {
                    (AMBER, INK)
                } else {
                    (shown.colors.hover, shown.colors.text)
                };
                let fill = match (lit, pressed) {
                    (true, true) => blend(fill, 0x000000, 0.12),
                    (true, false) => blend(fill, shown.colors.lift, 0.12),
                    _ => fill,
                };
                canvas.fill_rounded(*rect, shown.px(7) as f32, fill);
                let label = content.options.iter().find(|(a, _)| a == answer);
                let label = label.map_or("", |(_, label)| label);
                let centred = RECT {
                    bottom: rect.bottom - shown.px(1),
                    ..*rect
                };
                let format = DT_CENTER | DT_VCENTER;
                canvas.text(label, centred, shown.fonts.button, text, format);
            }
            Hit::Corner(corner) => {
                if lit {
                    canvas.fill_rounded(*rect, shown.px(6) as f32, shown.colors.hover);
                }
                let color = if over {
                    shown.colors.text
                } else {
                    shown.colors.text_dim
                };
                paint_corner(canvas, *corner, *rect, shown.dpi, color);
            }
            Hit::Tab | Hit::Rail(_) => {}
        }
    }
}

/// A dash for "tuck away", a cross for "close".
fn paint_corner(canvas: &mut Canvas, corner: Corner, rect: RECT, dpi: i32, color: u32) {
    let unit = dpi as f32 / 96.0;
    let (cx, cy) = (
        (rect.left + rect.right) as f32 / 2.0,
        (rect.top + rect.bottom) as f32 / 2.0,
    );
    let (reach, half_line) = (4.0 * unit, 0.75 * unit);
    canvas.fill_shape(rect, color, |x, y| {
        let (dx, dy) = ((x - cx).abs(), (y - cy).abs());
        match corner {
            Corner::Tuck => (dx - reach).max(0.0).hypot(dy) - half_line,
            Corner::Close => {
                // By symmetry this is one arm of the cross, from the centre out.
                let along = ((dx + dy) / 2.0).min(reach);
                (dx - along).hypot(dy - along) - half_line
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edge::tests::{after_hours, gap, in_two_minutes, reclaim};

    #[test]
    fn tick_period_keeps_watching_for_full_screen() {
        let mut board = Board::default();
        assert_eq!(tick_period(&board, false, false), None);
        assert_eq!(tick_period(&board, false, true), None);
        board.rail.set_view(Some(View::default()));
        board.rail.tracking = true;
        assert!(!needs_tick(&board, false));
        assert_eq!(tick_period(&board, false, false), Some(1000));
        assert_eq!(tick_period(&board, false, true), Some(3000));
        assert_eq!(tick_period(&board, true, false), None);
        assert_eq!(tick_period(&board, true, true), None);

        board.set_prompt(Some(after_hours(1, None)));
        assert_eq!(tick_period(&board, false, false), Some(1000));
        assert_eq!(tick_period(&board, false, true), Some(3000));
        board.tucked = true;
        assert_eq!(tick_period(&board, false, false), Some(1000));
        assert_eq!(tick_period(&board, false, true), Some(3000));
    }

    #[test]
    fn seconds_tick_only_for_visible_changes_or_a_waiting_toast() {
        let mut board = Board::default();
        assert!(!needs_tick(&board, false));
        board.rail.set_view(Some(View::default()));
        board.rail.tracking = true;
        assert!(!needs_tick(&board, false));
        board.rail.prefs.ring = RingStyle::Seconds;
        assert!(needs_tick(&board, false));
        assert!(!needs_tick(&board, true));
        board.rail.expand();
        assert!(!needs_tick(&board, false));
        board.rail.collapse();
        assert!(needs_tick(&board, false));
        board.rail.tracking = false;
        assert!(!needs_tick(&board, false));

        board.rail.peek();
        assert!(needs_tick(&board, false));
        board.rail.expand();
        board.rail.set_strip(Some(Strip {
            name: "A".into(),
            hidden: false,
        }));
        assert!(needs_tick(&board, false));
        board.rail.set_strip(None);
        board
            .rail
            .set_start(Some(Start::new(None, None, chrono::Local::now())));
        assert!(needs_tick(&board, false));
        board.rail.age(Duration::from_secs(600), None, false);
        assert!(!needs_tick(&board, false));

        board.idle_deadline = Some(in_two_minutes());
        assert!(needs_tick(&board, false));
        assert!(!needs_tick(&board, true));
        board.set_prompt(Some(after_hours(1, None)));
        assert!(!needs_tick(&board, false));
        board.set_toast("Saved", "", Instant::now());
        assert!(needs_tick(&board, false));
        assert!(!needs_tick(&board, true));
        board.set_prompt(None);
        board.idle_deadline = None;
        assert!(needs_tick(&board, false));
    }

    #[test]
    fn buttons_share_a_row_or_stack() {
        let row = place_buttons(&[100, 60, 80], (16, 316), 50, 34, 8);
        assert!(row.iter().all(|r| r.top == 50 && r.bottom == 84));
        assert_eq!(row[0].left, 16);
        assert_eq!(row[2].right, 316);
        assert!(row.windows(2).all(|p| p[1].left - p[0].right == 8));

        let stack = place_buttons(&[200, 60, 80], (16, 316), 50, 34, 8);
        assert!(stack.iter().all(|r| (r.left, r.right) == (16, 316)));
        assert!(stack.windows(2).all(|p| p[1].top - p[0].bottom == 8));
    }

    #[test]
    fn slides_in_without_spilling_onto_the_next_monitor() {
        let work = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        for step in 0..=10 {
            let r = slide_rect(work, (344, 160), 12, step as f32 / 10.0);
            assert!(r.right <= work.right + 1 && r.left < r.right, "{r:?}");
            assert_eq!((r.top, r.bottom), (440, 600));
        }
        let end = slide_rect(work, (344, 160), 12, 1.0);
        assert_eq!((end.left, end.right), (-356, -12));
    }

    fn cards() -> Vec<(Board, Card)> {
        let prompt = |prompt: Prompt| {
            let mut board = Board::default();
            board.set_prompt(Some(prompt));
            board
        };
        let mut boards = vec![
            prompt(reclaim(1)),
            prompt(after_hours(1, None)),
            prompt(after_hours(1, Some(gap()))),
        ];
        let mut tab = prompt(reclaim(1));
        tab.tucked = true;
        boards.push(tab);
        boards.push(Board {
            idle_deadline: Some(in_two_minutes()),
            ..Default::default()
        });
        let mut toast = Board::default();
        toast.set_toast(
            "clocked",
            "Signed in as someone@example.com.",
            Instant::now(),
        );
        boards.push(toast);
        boards
            .into_iter()
            .map(|board| {
                let card = board.current().unwrap();
                (board, card)
            })
            .collect()
    }

    #[test]
    fn every_card_fits_its_window_at_every_scale() {
        for dpi in [96, 120, 144, 192] {
            let fonts = Fonts::new(dpi);
            for (board, card) in cards() {
                let content = board.content(card);
                let layout = Layout::compute(card, &content, &fonts, dpi);
                assert!(layout.width > 0 && layout.height > 0);
                assert!(layout.height < scale(300, dpi), "{card:?}");
                assert!(layout.title.bottom <= layout.height);
                assert!(layout.body.bottom <= layout.height);
                for (i, (hit, r)) in layout.targets.iter().enumerate() {
                    assert!(r.left >= 0 && r.right <= layout.width, "{hit:?}");
                    assert!(r.top >= 0 && r.bottom <= layout.height, "{hit:?}");
                    let centre = POINT {
                        x: (r.left + r.right) / 2,
                        y: (r.top + r.bottom) / 2,
                    };
                    assert_eq!(layout.hit(centre), Some(layout.targets[i].0));
                }
                let answers = layout.targets.iter();
                let answers = answers.filter(|(hit, _)| matches!(hit, Hit::Answer(_)));
                assert_eq!(answers.count(), content.options.len());
            }
        }
    }

    fn rail_look(board: &Board, dpi: i32) -> Shown {
        let content = board.content(Card::Rail);
        let fonts = Fonts::new(dpi);
        let layout = Layout::compute(Card::Rail, &content, &fonts, dpi);
        let mut shown = Shown {
            card: Card::Rail,
            content,
            layout,
            fonts,
            colors: Palette::new(true),
            work: RECT {
                right: 2560,
                bottom: 1400,
                ..Default::default()
            },
            dpi,
            top: None,
            placed: None,
            since: Instant::now(),
            slide: false,
            morph: None,
            visible: true,
            cursor_at_start: POINT::default(),
        };
        shown.placed = Some(shown.rect());
        shown
    }

    #[test]
    fn a_morph_repaints_its_look_when_the_pointer_or_the_content_changes() {
        for native_border in [true, false] {
            let projects: Vec<_> = (0..6)
                .map(|i| crate::projects::Project {
                    id: format!("p{i}"),
                    name: format!("Project {i}"),
                    color: "#4f8fe8".into(),
                    archived_at: None,
                })
                .collect();
            let mut board = Board::default();
            board.rail.set_view(Some(View {
                enabled: true,
                active: projects.first().cloned(),
                projects,
                ..Default::default()
            }));
            board.rail.tracking = true;
            let pill = rail_look(&board, 144);
            board.rail.expand();
            let mut open = rail_look(&board, 144);
            let mut pointer = Pointer::default();
            open.morph = Some(Morph {
                from: pill.rect(),
                old: pill.look(&pointer, native_border).unwrap(),
                new: None,
                fade: Fade::Through,
                closing: false,
                begun: true,
                // Over, so that only the new look shows.
                start: Instant::now() - OPEN_TIME,
                length: OPEN_TIME,
            });
            let picture = |open: &mut Shown, pointer: &Pointer<Hit>| {
                let frame = open.frame(pointer, native_border).unwrap().snapshot();
                let look = open.look(pointer, native_border).unwrap().snapshot();
                assert!(frame == look, "stale look, native border: {native_border}");
                frame
            };

            let first = picture(&mut open, &pointer);
            assert!(picture(&mut open, &pointer) == first);
            pointer.hover = Some(Hit::Rail(RailHit::Row(1)));
            let hovered = picture(&mut open, &pointer);
            assert!(hovered != first);
            pointer.pressed = Some(Hit::Rail(RailHit::Grip));
            assert!(picture(&mut open, &pointer) != hovered);
            pointer = Pointer::default();
            assert!(picture(&mut open, &pointer) == first);

            board.rail.tracking = false;
            open.change(board.content(Card::Rail), &pointer, native_border, true);
            assert!(open.morph.is_some());
            assert!(picture(&mut open, &pointer) != first);
        }
    }

    #[test]
    fn plain_border_matches_the_stroked_one() {
        for (width, height) in [(1, 1), (2, 2), (3, 7), (57, 96), (426, 526)] {
            let mut stroked = Canvas::new(width, height).unwrap();
            let mut plain = Canvas::new(width, height).unwrap();
            stroked.clear(0x112233);
            plain.clear(0x112233);
            stroked.stroke_rounded(paint::rect(0, 0, width, height), 0.0, 1.0, 0xaabbcc);
            square_border(&mut plain, width, height, 0xaabbcc);
            assert!(
                plain.snapshot() == stroked.snapshot(),
                "{width} by {height}"
            );
        }
    }

    #[test]
    fn small_wheel_deltas_add_up_and_reverse_direction() {
        let mut wheel = 0;
        assert_eq!(wheel_rows(&mut wheel, -45), 0);
        assert_eq!(wheel_rows(&mut wheel, -90), 1);
        assert_eq!(wheel_rows(&mut wheel, 120), 0);
        assert_eq!(wheel_rows(&mut wheel, 135), -2);
        assert_eq!(wheel, 0);
    }

    #[test]
    fn answers_survive_the_trip_to_the_main_window() {
        for answer in ANSWERS {
            let (wp, lp) = encode_answer(42, answer);
            assert_eq!(decode_answer(wp, lp), Some((42, answer)));
        }
        assert_eq!(decode_answer(WPARAM(1), LPARAM(-1)), None);
        assert_eq!(decode_answer(WPARAM(1), LPARAM(6)), None);
    }
}

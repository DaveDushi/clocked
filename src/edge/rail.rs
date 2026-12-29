//! The Projects rail: a tab at the screen edge that opens into the list of
//! projects. This file holds its state, layout and painting; the window, input
//! and timers are the parent module's.
//!
//! The rail never touches the database. A click becomes a [`RailAction`] for the
//! main window, which answers with a new [`View`].

use std::time::Duration;

use chrono::{DateTime, Local, Timelike};

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_VCENTER};

use super::prefs::{RailPrefs, ShowName};
use super::{Fonts, Hit, Layout, Shown};
use crate::clock;
use crate::desktop::format_duration;
use crate::projects::{Project, Today, View};
use crate::ui::gdi::{inflate, scale, text_width, Canvas, MemoryDc};
use crate::ui::pointer::Pointer;
use crate::ui::theme::{blend, parse_hex, AMBER, GREEN, INK};

/// How long the start of a switch can be corrected in its row.
const START_TIME: Duration = Duration::from_secs(8);
const UNDO_TIME: Duration = Duration::from_secs(5);
const PEEK_TIME: Duration = Duration::from_secs(3);
/// How long the closed tab names a project that was just picked.
const NAME_TIME: Duration = Duration::from_secs(3);
/// How far back a switch can be moved, in minutes.
const START_MAX: i64 = 60;
/// The buttons go to the next round time.
const START_STEP: i64 = 5;
const MAX_ROWS: usize = 8;

// Logical (96 DPI) metrics.
const PILL_W: i32 = 38;
const PILL_PAD: i32 = 8;
const RING: i32 = 26;
const PILL_ICON: i32 = 20;
const NAME_GAP: i32 = 6;
const NAME_MAX: i32 = 100;
const WIDTH: i32 = 284;
const PEEK_W: i32 = 320;
const PEEK_H: i32 = 48;
const PAD: i32 = 15;
const INSET: i32 = 6;
const HEADER_H: i32 = 40;
const ROW_H: i32 = 36;
const STRIP_H: i32 = 34;
const INPUT_H: i32 = 34;
const ICON: i32 = 26;

/// Something the main window has to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RailAction {
    Switch(Option<String>),
    /// Switch to the project with this name, adding it if needed.
    Choose(String),
    /// Finish or hide a project.
    Remove(String),
    Since(i64),
    UndoSwitch,
    UndoRemove,
    PickTeam,
    Pinned(bool),
    TogglePause,
    /// Dragged to this screen position.
    Moved(i32, i32),
    /// Right-clicked.
    Menu,
}

/// The offer to undo, shown for a while after finishing or hiding a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Strip {
    pub name: String,
    pub hidden: bool,
}

/// A switch that was just made, whose start can still be corrected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    project: Option<String>,
    previous: Option<String>,
    at: DateTime<Local>,
    /// Minutes from the start to `at`.
    back: i64,
    /// Shown with AM and PM.
    twelve: bool,
}

impl Start {
    pub fn new(project: Option<&str>, previous: Option<&str>, at: DateTime<Local>) -> Self {
        Self {
            project: project.map(Into::into),
            previous: previous.map(Into::into),
            at,
            back: 0,
            twelve: clock::twelve_hour(),
        }
    }

    fn time(&self) -> DateTime<Local> {
        self.at - chrono::Duration::minutes(self.back)
    }

    fn label(&self) -> String {
        clock::format(clock::minutes(self.time()), self.twelve)
    }

    fn step(&mut self, earlier: bool) {
        let past = self.time().minute() as i64 % START_STEP;
        let by = match (earlier, past) {
            (true, 0) => START_STEP,
            (true, past) => past,
            (false, past) => past - START_STEP,
        };
        self.back = (self.back + by).clamp(0, START_MAX);
    }

    /// Take a typed time such as `14:37`, `1437` or `2:37 pm`. One out of reach
    /// gives the nearest that is not.
    fn enter(&mut self, text: &str) {
        let digits: String = text.chars().filter(char::is_ascii_digit).collect();
        let Ok(number) = digits.parse::<i64>() else {
            return;
        };
        let (hour, minute) = (number / 100, number % 100);
        if !(3..=4).contains(&digits.len()) || hour > 23 || minute > 59 {
            return;
        }
        let half = 12 * 60;
        let typed = hour * 60 + minute;
        let text = text.to_lowercase();
        let on_dial = (1..=12).contains(&hour);
        let times = match (text.contains('a'), text.contains('p')) {
            (true, false) if on_dial => vec![typed % half],
            (false, true) if on_dial => vec![typed % half + half],
            // Without AM or PM, whichever is closer.
            _ if on_dial && self.twelve => vec![typed % half, typed % half + half],
            _ => vec![typed],
        };
        let now = clock::minutes(self.at) as i64;
        // The nearest such time, which may be on the other side of midnight.
        let back = |time: i64| (now - time + half).rem_euclid(2 * half) - half;
        let nearest = times.into_iter().map(back).min_by_key(|back| back.abs());
        self.back = nearest.unwrap_or(0).clamp(0, START_MAX);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RailHit {
    Pill,
    /// The dots to drag the rail by.
    Grip,
    Header,
    Pin,
    /// Pause or resume tracking.
    Pause,
    Row(usize),
    /// Offer to finish or hide a project.
    More(usize),
    Remove(usize),
    NoProject,
    StartTime,
    StartEarlier,
    StartLater,
    UndoRemove,
    Input,
    PeekYes,
    PeekSwitch,
}

/// A line in the list. `id` is `None` for "create this one".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: Option<String>,
    name: String,
    color: u32,
    active: bool,
    /// Worked today, or blank.
    time: String,
    /// Its finish or hide button is out.
    menu: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Open {
    title: String,
    tracking: bool,
    paused: bool,
    total: String,
    several_scopes: bool,
    pinned: bool,
    /// The part of the list in view, starting at `first` of `total`.
    rows: Vec<Row>,
    first: usize,
    count: usize,
    slots: usize,
    selected: Option<usize>,
    /// Shown when there are no rows.
    note: &'static str,
    remove_label: &'static str,
    no_project: bool,
    start: Option<StartRow>,
    hotkey: bool,
    strip: Option<Strip>,
    placeholder: &'static str,
    typing: bool,
}

/// The start time in the active row.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StartRow {
    label: String,
    earlier: bool,
    later: bool,
    typing: bool,
}

/// What to draw, compared to decide whether to redraw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Pill {
        /// Today's minutes, on the project if there is one. `None` shows the
        /// clocked icon instead.
        minutes: Option<i64>,
        /// The project's.
        color: Option<u32>,
        name: Option<String>,
        /// Not tracking: everything is grey.
        grey: bool,
    },
    Peek {
        name: String,
        color: u32,
    },
    Open(Box<OpenContent>),
}

/// Keeps the fields of the open rail private to this file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenContent(Open);

impl Content {
    /// Rows moved, so a press that began on one may end on another.
    pub fn same_rows(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Open(a), Self::Open(b)) => a.0.rows == b.0.rows,
            _ => self.same_kind(other),
        }
    }

    pub fn same_kind(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open(_))
    }
}

#[derive(Debug, Default)]
pub struct Rail {
    /// `None` while Projects are not in use: then there is no rail at all.
    pub view: Option<View>,
    pub tracking: bool,
    pub paused: bool,
    /// Ctrl+Alt+P is ours.
    pub hotkey: bool,
    pub open: bool,
    pub pinned: bool,
    pub prefs: RailPrefs,
    pub today: Today,
    /// The text box has the keyboard.
    pub typing: bool,
    /// It is on the start time, not on the project search.
    pub typing_start: bool,
    query: String,
    selected: Option<usize>,
    first: usize,
    strip: Option<(Strip, Duration)>,
    start: Option<(Start, Duration)>,
    /// The start time changed and the main window does not know yet.
    start_moved: bool,
    peek: Option<Duration>,
    /// Time left for the name of a project that was just picked.
    naming: Option<Duration>,
    /// The project whose finish or hide button is out.
    menu: Option<String>,
    /// Screen position of the pill's centre; its monitor is the rail's.
    pub anchor: Option<POINT>,
    /// Top of the open rail, fixed while it is open so rows stay put.
    top: Option<i32>,
}

impl Rail {
    pub fn is_shown(&self) -> bool {
        self.view.is_some() && (self.open || !self.prefs.hidden)
    }

    pub fn set_view(&mut self, view: Option<View>) {
        let active = |view: &Option<View>| {
            let view = view.as_ref()?;
            Some(view.active.as_ref().map(|p| p.id.clone()))
        };
        let before = active(&self.view);
        if before.is_some() && before != active(&view) {
            self.naming = Some(NAME_TIME);
        }
        self.view = view;
        // Something else switched since.
        if self.start().is_none() {
            self.start = None;
        }
    }

    pub fn set_prefs(&mut self, prefs: RailPrefs) {
        self.prefs = prefs;
        if prefs.hidden {
            self.pinned = false;
            self.strip = None;
            self.start = None;
            self.peek = None;
            self.collapse();
        }
    }

    pub fn set_strip(&mut self, strip: Option<Strip>) {
        self.strip = strip.map(|strip| (strip, UNDO_TIME));
    }

    pub fn set_start(&mut self, start: Option<Start>) {
        self.start = start.map(|start| (start, START_TIME));
        self.start_moved = false;
    }

    /// The correction on offer, once its project shows as the active one.
    fn start(&self) -> Option<&Start> {
        let active = self.view.as_ref()?.active.as_ref().map(|p| &p.id);
        let (start, _) = self.start.as_ref()?;
        (start.project.as_ref() == active).then_some(start)
    }

    /// The start time as text, for typing over.
    pub fn start_label(&self) -> Option<String> {
        self.start().map(Start::label)
    }

    fn change_start(&mut self, change: impl FnOnce(&mut Start)) {
        if let Some((start, left)) = &mut self.start {
            let before = start.back;
            change(start);
            self.start_moved |= start.back != before;
            *left = START_TIME;
        }
    }

    pub fn step_start(&mut self, earlier: bool) {
        self.change_start(|start| start.step(earlier));
    }

    pub fn enter_start(&mut self, text: &str) {
        self.change_start(|start| start.enter(text));
    }

    /// What to save after stepping or typing.
    pub fn start_action(&mut self) -> Option<RailAction> {
        let moved = std::mem::take(&mut self.start_moved);
        let (start, _) = self.start.as_ref().filter(|_| moved)?;
        Some(RailAction::Since(start.back))
    }

    /// Going straight back to the project before undoes the switch.
    fn switch(&self, project: Option<String>) -> RailAction {
        match self.start() {
            Some(start) if start.previous == project => RailAction::UndoSwitch,
            _ => RailAction::Switch(project),
        }
    }

    /// Ask "still on this project?" for a moment.
    pub fn peek(&mut self) {
        if !self.open && !self.prefs.hidden {
            self.peek = Some(PEEK_TIME);
        }
    }

    pub fn expand(&mut self) {
        self.open = true;
        self.peek = None;
    }

    pub fn collapse(&mut self) {
        self.open = false;
        self.top = None;
        self.first = 0;
        self.selected = None;
        self.menu = None;
    }

    pub fn stop_typing(&mut self) {
        self.typing = false;
        self.typing_start = false;
        self.set_query(String::new());
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.selected = None;
        self.first = 0;
    }

    /// Time passes while the rail can be seen. `hover` holds up what it is on.
    pub fn age(&mut self, elapsed: Duration, hover: Option<Hit>, inside: bool) {
        let on_strip = hover == Some(Hit::Rail(RailHit::UndoRemove));
        if let Some((_, left)) = &mut self.strip {
            *left = left.saturating_sub(elapsed);
            if left.is_zero() && !on_strip {
                self.strip = None;
            }
        }
        if let Some((_, left)) = &mut self.start {
            *left = left.saturating_sub(elapsed);
            if left.is_zero() && !inside && !self.typing_start {
                self.start = None;
            }
        }
        if let Some(left) = self.naming.as_mut().filter(|_| !self.open) {
            *left = left.saturating_sub(elapsed);
            if left.is_zero() {
                self.naming = None;
            }
        }
        if let Some(left) = self.peek.as_mut().filter(|_| !inside) {
            *left = left.saturating_sub(elapsed);
            if left.is_zero() {
                self.peek = None;
            }
        }
    }

    fn matches(&self) -> Vec<Row> {
        let Some(view) = &self.view else {
            return Vec::new();
        };
        let row = |p: &Project| Row {
            id: Some(p.id.clone()),
            name: p.name.clone(),
            color: parse_hex(&p.color).unwrap_or(AMBER),
            active: view.active.as_ref().is_some_and(|a| a.id == p.id),
            time: match self.today.by_project.get(&p.id) {
                Some(minutes) if *minutes > 0 => format_duration(minutes * 60),
                _ => String::new(),
            },
            menu: self.menu.as_ref() == Some(&p.id),
        };
        let wanted = self.query.trim().to_lowercase();
        if wanted.is_empty() {
            return view.projects.iter().map(row).collect();
        }
        let all = || view.projects.iter().chain(&view.hidden);
        let mut rows: Vec<Row> = all()
            .filter(|p| p.name.to_lowercase().contains(&wanted))
            .map(row)
            .collect();
        if view.can_create && !all().any(|p| p.name.to_lowercase() == wanted) {
            rows.push(Row {
                id: None,
                name: self.query.trim().to_string(),
                color: AMBER,
                active: false,
                time: String::new(),
                menu: false,
            });
        }
        rows
    }

    fn slots(&self) -> usize {
        let view = self.view.as_ref();
        let listed = view.map_or(0, |v| v.projects.len()).max(1);
        let create = self.typing && !self.typing_start && view.is_some_and(|v| v.can_create);
        (listed + create as usize).min(MAX_ROWS)
    }

    pub fn content(&self) -> Option<Content> {
        let view = self.view.as_ref()?;
        if !self.open {
            let active = view.active.as_ref();
            let color = active.map(|p| parse_hex(&p.color).unwrap_or(AMBER));
            if let (Some(_), Some(project), Some(color)) = (self.peek, active, color) {
                return Some(Content::Peek {
                    name: project.name.clone(),
                    color,
                });
            }
            let minutes = match active {
                Some(p) => self.today.by_project.get(&p.id).copied().unwrap_or(0),
                None => self.today.total,
            };
            let named = match self.prefs.name {
                ShowName::Always => true,
                ShowName::Switching => self.naming.is_some(),
                ShowName::Never => false,
            };
            let name = || active.map_or_else(|| "Today".into(), |p| p.name.clone());
            return Some(Content::Pill {
                minutes: self.prefs.ring.then_some(minutes),
                color,
                name: named.then(name),
                grey: !self.tracking,
            });
        }
        let all = self.matches();
        let slots = self.slots();
        let first = self.first.min(all.len().saturating_sub(slots));
        Some(Content::Open(Box::new(OpenContent(Open {
            title: view.scope_name.clone(),
            tracking: self.tracking,
            paused: self.paused,
            total: format_duration(self.today.total * 60),
            several_scopes: view.several_scopes,
            pinned: self.pinned,
            count: all.len(),
            rows: all.into_iter().skip(first).take(slots).collect(),
            first,
            slots,
            selected: self.selected,
            note: match (self.query.trim().is_empty(), view.can_create) {
                (true, true) => "No projects yet. Add the first one below.",
                (true, false) => "No projects yet.",
                (false, _) => "No matching project",
            },
            remove_label: if view.can_archive {
                "Finish project"
            } else {
                "Hide project"
            },
            no_project: view.active.is_none(),
            start: self.start().map(|start| StartRow {
                label: start.label(),
                earlier: start.back < START_MAX,
                later: start.back > 0,
                typing: self.typing_start,
            }),
            hotkey: self.hotkey,
            strip: self.strip.as_ref().map(|(strip, _)| strip.clone()),
            placeholder: if view.can_create {
                "Find or add project"
            } else {
                "Find project"
            },
            typing: self.typing && !self.typing_start,
        }))))
    }

    /// Scroll the list by whole rows.
    pub fn scroll(&mut self, rows: i32) {
        let last = self.matches().len().saturating_sub(self.slots());
        let first = self.first as i64 + rows as i64;
        self.first = first.clamp(0, last as i64) as usize;
    }

    /// Arrow keys in the text box.
    pub fn select(&mut self, down: bool) {
        let count = self.matches().len();
        if count == 0 {
            return;
        }
        let next = match (self.selected, down) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(i), true) => (i + 1) % count,
            (Some(i), false) => (i + count - 1) % count,
        };
        self.selected = Some(next);
        let slots = self.slots();
        self.first = self.first.clamp((next + 1).saturating_sub(slots), next);
    }

    fn pick(row: &Row) -> RailAction {
        match &row.id {
            Some(id) => RailAction::Switch(Some(id.clone())),
            None => RailAction::Choose(row.name.clone()),
        }
    }

    /// Enter in the text box: the selected row, else the project with exactly
    /// this name, else a new one. Without the right to add, a single match.
    pub fn enter(&self) -> Option<RailAction> {
        let rows = self.matches();
        if let Some(row) = self.selected.and_then(|i| rows.get(i)) {
            return Some(Self::pick(row));
        }
        let wanted = self.query.trim().to_lowercase();
        if wanted.is_empty() {
            return None;
        }
        let exact = rows.iter().find(|r| r.name.to_lowercase() == wanted);
        exact
            .or(rows.first().filter(|_| rows.len() == 1))
            .map(Self::pick)
    }

    /// Enter would do nothing, though something was typed.
    pub fn stuck(&self) -> bool {
        !self.query.trim().is_empty() && self.enter().is_none()
    }

    /// Carry out a click on the rail itself; anything else is for the main window.
    pub fn click(&mut self, hit: RailHit) -> Option<RailAction> {
        let row = |rail: &Self, i: usize| {
            let first = rail
                .first
                .min(rail.matches().len().saturating_sub(rail.slots()));
            rail.matches().into_iter().nth(first + i)
        };
        let menu = self.menu.take();
        match hit {
            RailHit::Pill | RailHit::PeekSwitch => self.expand(),
            RailHit::PeekYes => self.peek = None,
            RailHit::Grip => {}
            RailHit::Header => {
                let several = self.view.as_ref().is_some_and(|v| v.several_scopes);
                return several.then_some(RailAction::PickTeam);
            }
            RailHit::Pin => {
                self.pinned = !self.pinned;
                // Pinning asks for it to stay.
                self.prefs.hidden &= !self.pinned;
                return Some(RailAction::Pinned(self.pinned));
            }
            RailHit::Pause => return Some(RailAction::TogglePause),
            RailHit::Row(i) => {
                let row = row(self, i)?;
                return Some(match &row.id {
                    // Already on it.
                    Some(_) if row.active => return None,
                    Some(id) => self.switch(Some(id.clone())),
                    None => Self::pick(&row),
                });
            }
            RailHit::More(i) => {
                let id = row(self, i).and_then(|row| row.id);
                self.menu = id.filter(|id| menu.as_ref() != Some(id));
            }
            RailHit::Remove(i) => return row(self, i)?.id.map(RailAction::Remove),
            RailHit::NoProject => return Some(self.switch(None)),
            RailHit::UndoRemove => return Some(RailAction::UndoRemove),
            // Stepping happens while the button is held, typing in the text box.
            RailHit::Input | RailHit::StartTime | RailHit::StartEarlier | RailHit::StartLater => {}
        }
        None
    }

    /// Top edge for a window of `height` that keeps the rail inside `work`.
    pub fn place(&mut self, work: RECT, height: i32, dpi: i32) -> i32 {
        let centre = match self.anchor {
            Some(at) => at.y,
            None => work.top + (work.bottom - work.top) / 2,
        };
        let inside = |top: i32, height: i32| top.min(work.bottom - height).max(work.top);
        if !self.open {
            return inside(centre - height / 2, height);
        }
        let top = *self.top.get_or_insert_with(|| {
            // Leave room for the strip, which comes and goes.
            let strip = if self.strip.is_none() {
                scale(STRIP_H, dpi)
            } else {
                0
            };
            inside(centre - height / 2, height + strip)
        });
        inside(top, height)
    }

    /// Drag so that the window's top is at `top`.
    pub fn drag_to(&mut self, work: RECT, top: i32, height: i32) {
        let top = top.min(work.bottom - height).max(work.top);
        self.anchor = Some(POINT {
            x: work.right - 1,
            y: top + height / 2,
        });
        self.top = self.open.then_some(top);
    }
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

pub fn layout(content: &Content, fonts: &Fonts, dpi: i32) -> Layout {
    let px = |v: i32| scale(v, dpi);
    let target = |hit: RailHit, rect: RECT| (Hit::Rail(hit), rect);
    match content {
        Content::Pill { name, .. } => {
            let width = px(PILL_W);
            let mut height = px(PILL_PAD) + px(RING) + px(PILL_PAD);
            let mut title = RECT::default();
            if let Some(name) = name {
                let run = MemoryDc::new().map_or(0, |dc| text_width(*dc, fonts.upright, name));
                let top = px(PILL_PAD) + px(RING) + px(NAME_GAP);
                // A pixel to spare, or the last letter turns into an ellipsis.
                title = rect(0, top, width, top + run.min(px(NAME_MAX)) + px(1));
                height = title.bottom + px(PILL_PAD) + px(2);
            }
            Layout {
                width,
                height,
                title,
                targets: vec![target(RailHit::Pill, rect(0, 0, width, height))],
                ..Default::default()
            }
        }
        Content::Peek { .. } => {
            let (width, height) = (px(PEEK_W), px(PEEK_H));
            let (top, bottom) = (px(9), height - px(9));
            let switch = rect(width - px(10) - px(70), top, width - px(10), bottom);
            let yes = rect(
                switch.left - px(6) - px(48),
                top,
                switch.left - px(6),
                bottom,
            );
            Layout {
                width,
                height,
                title: rect(px(28), 0, yes.left - px(8), height),
                targets: vec![
                    target(RailHit::PeekYes, yes),
                    target(RailHit::PeekSwitch, switch),
                ],
                ..Default::default()
            }
        }
        Content::Open(open) => layout_open(&open.0, fonts, dpi),
    }
}

fn heading(open: &Open) -> String {
    if open.several_scopes {
        format!("{} ▾", open.title)
    } else {
        open.title.clone()
    }
}

fn status(open: &Open) -> String {
    let state = match (open.tracking, open.paused) {
        (true, _) => "Tracking",
        (false, true) => "Paused",
        (false, false) => "Not tracking",
    };
    format!("{state} · {}", open.total)
}

/// The start time and its buttons at the end of the row `line`.
fn start_targets(line: RECT, start: &StartRow, dpi: i32) -> [(RailHit, RECT); 3] {
    let px = |v: i32| scale(v, dpi);
    let inner = inflate(line, -px(6));
    let part = |right: i32, wide: i32| RECT {
        left: right - px(wide),
        right,
        ..inner
    };
    let later = part(inner.right, 24);
    let earlier = part(later.left - px(3), 24);
    // Room for AM or PM.
    let wide = if start.label.len() > 5 { 66 } else { 48 };
    let time = part(earlier.left - px(3), wide);
    [
        (RailHit::StartTime, time),
        (RailHit::StartEarlier, earlier),
        (RailHit::StartLater, later),
    ]
}

fn layout_open(open: &Open, fonts: &Fonts, dpi: i32) -> Layout {
    let px = |v: i32| scale(v, dpi);
    let width = px(WIDTH);
    let (left, right) = (px(INSET), width - px(INSET));
    let mut targets = Vec::new();
    let mut add = |hit: RailHit, rect: RECT| targets.push((Hit::Rail(hit), rect));

    let icon_top = (px(HEADER_H) - px(ICON)) / 2;
    let pin_right = width - px(9);
    let pin = rect(
        pin_right - px(ICON),
        icon_top,
        pin_right,
        icon_top + px(ICON),
    );
    add(RailHit::Pin, pin);
    let grip = rect(px(5), px(6), px(27), px(HEADER_H) - px(6));
    add(RailHit::Grip, grip);
    let title = rect(grip.right + px(3), 0, pin.left - px(6), px(HEADER_H));
    let status = MemoryDc::new().map_or(0, |dc| text_width(*dc, fonts.small, &status(open)));
    let pause = title.right - status - px(1);
    add(
        RailHit::Pause,
        rect(pause - px(ICON), pin.top, pause, pin.bottom),
    );
    if open.several_scopes {
        let name = heading(open);
        let name = MemoryDc::new().map_or(0, |dc| text_width(*dc, fonts.small, &name));
        let end = (title.left + name + px(4)).min(pause - px(ICON));
        add(RailHit::Header, rect(title.left, pin.top, end, pin.bottom));
    }

    let label_width = |label: &str| {
        MemoryDc::new().map_or(px(60), |dc| text_width(*dc, fonts.small, label) + px(16))
    };
    let mut y = px(HEADER_H);
    let remove_w = label_width(open.remove_label);
    for (i, row) in open.rows.iter().enumerate() {
        let line = rect(left, y, right, y + px(ROW_H));
        if let (true, Some(start)) = (row.active, &open.start) {
            for (hit, rect) in start_targets(line, start, dpi) {
                add(hit, rect);
            }
        } else if row.id.is_some() {
            let inner = inflate(line, -px(5));
            let (hit, wide) = match row.menu {
                true => (RailHit::Remove(i), remove_w),
                false => (RailHit::More(i), px(28)),
            };
            let button = RECT {
                left: inner.right - wide,
                ..inner
            };
            add(hit, button);
        }
        add(RailHit::Row(i), line);
        y = line.bottom;
    }
    y = px(HEADER_H) + open.slots as i32 * px(ROW_H) + px(9);

    let line = rect(left, y, right, y + px(ROW_H));
    if let (true, Some(start)) = (open.no_project, &open.start) {
        for (hit, rect) in start_targets(line, start, dpi) {
            add(hit, rect);
        }
    }
    add(RailHit::NoProject, line);
    y += px(ROW_H);

    y += px(5);
    let input = rect(px(10), y, width - px(10), y + px(INPUT_H));
    add(RailHit::Input, input);
    // Below everything else, so that rows stay put when it comes and goes.
    y = input.bottom + px(4);
    let mut bottom = input.bottom + px(10);
    let mut body = RECT::default();
    if open.strip.is_some() {
        let end = width - px(8);
        let button = rect(
            end - label_width("Undo"),
            y + px(4),
            end,
            y + px(STRIP_H) - px(5),
        );
        targets.push((Hit::Rail(RailHit::UndoRemove), button));
        body = rect(px(PAD), y, button.left - px(4), y + px(STRIP_H));
        bottom = y + px(STRIP_H);
    }

    Layout {
        width,
        height: bottom,
        title,
        body,
        targets,
        ..Default::default()
    }
}

/// Where the native text box goes inside the painted frame `on`.
pub fn edit_rect(layout: &Layout, on: RailHit, line_height: i32, dpi: i32) -> Option<RECT> {
    let (_, frame) = layout
        .targets
        .iter()
        .find(|(hit, _)| *hit == Hit::Rail(on))?;
    let top = frame.top + (frame.bottom - frame.top - line_height) / 2;
    let pad = scale(if on == RailHit::StartTime { 6 } else { 10 }, dpi);
    Some(RECT {
        left: frame.left + pad,
        top,
        right: frame.right - pad / 2,
        bottom: top + line_height,
    })
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

pub fn paint(content: &Content, shown: &Shown, pointer: &Pointer<Hit>, canvas: &mut Canvas) {
    let px = |v: i32| shown.px(v);
    let layout = &shown.layout;
    let unit = shown.dpi as f32 / 96.0;
    match content {
        Content::Pill {
            minutes,
            color,
            name,
            grey,
        } => {
            if pointer.hover.is_some() {
                canvas.fill_rect(
                    rect(1, 1, layout.width, layout.height - 1),
                    shown.colors.hover,
                );
            }
            let centre = (
                layout.width as f32 / 2.0,
                (px(PILL_PAD) + px(PILL_PAD) + px(RING)) as f32 / 2.0,
            );
            let text = if *grey {
                shown.colors.text_dim
            } else {
                shown.colors.text
            };
            match minutes {
                Some(minutes) => {
                    let color = if *grey { None } else { *color };
                    let color = color.unwrap_or(text);
                    ring(canvas, shown, centre, *minutes, color, text);
                }
                None => {
                    let size = px(PILL_ICON);
                    let mut icon = crate::tray::render_icon_bgra(size as usize, None);
                    if *grey {
                        for px in icon.as_chunks_mut::<4>().0 {
                            let brightest = px[0].max(px[1]).max(px[2]);
                            px[..3].fill((brightest as u32 * 7 / 10) as u8);
                        }
                    }
                    let left = (layout.width - size) / 2;
                    let top = centre.1.round() as i32 - size / 2;
                    canvas.draw_bgra(left, top, size, &icon);
                }
            }
            if let Some(name) = name {
                canvas.upright_text(name, layout.title, shown.fonts.upright, text);
            }
        }
        Content::Peek { name, color } => {
            let middle = layout.height as f32 / 2.0;
            canvas.fill_circle(17.0 * unit, middle, 4.5 * unit, *color);
            let title = RECT {
                bottom: layout.title.bottom - px(1),
                ..layout.title
            };
            let format = DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS;
            let question = format!("Still on {name}?");
            canvas.text(
                &question,
                title,
                shown.fonts.button,
                shown.colors.text,
                format,
            );
            for (hit, area) in &layout.targets {
                let primary = *hit == Hit::Rail(RailHit::PeekYes);
                let label = if primary { "Yes" } else { "Switch…" };
                button(canvas, shown, pointer, (*hit, *area), label, primary);
            }
        }
        Content::Open(open) => paint_open(&open.0, shown, pointer, canvas),
    }
}

/// Minutes past the hour as an arc, around the number of whole hours.
fn ring(
    canvas: &mut Canvas,
    shown: &Shown,
    (cx, cy): (f32, f32),
    minutes: i64,
    color: u32,
    text: u32,
) {
    let unit = shown.dpi as f32 / 96.0;
    let (radius, line) = (11.0 * unit, 2.5 * unit);
    canvas.arc(cx, cy, radius, line, 1.0, shown.colors.track);
    let turn = (minutes % 60) as f32 / 60.0;
    if turn > 0.0 {
        canvas.arc(cx, cy, radius, line, turn, color);
    }
    let half = shown.px(RING) / 2;
    let (x, y) = (cx.round() as i32, cy.round() as i32);
    let middle = rect(x - half, y - half, x + half, y + half - shown.px(1));
    let hours = (minutes / 60).to_string();
    canvas.text(
        &hours,
        middle,
        shown.fonts.ring,
        text,
        DT_CENTER | DT_VCENTER,
    );
}

fn button(
    canvas: &mut Canvas,
    shown: &Shown,
    pointer: &Pointer<Hit>,
    (hit, area): (Hit, RECT),
    label: &str,
    primary: bool,
) {
    let (fill, text) = if primary {
        (AMBER, INK)
    } else {
        (shown.colors.hover, shown.colors.text)
    };
    let fill = if pointer.hover == Some(hit) {
        blend(fill, shown.colors.lift, 0.12)
    } else {
        fill
    };
    canvas.fill_rounded(area, shown.px(6) as f32, fill);
    let centred = RECT {
        bottom: area.bottom - shown.px(1),
        ..area
    };
    let format = DT_CENTER | DT_VCENTER;
    canvas.text(label, centred, shown.fonts.small, text, format);
}

fn paint_open(open: &Open, shown: &Shown, pointer: &Pointer<Hit>, canvas: &mut Canvas) {
    let px = |v: i32| shown.px(v);
    let (layout, fonts) = (&shown.layout, &shown.fonts);
    let unit = shown.dpi as f32 / 96.0;
    let line = |area: RECT| RECT {
        bottom: area.bottom - px(1),
        ..area
    };
    let (left, right) = (
        DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
        DT_RIGHT | DT_VCENTER,
    );
    let hover = pointer.hover;

    let title = heading(open);
    let over_title = hover == Some(Hit::Rail(RailHit::Header));
    let color = if over_title {
        shown.colors.text
    } else {
        shown.colors.text_dim
    };
    let pause = Hit::Rail(RailHit::Pause);
    let pause = layout.targets.iter().find(|(hit, _)| *hit == pause);
    let title_area = RECT {
        right: pause.map_or(layout.title.right, |(_, r)| r.left - px(4)),
        ..line(layout.title)
    };
    canvas.text(&title, title_area, fonts.small, color, left);
    let status = status(open);
    canvas.text(
        &status,
        line(layout.title),
        fonts.small,
        shown.colors.text_dim,
        right,
    );

    let list = rect(
        0,
        px(HEADER_H),
        layout.width,
        px(HEADER_H) + open.slots as i32 * px(ROW_H),
    );
    if open.rows.is_empty() {
        let area = rect(
            px(PAD),
            list.top,
            layout.width - px(PAD),
            list.top + px(ROW_H),
        );
        canvas.text(
            open.note,
            line(area),
            fonts.small,
            shown.colors.text_dim,
            left,
        );
    }
    let rule = rect(px(PAD), list.bottom + px(4), layout.width - px(PAD), 0);
    canvas.fill_rect(
        RECT {
            bottom: rule.top + px(1),
            ..rule
        },
        shown.colors.border,
    );
    if open.count > open.slots {
        let track = list.bottom - list.top;
        let length = track * open.slots as i32 / open.count as i32;
        let top = list.top + track * open.first as i32 / open.count as i32;
        let thumb = rect(
            layout.width - px(4),
            top,
            layout.width - px(1),
            top + length,
        );
        canvas.fill_rounded(
            thumb,
            1.5 * unit,
            blend(shown.colors.card, shown.colors.text, 0.3),
        );
    }

    for &(target, area) in &layout.targets {
        let Hit::Rail(hit) = target else { continue };
        let over = hover == Some(target);
        match hit {
            RailHit::Row(i) => {
                let row = &open.rows[i];
                let side = if row.menu {
                    RailHit::Remove(i)
                } else {
                    RailHit::More(i)
                };
                let on_side = hover == Some(Hit::Rail(side));
                let lit = over || (row.id.is_some() && on_side);
                if row.active {
                    canvas.fill_rounded(area, 6.0 * unit, shown.colors.active);
                } else if lit || open.selected == Some(open.first + i) {
                    canvas.fill_rounded(area, 6.0 * unit, shown.colors.hover);
                }
                let middle = (area.top + area.bottom) as f32 / 2.0;
                let centre = area.left as f32 + 14.0 * unit;
                let mut text = RECT {
                    left: area.left + px(28),
                    right: area.right - px(10),
                    ..line(area)
                };
                if row.id.is_none() {
                    let plus = rect(area.left, area.top, area.left + px(28), text.bottom);
                    canvas.text(
                        "+",
                        plus,
                        fonts.title,
                        shown.colors.accent,
                        DT_CENTER | DT_VCENTER,
                    );
                    let label = format!("Create “{}”", row.name);
                    canvas.text(&label, text, fonts.body, shown.colors.text, left);
                    continue;
                }
                canvas.fill_circle(centre, middle, 4.5 * unit, row.color);
                let aside = Hit::Rail(side);
                let aside = layout.targets.iter().find(|(hit, _)| *hit == aside);
                if let (true, Some((_, button))) = (lit || row.menu, aside) {
                    if on_side || row.menu {
                        let light = if on_side { 0.16 } else { 0.08 };
                        canvas.fill_rounded(
                            *button,
                            5.0 * unit,
                            blend(shown.colors.hover, shown.colors.lift, light),
                        );
                    }
                    if row.menu {
                        let format = DT_CENTER | DT_VCENTER;
                        canvas.text(
                            open.remove_label,
                            line(*button),
                            fonts.small,
                            shown.colors.text,
                            format,
                        );
                    } else {
                        let cx = (button.left + button.right) as f32 / 2.0;
                        let color = if on_side {
                            shown.colors.text
                        } else {
                            shown.colors.text_dim
                        };
                        for step in [-1.0, 0.0, 1.0] {
                            canvas.fill_circle(cx + step * 5.0 * unit, middle, 1.4 * unit, color);
                        }
                    }
                    text.right = button.left - px(4);
                } else if let (true, Some(_)) = (row.active, &open.start) {
                    text.right = since(shown, canvas) - px(6);
                } else if !row.time.is_empty() {
                    let (font, color) = if row.active {
                        (fonts.ring, shown.colors.accent)
                    } else {
                        (fonts.small, shown.colors.text_dim)
                    };
                    canvas.text(&row.time, text, font, color, right);
                    let width = MemoryDc::new().map_or(0, |dc| text_width(*dc, font, &row.time));
                    text.right -= width + px(8);
                }
                let font = if row.active { fonts.button } else { fonts.body };
                canvas.text(&row.name, text, font, shown.colors.text, left);
            }
            RailHit::NoProject => {
                if over {
                    canvas.fill_rounded(area, 6.0 * unit, shown.colors.hover);
                }
                let middle = (area.top + area.bottom) as f32 / 2.0;
                let centre = area.left as f32 + 14.0 * unit;
                let inner = if over {
                    shown.colors.hover
                } else {
                    shown.colors.card
                };
                canvas.fill_circle(centre, middle, 4.5 * unit, shown.colors.text_dim);
                canvas.fill_circle(centre, middle, 3.0 * unit, inner);
                let mut text = RECT {
                    left: area.left + px(28),
                    right: area.right - px(10),
                    ..line(area)
                };
                if open.no_project && open.start.is_some() {
                    text.right = since(shown, canvas) - px(6);
                }
                let (font, color) = if open.no_project {
                    (fonts.button, shown.colors.text)
                } else {
                    (fonts.body, shown.colors.text_dim)
                };
                canvas.text("No project", text, font, color, left);
            }
            RailHit::Pin => {
                if over {
                    canvas.fill_rounded(area, 6.0 * unit, shown.colors.hover);
                }
                let color = match (open.pinned, over) {
                    (true, _) => shown.colors.accent,
                    (false, true) => shown.colors.text,
                    (false, false) => shown.colors.text_dim,
                };
                let centre = (area.left + area.right) as f32 / 2.0;
                pushpin(canvas, centre, area.top as f32 + 5.5 * unit, unit, color);
            }
            RailHit::Grip => {
                let held = pointer.pressed == Some(target);
                let light = if over || held { 0.75 } else { 0.35 };
                let color = blend(shown.colors.card, shown.colors.text, light);
                let cx = (area.left + area.right) as f32 / 2.0;
                let cy = (area.top + area.bottom) as f32 / 2.0;
                for x in [-2.25, 2.25] {
                    for y in [-4.5, 0.0, 4.5] {
                        canvas.fill_circle(cx + x * unit, cy + y * unit, 1.3 * unit, color);
                    }
                }
            }
            RailHit::Pause => {
                if over {
                    canvas.fill_rounded(area, 6.0 * unit, shown.colors.hover);
                }
                let color = match (open.tracking, over) {
                    (true, _) => GREEN,
                    (false, true) => shown.colors.text,
                    (false, false) => shown.colors.text_dim,
                };
                let (cx, cy) = ((area.left + area.right) / 2, (area.top + area.bottom) / 2);
                if open.tracking {
                    for left in [cx - px(4), cx + px(1)] {
                        let bar = rect(left, cy - px(5), left + px(3), cy + px(5));
                        canvas.fill_rounded(bar, unit, color);
                    }
                } else {
                    canvas.fill_play(rect(cx - px(3), cy - px(5), cx + px(6), cy + px(5)), color);
                }
            }
            RailHit::UndoRemove => {
                let color = if over {
                    shown.colors.text
                } else {
                    shown.colors.accent
                };
                canvas.text(
                    "Undo",
                    line(area),
                    fonts.small,
                    color,
                    DT_CENTER | DT_VCENTER,
                );
            }
            RailHit::Input => {
                let border = if open.typing || over {
                    shown.colors.accent
                } else {
                    shown.colors.border
                };
                canvas.framed(area, 6.0 * unit, px(1), border, shown.colors.hover);
                if !open.typing {
                    let text = RECT {
                        left: area.left + px(10),
                        ..line(area)
                    };
                    canvas.text(
                        open.placeholder,
                        text,
                        fonts.body,
                        shown.colors.text_dim,
                        left,
                    );
                    if open.hotkey {
                        let text = RECT {
                            right: area.right - px(10),
                            ..text
                        };
                        let dim = blend(shown.colors.hover, shown.colors.text_dim, 0.7);
                        canvas.text("Ctrl+Alt+P", text, fonts.small, dim, right);
                    }
                }
            }
            _ => {}
        }
    }
    // On top of the row they are in, which is painted after its buttons.
    for &(target, area) in &layout.targets {
        let Hit::Rail(hit) = target else { continue };
        let over = hover == Some(target);
        match (hit, &open.start) {
            (RailHit::StartTime, Some(start)) => {
                if start.typing {
                    canvas.framed(
                        area,
                        5.0 * unit,
                        px(1),
                        shown.colors.accent,
                        shown.colors.hover,
                    );
                    continue;
                }
                if over {
                    canvas.fill_rounded(
                        area,
                        5.0 * unit,
                        blend(shown.colors.active, shown.colors.lift, 0.12),
                    );
                }
                let format = DT_CENTER | DT_VCENTER;
                canvas.text(
                    &start.label,
                    line(area),
                    fonts.ring,
                    shown.colors.accent,
                    format,
                );
            }
            (RailHit::StartEarlier | RailHit::StartLater, Some(start)) => {
                let plus = hit == RailHit::StartLater;
                let works = if plus { start.later } else { start.earlier };
                let fill = blend(
                    shown.colors.active,
                    shown.colors.lift,
                    if over && works { 0.2 } else { 0.1 },
                );
                let fill = if works {
                    fill
                } else {
                    blend(shown.colors.active, fill, 0.4)
                };
                let color = if works {
                    shown.colors.text
                } else {
                    blend(fill, shown.colors.text, 0.35)
                };
                canvas.fill_rounded(area, 5.0 * unit, fill);
                let (cx, cy) = (
                    (area.left + area.right) as f32 / 2.0,
                    (area.top + area.bottom) as f32 / 2.0,
                );
                let (reach, half) = (4.0 * unit, 0.7 * unit);
                canvas.fill_shape(area, color, |x, y| {
                    let (dx, dy) = ((x - cx).abs(), (y - cy).abs());
                    let flat = (dx - reach).max(0.0).hypot(dy);
                    let upright = (dy - reach).max(0.0).hypot(dx);
                    (if plus { flat.min(upright) } else { flat }) - half
                });
            }
            _ => {}
        }
    }
    let label = match &open.strip {
        Some(Strip { name, hidden: true }) => format!("Hidden here: {name}"),
        Some(Strip { name, .. }) => format!("Finished {name}"),
        None => return,
    };
    canvas.text(
        &label,
        line(layout.body),
        fonts.small,
        shown.colors.text_dim,
        left,
    );
}

/// Write "since" before the start time. Returns where it begins.
fn since(shown: &Shown, canvas: &mut Canvas) -> i32 {
    let time = Hit::Rail(RailHit::StartTime);
    let Some((_, time)) = shown.layout.targets.iter().find(|(hit, _)| *hit == time) else {
        return shown.layout.width;
    };
    let font = shown.fonts.small;
    let right = time.left - shown.px(1);
    let width = MemoryDc::new().map_or(0, |dc| text_width(*dc, font, "since"));
    let area = rect(
        right - width - 1,
        time.top,
        right,
        time.bottom - shown.px(1),
    );
    canvas.text(
        "since",
        area,
        font,
        shown.colors.text_dim,
        DT_RIGHT | DT_VCENTER,
    );
    area.left
}

/// An upright pushpin whose head starts at `top`.
fn pushpin(canvas: &mut Canvas, cx: f32, top: f32, unit: f32, color: u32) {
    let bounds = rect(
        (cx - 7.0 * unit) as i32,
        top as i32 - 1,
        (cx + 7.0 * unit) as i32 + 1,
        (top + 16.0 * unit) as i32 + 1,
    );
    let points = [
        [(-2.7, 0.8), (2.7, 0.8)],
        [(-1.8, 0.8), (-1.8, 5.2)],
        [(1.8, 0.8), (1.8, 5.2)],
        [(-1.8, 5.2), (-4.2, 8.4)],
        [(1.8, 5.2), (4.2, 8.4)],
        [(-4.2, 8.4), (4.2, 8.4)],
        [(0.0, 8.4), (0.0, 13.2)],
    ];
    canvas.fill_shape(bounds, color, |x, y| {
        let (x, y) = ((x - cx) / unit, (y - top) / unit);
        let nearest = points.iter().map(|[(ax, ay), (bx, by)]| {
            let (dx, dy) = (bx - ax, by - ay);
            let along = ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy);
            let along = along.clamp(0.0, 1.0);
            (x - ax - along * dx).hypot(y - ay - along * dy)
        });
        (nearest.fold(f32::MAX, f32::min) - 0.65) * unit
    });
}

#[cfg(test)]
mod tests {
    use super::super::{Board, Card};
    use super::*;
    use crate::ui::gdi::contains;

    fn project(name: &str) -> Project {
        Project {
            id: name.to_lowercase(),
            name: name.into(),
            color: "#4f8fe8".into(),
            archived_at: None,
        }
    }

    fn view(names: &[&str], can_manage: bool) -> View {
        let projects: Vec<_> = names.iter().map(|n| project(n)).collect();
        View {
            enabled: true,
            scope_name: "Personal".into(),
            several_scopes: false,
            can_create: can_manage,
            can_archive: can_manage,
            active: projects.first().cloned(),
            projects,
            hidden: Vec::new(),
        }
    }

    fn rail(names: &[&str], can_manage: bool) -> Rail {
        Rail {
            view: Some(view(names, can_manage)),
            tracking: true,
            ..Default::default()
        }
    }

    fn open(names: &[&str], can_manage: bool) -> Rail {
        let mut rail = rail(names, can_manage);
        rail.expand();
        rail
    }

    fn at(hour: u32, minute: u32) -> DateTime<Local> {
        use chrono::TimeZone;
        let day = Local.with_ymd_and_hms(2026, 1, 15, hour, minute, 25);
        day.unwrap()
    }

    fn switch_to(id: &str) -> Option<RailAction> {
        Some(RailAction::Switch(Some(id.into())))
    }

    fn open_content(rail: &Rail) -> Open {
        match rail.content() {
            Some(Content::Open(open)) => open.0,
            other => panic!("{other:?}"),
        }
    }

    fn row_names(rail: &Rail) -> Vec<String> {
        open_content(rail)
            .rows
            .into_iter()
            .map(|r| r.name)
            .collect()
    }

    #[test]
    fn there_is_no_rail_without_projects() {
        assert_eq!(Rail::default().content(), None);
        let board = Board::default();
        assert_eq!(board.current(), None);
    }

    #[test]
    fn the_pill_shows_todays_time_and_the_project() {
        let mut rail = rail(&["Acme"], true);
        rail.today.total = 200;
        rail.today.by_project.insert("acme".into(), 130);
        let pill = |minutes, color, name: Option<&str>, grey| {
            Some(Content::Pill {
                minutes,
                color,
                name: name.map(Into::into),
                grey,
            })
        };
        assert_eq!(
            rail.content(),
            pill(Some(130), Some(0x4F8FE8), Some("Acme"), false)
        );
        rail.tracking = false;
        assert_eq!(
            rail.content(),
            pill(Some(130), Some(0x4F8FE8), Some("Acme"), true)
        );

        // Without a project it is all of today's time.
        let mut idle = rail.view.clone().unwrap();
        idle.active = None;
        rail.prefs.name = ShowName::Switching;
        assert_eq!(rail.content(), pill(Some(130), Some(0x4F8FE8), None, true));
        rail.set_view(Some(idle.clone()));
        assert_eq!(rail.content(), pill(Some(200), None, Some("Today"), true));
        rail.age(NAME_TIME, None, false);
        assert_eq!(rail.content(), pill(Some(200), None, None, true));
        // The same project again is not a switch.
        rail.set_view(Some(idle));
        assert_eq!(rail.content(), pill(Some(200), None, None, true));

        rail.prefs = RailPrefs {
            ring: false,
            name: ShowName::Never,
            ..Default::default()
        };
        assert_eq!(rail.content(), pill(None, None, None, true));
    }

    #[test]
    fn one_click_switches_clears_and_removes() {
        let mut rail = open(&["Admin", "Site"], true);
        assert_eq!(rail.click(RailHit::Row(1)), switch_to("site"));
        assert_eq!(
            rail.click(RailHit::Remove(0)),
            Some(RailAction::Remove("admin".into()))
        );
        assert_eq!(
            rail.click(RailHit::NoProject),
            Some(RailAction::Switch(None))
        );
        assert_eq!(rail.click(RailHit::Row(9)), None);
        assert_eq!(rail.click(RailHit::Header), None);
        rail.view.as_mut().unwrap().several_scopes = true;
        assert_eq!(rail.click(RailHit::Header), Some(RailAction::PickTeam));
        assert_eq!(open_content(&rail).remove_label, "Finish project");
        assert_eq!(
            open_content(&open(&["A"], false)).remove_label,
            "Hide project"
        );
    }

    #[test]
    fn a_start_time_steps_to_round_times_and_can_be_typed() {
        let start = |at, twelve| Start {
            twelve,
            ..Start::new(None, None, at)
        };
        let mut late = start(at(0, 10), false);
        late.enter("23:50");
        assert_eq!((late.back, late.label()), (20, "23:50".into()));
        let mut noon = start(at(12, 10), true);
        for (typed, label) in [
            ("11:50", "11:50 AM"),
            ("12:05", "12:05 PM"),
            ("12:01 pm", "12:01 PM"),
            ("11:55 am", "11:55 AM"),
            ("1155 PM", "12:10 PM"),
        ] {
            noon.enter(typed);
            assert_eq!(noon.label(), label, "{typed}");
        }

        let mut start = start(at(14, 43), false);
        let mut seen = Vec::new();
        for earlier in [true, true, false, false, false] {
            start.step(earlier);
            seen.push(start.label());
        }
        assert_eq!(seen, ["14:40", "14:35", "14:40", "14:43", "14:43"]);
        for _ in 0..30 {
            start.step(true);
        }
        assert_eq!(start.label(), "13:43");

        for (typed, label) in [
            ("14:37", "14:37"),
            ("1405", "14:05"),
            ("nonsense", "14:05"),
            ("14:75", "14:05"),
            ("9", "14:05"),
            ("9:00", "13:43"),
            ("15:30", "14:43"),
        ] {
            start.enter(typed);
            assert_eq!(start.label(), label, "{typed}");
        }
    }

    #[test]
    fn a_switch_offers_its_start_for_a_while_and_goes_back_in_one_click() {
        let second = Duration::from_secs(1);
        let switched = || {
            let mut rail = open(&["A", "B"], true);
            rail.set_start(Some(Start::new(Some("a"), Some("b"), at(14, 43))));
            rail
        };
        let mut rail = switched();
        assert_eq!(rail.start_action(), None);
        rail.step_start(true);
        rail.step_start(true);
        assert_eq!(rail.start_action(), Some(RailAction::Since(8)));
        assert_eq!(rail.start_action(), None);
        assert_eq!(rail.click(RailHit::Row(0)), None);
        assert_eq!(rail.click(RailHit::Row(1)), Some(RailAction::UndoSwitch));

        for _ in 0..20 {
            rail.age(second, None, true);
        }
        assert!(rail.start().is_some());
        rail.age(second, None, false);
        assert!(rail.start().is_none());
        assert_eq!(rail.click(RailHit::Row(1)), switch_to("b"));

        // Switched elsewhere: there is nothing left to correct.
        let mut rail = switched();
        rail.set_view(Some(view(&["B", "A"], true)));
        assert!(rail.start.is_none());
    }

    #[test]
    fn pinning_can_be_undone() {
        let mut rail = rail(&["A"], true);
        assert_eq!(rail.click(RailHit::Pill), None);
        assert!(rail.open);
        assert_eq!(rail.click(RailHit::Pin), Some(RailAction::Pinned(true)));
        assert_eq!(rail.click(RailHit::Pin), Some(RailAction::Pinned(false)));
        assert!(rail.open && !rail.pinned);
    }

    #[test]
    fn finishing_takes_two_clicks() {
        let mut rail = open(&["A", "B"], true);
        let out =
            |rail: &Rail| -> Vec<bool> { open_content(rail).rows.iter().map(|r| r.menu).collect() };
        rail.click(RailHit::More(1));
        assert_eq!(out(&rail), [false, true]);
        rail.click(RailHit::More(0));
        assert_eq!(out(&rail), [true, false]);
        let finished = rail.click(RailHit::Remove(0));
        assert_eq!(finished, Some(RailAction::Remove("a".into())));
        assert_eq!(out(&rail), [false, false]);
    }

    #[test]
    fn a_hidden_rail_only_shows_while_open() {
        let mut rail = open(&["A"], true);
        rail.pinned = true;
        rail.set_prefs(RailPrefs {
            hidden: true,
            ..Default::default()
        });
        assert!(!rail.is_shown() && !rail.pinned);
        rail.peek();
        assert!(rail.peek.is_none());

        rail.expand();
        assert!(rail.is_shown());
        rail.collapse();
        assert!(!rail.is_shown());

        rail.expand();
        assert_eq!(rail.click(RailHit::Pin), Some(RailAction::Pinned(true)));
        assert!(!rail.prefs.hidden);
    }

    #[test]
    fn typing_filters_and_enter_picks_or_creates() {
        let mut rail = open(&["Admin", "Site", "Website"], true);
        rail.view.as_mut().unwrap().hidden = vec![project("Old site")];
        rail.typing = true;
        assert_eq!(rail.enter(), None);
        rail.set_query(" SITE ".into());
        assert_eq!(row_names(&rail), ["Site", "Website", "Old site"]);
        assert_eq!(rail.enter(), switch_to("site"));
        rail.set_query("web".into());
        assert_eq!(row_names(&rail), ["Website", "web"]);
        let create = Some(RailAction::Choose("web".into()));
        assert_eq!(rail.enter(), create);
        assert_eq!(rail.click(RailHit::Row(1)), create);
        assert_eq!(rail.click(RailHit::Remove(1)), None);

        rail.select(true);
        assert_eq!(rail.enter(), switch_to("website"));
        rail.select(false);
        assert_eq!(rail.enter(), create);
        rail.stop_typing();
        assert_eq!(row_names(&rail).len(), 3);
    }

    #[test]
    fn without_the_right_to_add_the_box_only_filters() {
        let mut rail = open(&["Admin", "Site", "Website"], false);
        rail.typing = true;
        rail.set_query("site".into());
        assert_eq!(rail.enter(), switch_to("site"));
        rail.set_query("adm".into());
        assert_eq!(rail.enter(), switch_to("admin"));
        for unclear in ["i", "nothing like it"] {
            rail.set_query(unclear.into());
            assert!(rail.stuck(), "{unclear}");
        }
        let content = open_content(&rail);
        assert!(content.rows.is_empty());
        assert_eq!(content.note, "No matching project");
        assert_eq!(content.placeholder, "Find project");
    }

    #[test]
    fn long_lists_scroll_and_clicks_follow() {
        let names: Vec<String> = (0..20).map(|i| format!("P{i:02}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut rail = open(&names, true);
        assert_eq!(row_names(&rail).len(), MAX_ROWS);
        rail.scroll(3);
        assert_eq!(rail.click(RailHit::Row(0)), switch_to("p03"));
        rail.scroll(100);
        assert_eq!(rail.click(RailHit::Row(MAX_ROWS - 1)), switch_to("p19"));
        rail.scroll(-100);
        rail.select(false);
        assert_eq!(rail.enter(), switch_to("p19"));
        assert_eq!(row_names(&rail).last().unwrap(), "P19");
    }

    #[test]
    fn strips_and_the_peek_run_out_unless_pointed_at() {
        let second = Duration::from_secs(1);
        let mut rail = open(&["A"], true);
        rail.set_strip(Some(Strip {
            name: "B".into(),
            hidden: false,
        }));
        for _ in 0..4 {
            rail.age(second, None, true);
        }
        assert!(open_content(&rail).strip.is_some());
        rail.age(second, Some(Hit::Rail(RailHit::UndoRemove)), true);
        assert!(open_content(&rail).strip.is_some());
        rail.age(second, None, true);
        assert!(open_content(&rail).strip.is_none());

        rail.collapse();
        rail.peek();
        assert!(matches!(rail.content(), Some(Content::Peek { .. })));
        for _ in 0..10 {
            rail.age(second, None, true);
        }
        assert!(matches!(rail.content(), Some(Content::Peek { .. })));
        for _ in 0..3 {
            rail.age(second, None, false);
        }
        assert!(matches!(rail.content(), Some(Content::Pill { .. })));
        rail.peek();
        assert_eq!(rail.click(RailHit::PeekSwitch), None);
        assert!(rail.open);
    }

    #[test]
    fn the_rail_stays_on_its_monitor_and_rows_stay_put() {
        let work = rect(0, 0, 1920, 1040);
        let mut rail = rail(&["A"], true);
        assert_eq!(rail.place(work, 48, 96), 496);
        rail.drag_to(work, 1030, 48);
        let anchor = rail.anchor.unwrap();
        assert_eq!((anchor.x, anchor.y), (1919, 1016));
        assert_eq!(rail.place(work, 48, 96), 992);

        rail.expand();
        let top = rail.place(work, 200, 96);
        assert_eq!(top, 1040 - 200 - STRIP_H);
        assert_eq!(rail.place(work, 200 + STRIP_H, 96), top);
        rail.collapse();
        assert_eq!(rail.place(work, 48, 96), 992);
        // A monitor that is gone leaves the nearest one.
        assert_eq!(rail.place(rect(0, 0, 1280, 700), 48, 96), 652);
    }

    fn every_content() -> Vec<Content> {
        let mut rails = vec![
            rail(&["Acme"], true),
            open(&[], true),
            open(&["A", "B"], false),
        ];
        let mut peek = rail(&["A very long project name that cannot possibly fit"], true);
        peek.peek();
        rails.push(peek);
        let mut removed = open(&["A", "B", "C", "D", "E", "F", "G", "H", "I"], true);
        removed.set_strip(Some(Strip {
            name: "Something".into(),
            hidden: true,
        }));
        rails.push(removed);
        let mut switched = open(&["A", "B"], true);
        switched.set_start(Some(Start::new(Some("a"), Some("b"), at(14, 43))));
        rails.push(switched);
        let mut stopped = open(&["A"], true);
        stopped.view.as_mut().unwrap().active = None;
        stopped.set_start(Some(Start::new(None, Some("a"), at(14, 43))));
        stopped.paused = true;
        stopped.tracking = false;
        rails.push(stopped);
        let mut typing = open(&["Admin"], true);
        typing.typing = true;
        typing.set_query("a".into());
        rails.push(typing);
        rails.iter().map(|rail| rail.content().unwrap()).collect()
    }

    #[test]
    fn every_target_is_inside_the_window_and_can_be_hit() {
        for dpi in [96, 120, 144, 192] {
            let fonts = Fonts::new(dpi);
            for content in every_content() {
                let layout = layout(&content, &fonts, dpi);
                for (hit, r) in &layout.targets {
                    assert!(r.left >= 0 && r.right <= layout.width, "{hit:?}");
                    assert!(r.top >= 0 && r.bottom <= layout.height, "{hit:?}");
                    // The left end, which nothing on top of it covers.
                    let pt = POINT {
                        x: r.left + 1,
                        y: (r.top + r.bottom) / 2,
                    };
                    assert_eq!(layout.hit(pt), Some(*hit), "{content:?}");
                }
                for (i, (a, ra)) in layout.targets.iter().enumerate() {
                    for (b, rb) in &layout.targets[i + 1..] {
                        let nested = matches!(
                            b,
                            Hit::Rail(RailHit::Row(_) | RailHit::Header | RailHit::NoProject)
                        );
                        let apart = ra.right <= rb.left
                            || rb.right <= ra.left
                            || ra.bottom <= rb.top
                            || rb.bottom <= ra.top;
                        assert!(apart || nested, "{a:?} {b:?}");
                    }
                }
                if let Content::Open(_) = content {
                    let edit = edit_rect(&layout, RailHit::Input, scale(17, dpi), dpi).unwrap();
                    let pt = POINT {
                        x: edit.left,
                        y: edit.top,
                    };
                    assert_eq!(layout.hit(pt), Some(Hit::Rail(RailHit::Input)));
                    assert!(contains(rect(0, 0, layout.width, layout.height), pt));
                }
            }
        }
    }

    #[test]
    fn a_board_with_projects_shows_the_rail_card() {
        let board = Board {
            rail: open(&["A"], true),
            ..Default::default()
        };
        assert_eq!(board.current(), Some(Card::Rail));
        assert!(board.content(Card::Rail).rail.is_some());
    }
}

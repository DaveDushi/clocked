//! The Projects rail: a tab at the screen edge that opens into the list of
//! projects. The native windows handle input and drawing.
//!
//! The rail never touches the database. A click becomes a [`RailAction`] for the
//! main window, which answers with a new [`View`].

use std::time::Duration;

use chrono::{DateTime, Local, Timelike};

use super::prefs::{RailPrefs, RingStyle, ShowName};
use super::Hit;
use crate::clock;
use crate::desktop::format_duration;
use crate::palette::{parse_hex, AMBER, BLUE, GREEN};
use crate::projects::{Project, Today, View};
#[cfg(windows)]
use crate::ui::gdi::scale;
#[cfg(windows)]
use windows::Win32::Foundation::{POINT, RECT};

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
#[cfg(windows)]
pub(super) const STRIP_H: i32 = 34;

/// Something the main window has to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RailAction {
    Switch(Option<String>),
    /// Switch to the project with this name, adding it if needed.
    Choose(String),
    /// Finish or hide a project.
    Remove(String),
    Since(i64),
    UndoSwitch(Option<String>),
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
    pub(crate) name: String,
    pub(crate) color: u32,
    pub(crate) active: bool,
    /// Worked today, or blank.
    pub(crate) time: String,
    /// Its finish or hide button is out.
    pub(crate) menu: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Open {
    pub(crate) title: String,
    pub(crate) tracking: bool,
    pub(crate) paused: bool,
    pub(crate) manual: bool,
    pub(crate) total: String,
    pub(crate) several_scopes: bool,
    pub(crate) pinned: bool,
    /// The part of the list in view, starting at `first` of `total`.
    pub(crate) rows: Vec<Row>,
    pub(crate) first: usize,
    pub(crate) count: usize,
    pub(crate) slots: usize,
    pub(crate) selected: Option<usize>,
    /// Shown when there are no rows.
    pub(crate) note: &'static str,
    pub(crate) remove_label: &'static str,
    pub(crate) no_project: bool,
    pub(crate) start: Option<StartRow>,
    pub(crate) hotkey: bool,
    pub(crate) strip: Option<Strip>,
    pub(crate) placeholder: &'static str,
    pub(crate) typing: bool,
}

/// The start time in the active row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StartRow {
    pub(crate) label: String,
    pub(crate) earlier: bool,
    pub(crate) later: bool,
    pub(crate) typing: bool,
}

/// The ring inside the one for the hour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inner {
    /// 1 to 60.
    Seconds(u32),
    /// Minutes worked today and the daily goal.
    Goal(i64, i64),
}

impl Inner {
    /// How much of it is filled, up to 1.
    pub fn turn(self) -> f32 {
        match self {
            Self::Seconds(second) => second as f32 / 60.0,
            Self::Goal(worked, goal) => (worked as f32 / goal as f32).min(1.0),
        }
    }

    pub fn color(self) -> u32 {
        match self {
            Self::Seconds(_) => GREEN,
            Self::Goal(..) => BLUE,
        }
    }
}

/// What to draw, compared to decide whether to redraw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Pill {
        /// Today's minutes, on the project if there is one. `None` shows the
        /// clocked icon instead.
        minutes: Option<i64>,
        inner: Option<Inner>,
        name: Option<String>,
        /// Not tracking: everything is grey and the rings are empty.
        grey: bool,
    },
    Peek {
        name: String,
        color: u32,
    },
    Open(Box<OpenContent>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenContent(pub(crate) Open);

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
    pub manual: bool,
    /// Ctrl+Alt+P is ours.
    pub hotkey: bool,
    pub open: bool,
    pub pinned: bool,
    pub prefs: RailPrefs,
    pub today: Today,
    /// The daily goal in minutes, or 0.
    pub goal: i64,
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
    #[cfg(windows)]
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
            Some(start) if start.previous == project => RailAction::UndoSwitch(project),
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

    #[cfg(windows)]
    pub(super) fn needs_seconds(&self) -> bool {
        self.strip.is_some()
            || self.start.is_some()
            || self.peek.is_some()
            || (!self.open
                && (self.naming.is_some()
                    || (self.tracking && self.prefs.ring == RingStyle::Seconds)))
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
            if let (Some(_), Some(project)) = (self.peek, active) {
                return Some(Content::Peek {
                    name: project.name.clone(),
                    color: parse_hex(&project.color).unwrap_or(AMBER),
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
                minutes: (self.prefs.ring != RingStyle::Off).then_some(minutes),
                inner: match self.prefs.ring {
                    RingStyle::Seconds if self.tracking => {
                        Some(Inner::Seconds(Local::now().second() + 1))
                    }
                    RingStyle::Seconds => Some(Inner::Seconds(0)),
                    RingStyle::Goal if self.goal > 0 => {
                        Some(Inner::Goal(self.today.total, self.goal))
                    }
                    _ => None,
                },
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
            manual: self.manual,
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
        if !self.open || self.typing_start {
            return;
        }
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

    #[cfg(windows)]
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

    #[cfg(windows)]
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

pub(crate) fn heading(open: &Open) -> String {
    if open.several_scopes {
        format!("{} ▾", open.title)
    } else {
        open.title.clone()
    }
}

pub(crate) fn status(open: &Open) -> String {
    let state = match (open.tracking, open.paused) {
        (true, _) if open.manual => "Clocked in",
        (false, _) if open.manual => "Clocked out",
        (true, _) => "Tracking",
        (false, true) => "Paused",
        (false, false) => "Not tracking",
    };
    format!("{state} · {}", open.total)
}

#[cfg(test)]
mod tests {
    use super::super::{Board, Card};
    use super::*;
    #[cfg(windows)]
    use crate::edge::win::paint::{edit_rect, layout, rect};
    #[cfg(windows)]
    use crate::edge::win::Fonts;
    #[cfg(windows)]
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

    #[test]
    fn manual_status_follows_the_clock() {
        let mut rail = open(&["A"], true);
        rail.manual = true;
        rail.tracking = true;
        assert!(status(&open_content(&rail)).starts_with("Clocked in"));
        rail.tracking = false;
        assert!(status(&open_content(&rail)).starts_with("Clocked out"));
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
        let pill = |minutes, name: Option<&str>, grey| (minutes, name.map(String::from), grey);
        let shown = |rail: &Rail| match rail.content() {
            Some(Content::Pill {
                minutes,
                inner: None,
                name,
                grey,
            }) => (minutes, name, grey),
            other => panic!("not a pill: {other:?}"),
        };
        assert_eq!(shown(&rail), pill(Some(130), Some("Acme"), false));
        rail.tracking = false;
        assert_eq!(shown(&rail), pill(Some(130), Some("Acme"), true));

        // Without a project it is all of today's time.
        let mut idle = rail.view.clone().unwrap();
        idle.active = None;
        rail.prefs.name = ShowName::Switching;
        assert_eq!(shown(&rail), pill(Some(130), None, true));
        rail.set_view(Some(idle.clone()));
        assert_eq!(shown(&rail), pill(Some(200), Some("Today"), true));
        rail.age(NAME_TIME, None, false);
        assert_eq!(shown(&rail), pill(Some(200), None, true));
        // The same project again is not a switch.
        rail.set_view(Some(idle));
        assert_eq!(shown(&rail), pill(Some(200), None, true));

        rail.prefs = RailPrefs {
            ring: RingStyle::Off,
            name: ShowName::Never,
            ..Default::default()
        };
        assert_eq!(shown(&rail), pill(None, None, true));
    }

    #[cfg(windows)]
    #[test]
    fn switching_names_only_age_while_collapsed() {
        let mut rail = rail(&["A"], true);
        rail.set_view(Some(view(&["B"], true)));
        assert!(rail.needs_seconds());
        rail.expand();
        assert!(!rail.needs_seconds());
        rail.collapse();
        assert!(rail.needs_seconds());
        rail.age(NAME_TIME, None, false);
        assert!(!rail.needs_seconds());
    }

    #[test]
    fn the_second_ring_follows_the_choice() {
        let mut rail = rail(&["Acme"], true);
        rail.today.total = 240;
        rail.goal = 480;
        let inner = |rail: &Rail| match rail.content() {
            Some(Content::Pill { inner, .. }) => inner,
            other => panic!("not a pill: {other:?}"),
        };
        assert_eq!(inner(&rail), None);

        rail.prefs.ring = RingStyle::Goal;
        assert_eq!(inner(&rail), Some(Inner::Goal(240, 480)));
        assert_eq!(Inner::Goal(240, 480).turn(), 0.5);
        assert_eq!(Inner::Goal(600, 480).turn(), 1.0);
        rail.goal = 0;
        assert_eq!(inner(&rail), None);

        rail.prefs.ring = RingStyle::Seconds;
        assert!(matches!(inner(&rail), Some(Inner::Seconds(1..=60))));
        rail.tracking = false;
        assert_eq!(inner(&rail), Some(Inner::Seconds(0)));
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
        assert_eq!(rail.click(RailHit::Row(0)), switch_to("a"));
        assert_eq!(
            rail.click(RailHit::Row(1)),
            Some(RailAction::UndoSwitch(Some("b".into())))
        );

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
    fn scrolling_cannot_hide_a_start_being_edited_or_move_a_closed_list() {
        let names: Vec<String> = (0..12).map(|i| format!("P{i:02}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut rail = rail(&names, true);
        rail.scroll(3);
        rail.expand();
        assert_eq!(open_content(&rail).first, 0);

        rail.set_start(Some(Start::new(Some("p00"), None, at(14, 43))));
        rail.typing = true;
        rail.typing_start = true;
        rail.scroll(5);
        let content = open_content(&rail);
        assert_eq!(content.first, 0);
        assert!(content.rows[0].active);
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
    #[cfg(windows)]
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

    #[cfg(windows)]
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
    #[cfg(windows)]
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

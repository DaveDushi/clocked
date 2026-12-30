//! Shared desktop tracking state machine.
//!
//! Native integrations translate OS events into these methods and execute the
//! returned [`Effect`] values. The question on screen, if any, is the one
//! [`Prompt`] owned here: the UI layers draw it and report the answer with the
//! prompt's id, so an answer to a question that is no longer open does nothing.

use chrono::{DateTime, Local, NaiveDate, Utc};
use rusqlite::Connection;
use std::time::Duration;

use crate::config::{ClockIn, Config};
use crate::engine::{self, IdleDecision, OpenDecision};
use crate::inactivity::InactivityPolicy;
use crate::working_hours::WorkingHours;

#[cfg(any(windows, target_os = "macos", test))]
pub const POLICY_INTERVAL: Duration = Duration::from_secs(5);
/// While the idle countdown is up, so that input takes it down promptly.
#[cfg(any(windows, target_os = "macos", test))]
pub const COUNTDOWN_INTERVAL: Duration = Duration::from_secs(1);

// Windows only guarantees a few seconds after WM_QUERYENDSESSION.
const SHUTDOWN_SYNC_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Sync,
    Notify(String),
    /// [`DesktopState::prompt`] now returns something else, possibly nothing.
    PromptChanged,
    /// Tracking stops at `deadline` unless input returns first.
    IdleWarning {
        deadline: DateTime<Utc>,
    },
    ClearIdleWarning,
}

/// A stretch of time away from the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gap {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

/// Slack for an idle reading that is rounded down to whole seconds.
const INPUT_MARGIN_SECS: i64 = 2;

impl Gap {
    fn minutes(&self) -> i64 {
        ((self.end - self.start).num_seconds().max(0) + 30) / 60
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    /// "Are you working?" outside working hours. Nothing is tracked until the
    /// answer. `away` is set when the user came back from idle.
    AfterHours {
        asked_at: DateTime<Utc>,
        away: Option<Gap>,
    },
    /// Manual return. The gap ends when the question was first asked.
    StillWorking { gap: Gap },
    /// "Count the time you were away?" Tracking has already resumed.
    Reclaim { gap: Gap },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prompt {
    pub id: u64,
    pub kind: PromptKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptAnswer {
    /// Working since the question was asked.
    SinceAsked,
    /// After hours: working from this moment.
    FromNow,
    /// Working, and the time away counts too.
    CountAway,
    NotWorking,
    /// Reclaim: the time away was worked.
    Count,
    LeaveOut,
}

/// What a UI layer shows for a prompt. The first option is the primary one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptText {
    pub title: String,
    pub options: Vec<(PromptAnswer, String)>,
}

impl Prompt {
    pub fn text(&self) -> PromptText {
        let clock = |at: DateTime<Utc>| crate::clock::time(at.with_timezone(&Local));
        match self.kind {
            PromptKind::StillWorking { gap } => PromptText {
                title: "Are you still working?".into(),
                options: vec![
                    (
                        PromptAnswer::SinceAsked,
                        format!("Yes, since {}", clock(gap.end)),
                    ),
                    (
                        PromptAnswer::CountAway,
                        format!("Yes, count the {} min", gap.minutes().max(1)),
                    ),
                    (PromptAnswer::NotWorking, "Not working".into()),
                ],
            },
            PromptKind::Reclaim { gap } => PromptText {
                title: format!(
                    "Were you working {}?",
                    crate::clock::range(
                        gap.start.with_timezone(&Local),
                        gap.end.with_timezone(&Local)
                    )
                ),
                options: vec![
                    (PromptAnswer::Count, "Count it".into()),
                    (PromptAnswer::LeaveOut, "Leave it out".into()),
                ],
            },
            PromptKind::AfterHours {
                away: Some(gap), ..
            } => PromptText {
                title: "Are you still working?".into(),
                options: vec![
                    (
                        PromptAnswer::CountAway,
                        format!("Yes, count the {} min", gap.minutes()),
                    ),
                    (PromptAnswer::FromNow, "From now".into()),
                    (PromptAnswer::NotWorking, "Not working".into()),
                ],
            },
            PromptKind::AfterHours {
                asked_at,
                away: None,
            } => PromptText {
                title: "Are you working?".into(),
                options: vec![
                    (
                        PromptAnswer::SinceAsked,
                        format!("Yes, since {}", clock(asked_at)),
                    ),
                    (PromptAnswer::FromNow, "From now".into()),
                    (PromptAnswer::NotWorking, "Not working".into()),
                ],
            },
        }
    }

    /// The answer that closing a native dialog without choosing stands for.
    #[cfg(any(windows, target_os = "linux", test))]
    pub fn dismissed_answer(&self) -> PromptAnswer {
        match self.kind {
            PromptKind::AfterHours { .. } | PromptKind::StillWorking { .. } => {
                PromptAnswer::NotWorking
            }
            PromptKind::Reclaim { .. } => PromptAnswer::LeaveOut,
        }
    }

    fn accepts(&self, answer: PromptAnswer) -> bool {
        match self.kind {
            PromptKind::StillWorking { .. } => matches!(
                answer,
                PromptAnswer::SinceAsked | PromptAnswer::CountAway | PromptAnswer::NotWorking
            ),
            PromptKind::AfterHours { away, .. } => match answer {
                PromptAnswer::SinceAsked | PromptAnswer::FromNow | PromptAnswer::NotWorking => true,
                PromptAnswer::CountAway => away.is_some(),
                PromptAnswer::Count | PromptAnswer::LeaveOut => false,
            },
            PromptKind::Reclaim { .. } => {
                matches!(answer, PromptAnswer::Count | PromptAnswer::LeaveOut)
            }
        }
    }

    pub(crate) fn decides_start(&self) -> bool {
        !matches!(self.kind, PromptKind::Reclaim { .. })
    }
}

/// One-line idle warning for notifications, which cannot count down.
#[cfg(any(windows, target_os = "linux"))]
pub fn idle_warning_text(deadline: DateTime<Utc>) -> String {
    let secs = (deadline - Utc::now()).num_seconds().max(1) as u64;
    format!(
        "No activity. Clocking out in about {} min unless you return.",
        secs.div_ceil(60)
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ManualClock {
    Off,
    Working,
    Away {
        start: DateTime<Utc>,
        confirmed: bool,
    },
}

/// Whether the session a crash left open is out of the way.
enum Recovery {
    Clear,
    Owed,
    /// It just was closed, with whether tracking should start now.
    Done(bool),
}

pub struct DesktopState {
    /// Closing the session a crash left open has failed so far. It must not be
    /// stamped with a newer time. Holds whether to start tracking once it is closed.
    recovery_owed: Option<bool>,
    manual: ManualClock,
    last_input: Option<DateTime<Utc>>,
    manual_wake: Option<DateTime<Utc>>,
    pub conn: Connection,
    pub config: Config,
    /// Tracking stopped because the user went idle; their next input resumes it.
    idle_out: bool,
    /// Last input before that, when a real session ended there.
    idle_since: Option<DateTime<Utc>>,
    idle_warning: Option<DateTime<Utc>>,
    paused: bool,
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    ended_for_shutdown: bool,
    prompt: Option<Prompt>,
    /// Edge cards can wait through another idle cycle. Keep older gaps answerable.
    pending_gaps: Option<std::collections::VecDeque<Prompt>>,
    waiting_for_open: bool,
    /// Bound a late "since" answer at the first idle, lock or sleep.
    prompt_end: Option<DateTime<Utc>>,
    /// Clock-in reason to record if the clock-in prompt is accepted.
    prompt_reason: &'static str,
    next_prompt_id: u64,
    after_hours_answer: Option<bool>,
    after_hours_date: Option<NaiveDate>,
    managed_hours: Option<WorkingHours>,
    /// When the timer last started a sync. Other syncs do not count.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    periodic_sync_at: Option<std::time::Instant>,
}

fn effective_hours(
    managed: Option<&WorkingHours>,
    config: &Config,
    now: DateTime<Local>,
) -> Option<bool> {
    match managed {
        Some(schedule) => schedule.contains(now),
        None => config.within_working_hours(now),
    }
}

fn call_can_matter(
    policy: InactivityPolicy,
    idle_secs: u64,
    idle_out: bool,
    start_prompt: bool,
    clocked_in: impl FnOnce() -> bool,
) -> bool {
    policy.timeout_secs > 0
        && idle_secs >= policy.timeout_secs.saturating_sub(policy.warning_secs)
        // Before the timeout a call holds back the warning however long it lasts.
        && (idle_secs < policy.timeout_secs || idle_secs < engine::MEDIA_PRESENCE_MAX_SECS)
        && (idle_out || start_prompt || clocked_in())
}

impl DesktopState {
    pub fn new() -> Self {
        let conn = crate::db::open().expect("open database");
        let config = Config::load();
        crate::sync::settle_account(&conn, &config);
        Self::from_parts(conn, config)
    }

    fn from_parts(conn: Connection, config: Config) -> Self {
        Self {
            conn,
            config,
            recovery_owed: None,
            manual: ManualClock::Off,
            last_input: None,
            manual_wake: None,
            idle_out: false,
            idle_since: None,
            idle_warning: None,
            paused: false,
            ended_for_shutdown: false,
            prompt: None,
            pending_gaps: None,
            waiting_for_open: false,
            prompt_end: None,
            prompt_reason: "",
            next_prompt_id: 1,
            after_hours_answer: None,
            after_hours_date: None,
            managed_hours: None,
            periodic_sync_at: None,
        }
    }

    pub fn startup(&mut self, should_open: bool) -> Vec<Effect> {
        let now = Utc::now();
        if let Err(e) = crate::db::recover_crashed(&self.conn, now) {
            crate::logln!("crash recovery failed: {e}");
            self.recovery_owed = Some(should_open);
            return Vec::new();
        }
        self.refresh_hours();
        self.begin(should_open)
    }

    fn begin(&mut self, should_open: bool) -> Vec<Effect> {
        let _ = crate::db::heartbeat(&self.conn, Utc::now());
        let mut effects = if should_open {
            self.open_with_current_hours("start")
        } else {
            Vec::new()
        };
        if !effects.contains(&Effect::Sync) {
            effects.push(Effect::Sync);
        }
        effects
    }

    fn retry_recovery(&mut self) -> Recovery {
        let Some(should_open) = self.recovery_owed else {
            return Recovery::Clear;
        };
        // Tried every few seconds, so only the first failure is logged.
        if crate::db::recover_crashed(&self.conn, Utc::now()).is_err() {
            return Recovery::Owed;
        }
        crate::logln!("crash recovery succeeded after a retry");
        self.recovery_owed = None;
        // The mode may have changed while the old session still counted as running.
        self.manual = ManualClock::Off;
        Recovery::Done(should_open)
    }

    fn recovery_blocks(&mut self, action: &str) -> bool {
        let blocked = matches!(self.retry_recovery(), Recovery::Owed);
        if blocked {
            crate::logln!("{action} skipped: crash recovery has not succeeded yet");
        }
        blocked
    }

    /// A late recovery must not start tracking after the user stopped or left.
    fn stay_closed_after_recovery(&mut self) {
        self.recovery_owed = self.recovery_owed.map(|_| false);
    }

    pub fn is_manual(&self) -> bool {
        self.config.clock_in == ClockIn::Manual
    }

    pub fn is_clocked_in(&self) -> bool {
        matches!(crate::db::open_session_start(&self.conn), Ok(Some(_)))
    }

    #[cfg(any(windows, target_os = "macos", test))]
    pub fn is_paused(&self) -> bool {
        self.paused
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub fn session_started_local(&self) -> Option<DateTime<Local>> {
        crate::db::open_session_start(&self.conn)
            .ok()
            .flatten()
            .map(|dt| dt.with_timezone(&Local))
    }

    pub fn status_line(&self) -> String {
        if self.paused {
            return "Paused".to_string();
        }
        let start = crate::db::open_session_start(&self.conn);
        if self.is_manual() {
            return match start {
                Ok(Some(start)) => format!(
                    "Clocked in since {}",
                    crate::clock::time(start.with_timezone(&Local))
                ),
                _ => "Clocked out".into(),
            };
        }
        match start {
            Ok(Some(start)) => format!(
                "Tracking · since {}",
                crate::clock::time(start.with_timezone(&Local))
            ),
            _ => "Not tracking".to_string(),
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    pub fn today_line(&self) -> String {
        let secs = crate::db::today_total_secs(&self.conn, Utc::now()).unwrap_or(0);
        let worked = format_duration(secs);
        let target = self.config.target_hours;
        if target > 0.0 {
            let mark = if secs as f64 >= target * 3600.0 {
                " ✓"
            } else {
                ""
            };
            format!("Today  {worked} / {}{mark}", format_hours(target))
        } else {
            format!("Today  {worked}")
        }
    }

    /// The daily goal in minutes, or 0 without one.
    #[cfg(any(windows, target_os = "macos"))]
    pub fn goal_minutes(&self) -> i64 {
        (self.config.target_hours * 60.0).max(0.0).round() as i64
    }

    #[cfg(any(windows, target_os = "macos", test))]
    pub fn keep_questions_until_answered(&mut self) {
        self.pending_gaps = Some(Default::default());
    }

    /// The question waiting for an answer, if any.
    pub fn prompt(&self) -> Option<&Prompt> {
        self.prompt.as_ref()
    }

    /// A clock-in decision takes priority over a past gap.
    fn ask(&mut self, kind: PromptKind) -> Effect {
        let mut next = Prompt {
            id: self.next_prompt_id,
            kind,
        };
        self.next_prompt_id += 1;
        if let (Some(queue), Some(current)) = (&mut self.pending_gaps, self.prompt) {
            if !next.decides_start() {
                queue.push_back(next);
                next = current;
            } else if !current.decides_start() {
                queue.push_front(current);
            }
        }
        self.prompt = Some(next);
        Effect::PromptChanged
    }

    fn clear_prompt(&mut self) -> Option<Effect> {
        self.prompt.take()?;
        self.prompt_end = None;
        self.prompt = self.pending_gaps.as_mut().and_then(|q| q.pop_front());
        Some(Effect::PromptChanged)
    }

    fn clear_start_prompt(&mut self) -> Option<Effect> {
        if !self.start_prompt_open() {
            return None;
        }
        self.clear_prompt()
    }

    /// Convert the prior stretch to a separate question without moving the new session.
    fn workday_prompt(&mut self, at: DateTime<Utc>) -> Option<Effect> {
        let PromptKind::AfterHours { asked_at, away } = self.prompt?.kind else {
            return None;
        };
        if self.pending_gaps.is_none() {
            return self.clear_prompt();
        }
        let start = away.map_or(asked_at, |gap| gap.start);
        let end = self.prompt_end.take().unwrap_or(at).min(at);
        if (end - start).num_seconds() < 60 {
            return self.clear_prompt();
        }
        self.prompt = None;
        Some(self.ask(PromptKind::Reclaim {
            gap: Gap { start, end },
        }))
    }

    fn after_hours_prompt_open(&self) -> bool {
        matches!(
            self.prompt.map(|p| p.kind),
            Some(PromptKind::AfterHours { .. })
        )
    }

    fn start_prompt_open(&self) -> bool {
        self.prompt.is_some_and(|prompt| prompt.decides_start())
    }

    fn clear_idle_warning(&mut self) -> Option<Effect> {
        self.idle_warning.take().map(|_| Effect::ClearIdleWarning)
    }

    fn ask_after_hours(&mut self, reason: &'static str, away: Option<Gap>) -> Effect {
        self.prompt_reason = reason;
        self.ask(PromptKind::AfterHours {
            asked_at: Utc::now(),
            away,
        })
    }

    fn set_after_hours_answer(&mut self, working: bool) {
        self.after_hours_answer = Some(working);
        self.after_hours_date = Some(Local::now().date_naive());
    }

    fn clear_after_hours_answer(&mut self) {
        self.after_hours_answer = None;
        self.after_hours_date = None;
    }

    fn decide_open_at(&mut self, now: DateTime<Local>) -> OpenDecision {
        if self.after_hours_date != Some(now.date_naive()) {
            self.after_hours_answer = None;
        }
        engine::decide_open(self.within_working_hours(now), self.after_hours_answer)
    }

    pub fn wake(&mut self, reason: &'static str) -> Vec<Effect> {
        crate::live::wake(reason);
        crate::projects::request_refresh();
        let mut effects = self.open_event(reason);
        if !effects.contains(&Effect::Sync) {
            effects.push(Effect::Sync);
        }
        effects
    }

    pub fn open_event(&mut self, reason: &'static str) -> Vec<Effect> {
        if self.recovery_blocks("open") {
            self.recovery_owed = Some(true);
            return Vec::new();
        }
        self.refresh_hours();
        self.open_with_current_hours(reason)
    }

    fn open_with_current_hours(&mut self, reason: &'static str) -> Vec<Effect> {
        if self.paused {
            self.paused = false;
            crate::logln!("resumed (open)");
        }
        self.waiting_for_open = false;
        if self.is_manual() {
            let now = Utc::now();
            if reason == "resume" {
                if matches!(self.manual, ManualClock::Away { .. }) && !self.start_prompt_open() {
                    self.manual_wake.get_or_insert(now);
                }
                return Vec::new();
            }
            self.manual_wake = None;
            return self.manual_return(reason, now);
        }
        match self.decide_open_at(Local::now()) {
            OpenDecision::ClockIn => {
                self.clear_after_hours_answer();
                let at = Utc::now();
                self.clock_in_at(reason, at);
                self.workday_prompt(at)
                    .into_iter()
                    .chain([Effect::Sync])
                    .collect()
            }
            OpenDecision::ClockInAfterHours => {
                self.clock_in(reason);
                vec![Effect::Sync]
            }
            OpenDecision::Skip => Vec::new(),
            // Wake and unlock both open the computer: the first question stands.
            OpenDecision::Prompt if self.is_clocked_in() || self.after_hours_prompt_open() => {
                Vec::new()
            }
            OpenDecision::Prompt => vec![self.ask_after_hours(reason, None)],
        }
    }

    fn still_working_gap(&self) -> Option<Gap> {
        match self.prompt?.kind {
            PromptKind::StillWorking { gap } => Some(gap),
            _ => None,
        }
    }

    fn retire_return(&mut self, gap: Gap, left: DateTime<Utc>, explicit_start: bool) -> Effect {
        self.clear_prompt();
        // A maintenance wake can show a question nobody saw. The idle reading is in
        // whole seconds, so input has to land clearly after the question to count.
        let seen_after = gap.end + chrono::Duration::seconds(INPUT_MARGIN_SECS);
        if explicit_start || self.last_input.is_some_and(|input| input > seen_after) {
            self.manual = ManualClock::Away {
                start: left,
                confirmed: false,
            };
            if self.pending_gaps.is_some() {
                for gap in [
                    gap,
                    Gap {
                        start: gap.end,
                        end: left,
                    },
                ] {
                    if (gap.end - gap.start).num_seconds() >= 60 {
                        self.ask(PromptKind::Reclaim { gap });
                    }
                }
            }
        }
        Effect::PromptChanged
    }

    fn manual_return(&mut self, reason: &'static str, end: DateTime<Utc>) -> Vec<Effect> {
        let ManualClock::Away { start, confirmed } = self.manual else {
            return Vec::new();
        };
        if self.start_prompt_open() {
            return Vec::new();
        }
        self.idle_out = false;
        self.idle_since = None;
        let seconds = (end - start).num_seconds();
        if confirmed && seconds < engine::RECLAIM_MIN_SECS {
            self.clock_in_at(reason, end);
            vec![Effect::Sync]
        } else if seconds > engine::RECLAIM_MAX_SECS {
            self.manual = ManualClock::Off;
            Vec::new()
        } else {
            self.prompt_reason = reason;
            vec![self.ask(PromptKind::StillWorking {
                gap: Gap { start, end },
            })]
        }
    }

    fn refresh_hours(&mut self) {
        if !self.is_manual() {
            self.update_hours(crate::working_hours::cached(&self.conn, &self.config));
        }
    }

    fn update_hours(&mut self, managed: Option<WorkingHours>) {
        if managed != self.managed_hours {
            self.clear_after_hours_answer();
            self.managed_hours = managed;
        }
    }

    fn within_working_hours(&self, now: DateTime<Local>) -> Option<bool> {
        effective_hours(self.managed_hours.as_ref(), &self.config, now)
    }

    #[cfg(any(windows, target_os = "macos", test))]
    pub fn outside_working_hours(&self, now: DateTime<Local>) -> bool {
        let managed = crate::working_hours::cached(&self.conn, &self.config);
        effective_hours(managed.as_ref(), &self.config, now) == Some(false)
    }

    pub fn close_event(&mut self, reason: &'static str) -> Vec<Effect> {
        let now = Utc::now();
        // The key or click that locks the computer is newer than the last tick's reading.
        #[cfg(not(test))]
        self.note_input_at_close(now, crate::idle::idle_duration().as_secs());
        self.close_event_at(reason, now)
    }

    fn note_input_at_close(&mut self, now: DateTime<Utc>, idle_secs: u64) {
        if self.is_manual() {
            self.last_input = Some(now - chrono::Duration::seconds(idle_secs as i64));
        }
    }

    /// All native sleep notifications use the same close-and-upload sequence.
    /// The upload has already happened when this returns.
    pub fn prepare_for_suspend(&mut self) -> Vec<Effect> {
        let mut effects = self.close_event("suspend");
        effects.retain(|effect| *effect != Effect::Sync);
        if self.config.is_configured() {
            match crate::sync::before_suspend(&self.config) {
                Ok(n) => crate::logln!("synced {n} session(s) before suspend"),
                Err(e) => crate::logln!("suspend sync pending: {e}"),
            }
        }
        effects
    }

    pub fn close_event_at(&mut self, reason: &'static str, at: DateTime<Utc>) -> Vec<Effect> {
        self.stay_closed_after_recovery();
        self.ended_for_shutdown = false;
        self.clear_after_hours_answer();
        self.manual_wake = None;
        if self.manual == ManualClock::Working {
            self.manual = ManualClock::Away {
                start: at,
                confirmed: true,
            };
        }
        // Only opening the computer resumes tracking now, so typing a password on
        // the lock screen must not count as coming back from idle.
        self.idle_out = false;
        self.idle_since = None;
        let mut effects = Vec::new();
        if let Some(gap) = self.still_working_gap() {
            effects.push(self.retire_return(gap, at, false));
        } else if self.pending_gaps.is_none() {
            effects.extend(self.clear_prompt());
        } else if self.after_hours_prompt_open() {
            self.waiting_for_open = true;
            self.prompt_end.get_or_insert(at);
        }
        effects.extend(self.clear_idle_warning());
        if self.clock_out_at(reason, at) {
            effects.push(Effect::Sync);
        }
        effects
    }

    /// Answer the open prompt. An `id` that is no longer open, or an answer that
    /// does not fit the question, changes nothing.
    pub fn answer_prompt(&mut self, id: u64, answer: PromptAnswer) -> Vec<Effect> {
        let Some(prompt) = self
            .prompt
            .take_if(|prompt| prompt.id == id && prompt.accepts(answer))
        else {
            return Vec::new();
        };
        let end = self.prompt_end.take();
        self.prompt = self.pending_gaps.as_mut().and_then(|q| q.pop_front());
        let mut effects = vec![Effect::PromptChanged];
        match prompt.kind {
            PromptKind::Reclaim { gap } => {
                if answer == PromptAnswer::Count {
                    match crate::db::insert_closed(&self.conn, "reclaimed", gap.start, gap.end) {
                        Ok(_) => crate::logln!("reclaimed idle time ({} min)", gap.minutes()),
                        Err(e) => crate::logln!("reclaim error: {e}"),
                    }
                    effects.push(Effect::Sync);
                }
            }
            PromptKind::StillWorking { gap } => {
                if answer == PromptAnswer::NotWorking {
                    self.manual = ManualClock::Off;
                    return effects;
                }
                if answer == PromptAnswer::CountAway {
                    self.clock_in_at("reclaimed", gap.start);
                } else {
                    self.clock_in_at(self.prompt_reason, gap.end);
                }
                effects.push(Effect::Sync);
            }
            PromptKind::AfterHours { asked_at, away } => {
                self.refresh_hours();
                let in_hours =
                    engine::should_auto_accept_after_hours(self.within_working_hours(Local::now()));
                if answer == PromptAnswer::NotWorking && !in_hours {
                    self.set_after_hours_answer(false);
                    // Otherwise the next input would ask again.
                    self.idle_out = false;
                    self.idle_since = None;
                    crate::logln!("after-hours: user not working");
                    return effects;
                }
                self.set_after_hours_answer(true);
                match (answer, away) {
                    (PromptAnswer::CountAway, Some(gap)) => {
                        self.accept_start("reclaimed", gap.start, end);
                        crate::logln!("after-hours: counted away time");
                    }
                    (PromptAnswer::SinceAsked, _) => {
                        self.accept_start(self.prompt_reason, asked_at, end)
                    }
                    _ => self.clock_in(self.prompt_reason),
                }
                effects.push(Effect::Sync);
            }
        }
        effects
    }

    fn accept_start(
        &mut self,
        reason: &'static str,
        start: DateTime<Utc>,
        end: Option<DateTime<Utc>>,
    ) {
        if let Some(end) = end {
            if let Err(e) = crate::db::insert_closed(&self.conn, reason, start, end) {
                crate::logln!("before lock: {e}");
            }
            self.clock_in(reason);
        } else {
            self.clock_in_at(reason, start);
        }
    }

    #[cfg(test)]
    fn maybe_enter_working_hours(&mut self) -> Vec<Effect> {
        self.refresh_policies();
        self.enter_working_hours()
    }

    /// Start tracking when working hours begin while the after-hours prompt is
    /// open or was answered "not working".
    fn enter_working_hours(&mut self) -> Vec<Effect> {
        if self.is_manual() || self.waiting_for_open {
            return Vec::new();
        }
        let within = self.within_working_hours(Local::now());
        if !engine::should_auto_accept_after_hours(within) {
            return Vec::new();
        }
        let at = Utc::now();
        let mut effects = Vec::from_iter(self.workday_prompt(at));
        if self.paused || self.is_clocked_in() {
            return effects;
        }
        let reason = if !effects.is_empty() {
            self.prompt_reason
        } else if self.after_hours_answer == Some(false) {
            "schedule"
        } else {
            return effects;
        };
        self.clear_after_hours_answer();
        crate::logln!("after-hours: auto clock-in ({reason}; now within working hours)");
        self.clock_in_at(reason, at);
        effects.push(Effect::Sync);
        effects
    }

    /// Once a minute: record that the app is alive, then re-check the policies.
    pub fn heartbeat(&mut self) -> Vec<Effect> {
        let policy = self.refresh_policies();
        let mut effects = self.alive();
        effects.extend(self.check_policies(policy));
        effects
    }

    fn alive(&mut self) -> Vec<Effect> {
        match self.retry_recovery() {
            Recovery::Clear => {
                let _ = crate::db::heartbeat(&self.conn, Utc::now());
                Vec::new()
            }
            // The last heartbeat before the crash is where that session ends.
            Recovery::Owed => Vec::new(),
            Recovery::Done(should_open) => self.begin(should_open),
        }
    }

    /// Every few seconds: working hours starting, going idle, and coming back.
    pub fn policy_tick(&mut self) -> Vec<Effect> {
        let policy = self.refresh_policies();
        self.check_policies(policy)
    }

    fn check_policies(&mut self, policy: InactivityPolicy) -> Vec<Effect> {
        let mut effects = match self.retry_recovery() {
            Recovery::Clear => Vec::new(),
            Recovery::Owed => return Vec::new(),
            Recovery::Done(should_open) => self.begin(should_open),
        };
        crate::sync::settle_account(&self.conn, &self.config);
        effects.extend(self.enter_working_hours());
        effects.extend(self.check_idle(policy));
        effects
    }

    /// How long until [`Self::policy_tick`] is due again.
    #[cfg(any(windows, target_os = "macos", test))]
    pub fn policy_interval(&self) -> Duration {
        if self.idle_warning.is_some() {
            COUNTDOWN_INTERVAL
        } else {
            POLICY_INTERVAL
        }
    }

    /// Whether the sync timer has a reason to sync now.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn periodic_sync_due(&mut self) -> bool {
        let pending = crate::sync::refresh_requested()
            || crate::db::has_unsynced(&self.conn).unwrap_or(true)
            || crate::projects::has_unsent(&self.conn).unwrap_or(true);
        let due = crate::sync::periodic_due(
            crate::live::connected(),
            self.is_clocked_in(),
            crate::idle::idle_duration().as_secs(),
            pending,
            self.periodic_sync_at.map(|at| at.elapsed()),
        );
        if due {
            self.periodic_sync_at = Some(std::time::Instant::now());
        }
        due
    }

    fn refresh_policies(&mut self) -> InactivityPolicy {
        let policies = crate::managed::read(&self.conn, &self.config);
        if !self.is_manual() && !self.waiting_for_open {
            self.update_hours(policies.hours);
        }
        policies.inactivity.unwrap_or(InactivityPolicy {
            timeout_secs: self.config.idle_timeout_secs,
            warning_secs: engine::IDLE_WARN_LEAD_SECS,
        })
    }

    fn check_idle(&mut self, policy: InactivityPolicy) -> Vec<Effect> {
        let idle_secs = crate::idle::idle_duration().as_secs();
        let matters = call_can_matter(
            policy,
            idle_secs,
            self.idle_out,
            self.start_prompt_open(),
            || self.is_clocked_in(),
        );
        self.check_idle_policy(policy, idle_secs, matters && crate::media::in_use())
    }

    #[cfg(test)]
    fn check_idle_with(&mut self, idle_secs: u64, in_call: bool) -> Vec<Effect> {
        let policy = self.refresh_policies();
        self.check_idle_policy(policy, idle_secs, in_call)
    }

    fn check_idle_policy(
        &mut self,
        policy: InactivityPolicy,
        idle_secs: u64,
        in_call: bool,
    ) -> Vec<Effect> {
        let last_input = Utc::now() - chrono::Duration::seconds(idle_secs as i64);
        self.last_input = Some(last_input);
        if let Some(woke) = self.manual_wake {
            if last_input <= woke {
                return Vec::new();
            }
            self.manual_wake = None;
            return self.manual_return("resume", last_input);
        }
        let start_prompt = self.start_prompt_open();
        let session_start = crate::db::open_session_start(&self.conn).ok().flatten();
        let decision = engine::decide_idle(&engine::IdleParams {
            paused: self.paused,
            timeout_secs: policy.timeout_secs,
            warning_secs: policy.warning_secs,
            idle_secs,
            in_call,
            clocked_in: session_start.is_some(),
            // The answer decides whether input resumes tracking.
            idle_out: self.idle_out && !start_prompt,
            idle_since_secs_ago: self
                .idle_since
                .map(|since| (Utc::now() - since).num_seconds()),
        });

        let mut effects = Vec::new();
        if let IdleDecision::Warn { secs_left } = decision {
            effects.extend(self.warn_idle(secs_left));
        } else {
            effects.extend(self.clear_idle_warning());
        }
        match decision {
            IdleDecision::Nothing if start_prompt => {
                let present = in_call && idle_secs < engine::MEDIA_PRESENCE_MAX_SECS;
                if policy.timeout_secs > 0 && idle_secs >= policy.timeout_secs && !present {
                    if let Some(gap) = self.still_working_gap() {
                        // An unlock without typing leaves the idle reading on the input
                        // from before the absence, so count from the question instead.
                        let unseen = (Utc::now() - gap.end.max(last_input)).num_seconds();
                        if unseen >= policy.timeout_secs as i64 {
                            effects.push(self.retire_return(gap, last_input, false));
                            self.idle_out = true;
                        }
                    } else if self.pending_gaps.is_some() {
                        self.prompt_end.get_or_insert_with(|| {
                            Utc::now() - chrono::Duration::seconds(idle_secs as i64)
                        });
                    } else {
                        // Nobody is there to answer. Ask again when they are.
                        effects.extend(self.clear_start_prompt());
                        self.idle_out = true;
                        self.idle_since = None;
                    }
                }
            }
            IdleDecision::Nothing | IdleDecision::Warn { .. } => {}
            IdleDecision::ClockOutIdle { backdate_secs } => {
                if let Some(start) = session_start {
                    effects.extend(self.clock_out_idle(backdate_secs, start));
                }
            }
            IdleDecision::ResumeFromCall => effects.extend(self.resume("call", false)),
            IdleDecision::ResumeActive => effects.extend(self.resume("active", false)),
            IdleDecision::ResumeAndReclaim => effects.extend(self.resume("active", true)),
        }
        effects
    }

    /// Announce the deadline once, and again only if a policy change moves it.
    fn warn_idle(&mut self, secs_left: u64) -> Option<Effect> {
        let deadline = Utc::now() + chrono::Duration::seconds(secs_left as i64);
        let unchanged = self
            .idle_warning
            .is_some_and(|known| (known - deadline).num_seconds().abs() <= 2);
        if unchanged {
            return None;
        }
        self.idle_warning = Some(deadline);
        Some(Effect::IdleWarning { deadline })
    }

    fn clock_out_idle(&mut self, backdate_secs: i64, session_start: DateTime<Utc>) -> Vec<Effect> {
        if self.recovery_blocks("idle clock out") {
            return Vec::new();
        }
        let last_input = Utc::now() - chrono::Duration::seconds(backdate_secs);
        let closed = match crate::db::clock_out(&self.conn, "idle", last_input) {
            Ok(crate::db::ClockOut::Closed) => {
                crate::logln!("clock out (idle {backdate_secs}s)");
                true
            }
            Ok(crate::db::ClockOut::DroppedEmpty) => {
                crate::logln!("ignored empty session (idle {backdate_secs}s)");
                false
            }
            Ok(crate::db::ClockOut::None) => return Vec::new(),
            Err(e) => {
                crate::logln!("idle clock_out error: {e}");
                return Vec::new();
            }
        };
        self.idle_out = true;
        self.idle_since = closed.then_some(last_input);
        if self.is_manual() {
            // Stale input can predate a dropped session and overlap recorded time.
            self.manual = ManualClock::Away {
                start: last_input.max(session_start),
                confirmed: true,
            };
        }
        let mut effects = Vec::new();
        if self.pending_gaps.is_none() {
            effects.extend(self.clear_prompt());
        }
        if closed {
            effects.push(Effect::Sync);
        }
        effects
    }

    /// Input (or a call) after an idle clock-out. In working hours tracking
    /// resumes at once and `reclaim` only asks about the gap. After hours nothing
    /// is tracked until the user answers.
    fn resume(&mut self, reason: &'static str, reclaim: bool) -> Vec<Effect> {
        if self.is_manual() {
            return self.manual_return(reason, Utc::now());
        }
        let now = Utc::now();
        let gap = self
            .idle_since
            .filter(|_| reclaim)
            .map(|start| Gap { start, end: now });
        match self.decide_open_at(Local::now()) {
            OpenDecision::ClockIn | OpenDecision::ClockInAfterHours => {
                self.clock_in_at(reason, now);
                let question = gap.map(|gap| self.ask(PromptKind::Reclaim { gap }));
                [Effect::Sync].into_iter().chain(question).collect()
            }
            OpenDecision::Skip => {
                self.idle_out = false;
                self.idle_since = None;
                Vec::new()
            }
            OpenDecision::Prompt => vec![self.ask_after_hours(reason, gap)],
        }
    }

    pub fn toggle_pause(&mut self) -> Vec<Effect> {
        self.toggle_shown(None)
    }

    /// Menus can stay open while an idle stop or a return changes the session.
    pub fn toggle_shown(&mut self, shown_clocked_in: Option<bool>) -> Vec<Effect> {
        if self.is_manual() {
            self.manual_wake = None;
            if let Some(shown) = shown_clocked_in {
                if shown != self.is_clocked_in() {
                    if !shown {
                        return Vec::new();
                    }
                    self.manual = ManualClock::Off;
                    self.idle_out = false;
                    self.idle_since = None;
                    return self.clear_start_prompt().into_iter().collect();
                }
            }
        }
        let now = Utc::now();
        let cleared = if let Some(gap) = self.still_working_gap() {
            Some(self.retire_return(gap, now, true))
        } else if let ManualClock::Away { start, .. } = self.manual {
            let seconds = (now - start).num_seconds();
            (engine::RECLAIM_MIN_SECS..=engine::RECLAIM_MAX_SECS)
                .contains(&seconds)
                .then(|| {
                    self.ask(PromptKind::Reclaim {
                        gap: Gap { start, end: now },
                    })
                })
        } else if self.pending_gaps.is_some() {
            self.clear_start_prompt()
        } else {
            self.clear_prompt()
        };
        let mut effects = Vec::from_iter(cleared);
        effects.extend(self.clear_idle_warning());
        self.idle_out = false;
        self.idle_since = None;
        if self.is_manual() {
            if self.is_clocked_in() {
                self.clock_out_at("manual", Utc::now());
                self.manual = ManualClock::Off;
            } else {
                self.clock_in_at("manual", now);
            }
        } else if self.is_clocked_in() {
            self.paused = true;
            self.stay_closed_after_recovery();
            self.clock_out_at("manual", Utc::now());
            crate::logln!("paused");
        } else {
            self.paused = false;
            self.set_after_hours_answer(true);
            self.clock_in("manual");
            crate::logln!("resumed");
        }
        effects.push(Effect::Sync);
        effects
    }

    pub fn begin_sync(&self, queue: &mut crate::sync::Queue) -> Result<(), &'static str> {
        if !self.config.is_configured() {
            return Err("Sign in first: click the clocked icon and choose Sign in.");
        }
        if !queue.begin() {
            return Err("Sync already in progress…");
        }
        Ok(())
    }

    pub fn shutdown_and_sync(&mut self, reason: &str) {
        if self.shutdown(reason) && self.config.is_configured() {
            match crate::sync::run_blocking(&self.config, SHUTDOWN_SYNC_TIMEOUT) {
                Ok(n) if n > 0 => crate::logln!("synced {n} item(s) before exit"),
                Ok(_) => {}
                Err(e) => crate::logln!("shutdown sync error: {e}"),
            }
        }
    }

    fn shutdown(&mut self, reason: &str) -> bool {
        self.ended_for_shutdown = self.clock_out_at(reason, Utc::now());
        self.ended_for_shutdown
    }

    #[cfg(any(windows, test))]
    pub fn shutdown_cancelled(&mut self) -> Vec<Effect> {
        if !std::mem::take(&mut self.ended_for_shutdown) {
            return Vec::new();
        }
        self.clock_in("resume");
        vec![Effect::Sync]
    }

    /// Read the saved settings again. The caller applies the returned effects.
    #[must_use]
    pub fn reload(&mut self) -> Vec<Effect> {
        let config = Config::load();
        crate::live::configure(&config);
        self.apply_config(config)
    }

    fn apply_config(&mut self, config: Config) -> Vec<Effect> {
        let changed = self.config.clock_in != config.clock_in;
        self.config = config;
        if !changed {
            return Vec::new();
        }
        self.paused = false;
        self.manual_wake = None;
        self.idle_out = false;
        self.idle_since = None;
        self.waiting_for_open = false;
        self.clear_after_hours_answer();
        let mut effects = Vec::from_iter(self.clear_start_prompt());
        self.manual = ManualClock::Off;
        if self.is_clocked_in() {
            if self.is_manual() {
                self.manual = ManualClock::Working;
            }
        } else if !self.is_manual() {
            effects.extend(self.open_event("resume"));
        }
        effects
    }

    /// Store the account a browser sign-in connected, keeping other settings.
    pub fn finish_sign_in(
        &mut self,
        result: Result<crate::signin::SignedIn, String>,
    ) -> Vec<Effect> {
        let signed_in = match result {
            Ok(signed_in) => signed_in,
            Err(e) => return vec![Effect::Notify(e)],
        };
        let mut config = Config::load();
        config.bearer_token = signed_in.token;
        config.worker_url = signed_in.worker_url;
        if let Err(e) = config.save() {
            crate::logln!("sign-in save error: {e}");
            return vec![Effect::Notify(format!("Could not save your sign-in: {e}"))];
        }
        crate::account::save(
            &self.conn,
            &config,
            &crate::account::AccountInfo {
                name: signed_in.name,
                email: signed_in.email.clone(),
            },
        );
        let mut effects = self.reload();
        crate::sync::settle_account(&self.conn, &self.config);
        effects.extend([
            Effect::Notify(format!("Signed in as {}.", signed_in.email)),
            Effect::Sync,
        ]);
        effects
    }

    fn clock_in(&mut self, reason: &str) {
        self.clock_in_at(reason, Utc::now());
    }

    fn clock_in_at(&mut self, reason: &str, at: DateTime<Utc>) {
        if self.paused || self.recovery_blocks("clock in") {
            return;
        }
        self.idle_out = false;
        self.idle_since = None;
        match crate::db::clock_in(&self.conn, reason, at) {
            Ok(true) => {
                if self.is_manual() {
                    self.manual = ManualClock::Working;
                }
                crate::logln!("clock in ({reason})");
            }
            Ok(false) => {}
            Err(e) => crate::logln!("clock_in error: {e}"),
        }
    }

    fn clock_out_at(&mut self, reason: &str, at: DateTime<Utc>) -> bool {
        if self.recovery_blocks("clock out") {
            return false;
        }
        match crate::db::clock_out(&self.conn, reason, at) {
            Ok(crate::db::ClockOut::Closed) => {
                crate::logln!("clock out ({reason})");
                true
            }
            Ok(crate::db::ClockOut::DroppedEmpty) => {
                crate::logln!("ignored empty session ({reason})");
                false
            }
            Ok(crate::db::ClockOut::None) => false,
            Err(e) => {
                crate::logln!("clock_out error: {e}");
                false
            }
        }
    }
}

pub(crate) fn format_duration(secs: i64) -> String {
    let seconds = secs.max(0);
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {minutes:02}m")
    } else {
        format!("{minutes}m")
    }
}

#[cfg(any(windows, target_os = "linux"))]
fn format_hours(hours: f64) -> String {
    if hours.fract().abs() < 1e-9 {
        format!("{}h", hours as i64)
    } else {
        format!("{hours:.1}h")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with(config: Config) -> DesktopState {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        DesktopState::from_parts(conn, config)
    }

    fn state_outside_working_hours() -> DesktopState {
        state_with(Config {
            // An empty interval is outside working hours on every day.
            work_start: "00:00".to_string(),
            work_end: "00:00".to_string(),
            work_days: ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            ..Config::default()
        })
    }

    /// Working hours switched off count as "always within hours".
    fn state_in_working_hours() -> DesktopState {
        state_with(Config {
            work_start: String::new(),
            ..Config::default()
        })
    }

    fn minutes_ago(minutes: i64) -> DateTime<Utc> {
        Utc::now() - chrono::Duration::minutes(minutes)
    }

    /// Tracking for `minutes`, all of them recorded.
    fn track_for(state: &DesktopState, minutes: i64) {
        crate::db::clock_in(&state.conn, "active", minutes_ago(minutes)).unwrap();
    }

    fn open_minutes(state: &DesktopState) -> i64 {
        let start = crate::db::open_session_start(&state.conn).unwrap().unwrap();
        (Utc::now() - start).num_minutes()
    }

    /// (start reason, minutes) of every finished session, oldest first.
    fn closed(state: &DesktopState) -> Vec<(String, i64)> {
        let at = |s: &str| DateTime::parse_from_rfc3339(s).unwrap();
        crate::db::unsynced(&state.conn)
            .unwrap()
            .into_iter()
            .map(|s| {
                let length = at(&s.end_utc) - at(&s.start_utc);
                (s.start_reason, (length.num_seconds() + 30) / 60)
            })
            .collect()
    }

    fn prompt_id(state: &DesktopState) -> u64 {
        state.prompt().expect("a prompt is open").id
    }

    fn answer(state: &mut DesktopState, answer: PromptAnswer) -> Vec<Effect> {
        state.answer_prompt(prompt_id(state), answer)
    }

    /// Worked an hour, went idle for the last 20 minutes, and just came back.
    fn return_from_idle(state: &mut DesktopState) -> Vec<Effect> {
        track_for(state, 60);
        assert_eq!(state.check_idle_with(1200, false), vec![Effect::Sync]);
        assert!(!state.is_clocked_in());
        state.check_idle_with(1, false)
    }

    fn manual_state() -> DesktopState {
        state_with(Config {
            clock_in: ClockIn::Manual,
            work_start: String::new(),
            idle_timeout_secs: 900,
            ..Config::default()
        })
    }

    fn switch(state: &mut DesktopState, clock_in: ClockIn) -> Vec<Effect> {
        state.apply_config(Config {
            clock_in,
            ..state.config.clone()
        })
    }

    #[test]
    fn begin_sync_checks_configuration_before_queuing_a_retry() {
        let mut state = state_with(Config::default());
        let mut queue = crate::sync::Queue::default();
        assert!(state.begin_sync(&mut queue).is_err());
        assert!(!queue.running);
        state.config.bearer_token = "clk_test".into();
        assert_eq!(state.begin_sync(&mut queue), Ok(()));
        assert!(queue.running);
        assert_eq!(
            state.begin_sync(&mut queue),
            Err("Sync already in progress…")
        );
        assert!(queue.finish());
        assert_eq!(state.begin_sync(&mut queue), Ok(()));
        state.config.bearer_token.clear();
        assert!(state.begin_sync(&mut queue).is_err());
        assert!(!queue.finish());
    }

    #[test]
    fn cancelled_shutdown_resumes_once_even_after_hours() {
        let mut state = state_outside_working_hours();
        track_for(&state, 10);
        assert!(state.shutdown("shutdown"));
        assert!(!state.is_clocked_in());
        assert_eq!(state.shutdown_cancelled(), vec![Effect::Sync]);
        assert!(state.is_clocked_in());
        assert!(state.prompt().is_none());
        assert!(state.shutdown_cancelled().is_empty());
    }

    #[test]
    fn cancelled_shutdown_without_an_open_session_stays_off() {
        let mut state = state_in_working_hours();
        assert!(!state.shutdown("shutdown"));
        assert!(state.shutdown_cancelled().is_empty());
        assert!(!state.is_clocked_in());
    }

    #[test]
    fn cancelled_shutdown_resumes_manual_tracking() {
        let mut state = manual_state();
        state.clock_in_at("manual", minutes_ago(10));
        assert!(state.shutdown("shutdown"));
        assert_eq!(state.shutdown_cancelled(), vec![Effect::Sync]);
        assert_eq!(state.manual, ManualClock::Working);
        assert!(state.is_clocked_in());
    }

    #[test]
    fn cancelled_shutdown_cannot_undo_a_lock() {
        let mut state = state_in_working_hours();
        track_for(&state, 10);
        assert!(state.shutdown("shutdown"));
        state.close_event_at("lock", Utc::now());
        assert!(state.shutdown_cancelled().is_empty());
        assert!(!state.is_clocked_in());
    }

    /// Fifty minutes into a session that crashed ten minutes ago, with a startup
    /// that could not close it. Returns the last heartbeat before the crash.
    fn failed_recovery(state: &mut DesktopState) -> DateTime<Utc> {
        track_for(state, 50);
        let last_alive = minutes_ago(10);
        crate::db::heartbeat(&state.conn, last_alive).unwrap();
        state
            .conn
            .execute_batch(
                "CREATE TRIGGER fail_recovery BEFORE UPDATE ON sessions
             BEGIN SELECT RAISE(ABORT, 'recovery blocked'); END;",
            )
            .unwrap();
        assert!(state.startup(true).is_empty());
        assert_eq!(
            crate::db::last_alive(&state.conn).unwrap(),
            Some(last_alive)
        );
        let log = std::fs::read_to_string(crate::paths::log_file().unwrap()).unwrap();
        assert!(log.contains("crash recovery failed: recovery blocked"));
        last_alive
    }

    fn unblock_recovery(state: &DesktopState) {
        state
            .conn
            .execute_batch("DROP TRIGGER fail_recovery")
            .unwrap();
    }

    fn assert_crash_ended_at(state: &DesktopState, last_alive: DateTime<Utc>) {
        let sessions = crate::db::unsynced(&state.conn).unwrap();
        assert_eq!(sessions[0].end_reason, "crash");
        let end = DateTime::parse_from_rfc3339(&sessions[0].end_utc).unwrap();
        assert_eq!(end, last_alive);
    }

    #[test]
    fn failed_crash_recovery_is_retried_without_counting_the_downtime() {
        let began = Utc::now();
        let mut state = state_in_working_hours();
        let last_alive = failed_recovery(&mut state);
        assert!(state.alive().is_empty());
        assert!(state.policy_tick().is_empty());
        assert_eq!(
            crate::db::last_alive(&state.conn).unwrap(),
            Some(last_alive)
        );

        unblock_recovery(&state);
        assert!(state.alive().contains(&Effect::Sync));
        assert_crash_ended_at(&state, last_alive);
        let start = crate::db::open_session_start(&state.conn).unwrap();
        assert!(start.unwrap() >= began);
        assert!(crate::db::last_alive(&state.conn).unwrap().unwrap() >= began);
        assert!(state.alive().is_empty());
    }

    #[test]
    fn a_lock_or_pause_before_recovery_ends_the_crash_where_it_was() {
        for pause in [false, true] {
            for recovers_first in [true, false] {
                let mut state = state_in_working_hours();
                let last_alive = failed_recovery(&mut state);
                if recovers_first {
                    unblock_recovery(&state);
                }
                if pause {
                    state.toggle_pause();
                } else {
                    state.close_event_at("lock", Utc::now());
                }
                if !recovers_first {
                    assert!(state.is_clocked_in());
                    unblock_recovery(&state);
                }
                state.alive();
                assert_crash_ended_at(&state, last_alive);
                assert!(!state.is_clocked_in());
                assert_eq!(state.is_paused(), pause);
            }
        }
    }

    #[test]
    fn opening_before_recovery_starts_tracking_once_it_succeeds() {
        let mut state = state_in_working_hours();
        let last_alive = failed_recovery(&mut state);
        state.close_event_at("lock", Utc::now());
        assert!(state.open_event("unlock").is_empty());
        unblock_recovery(&state);
        assert!(state.alive().contains(&Effect::Sync));
        assert_crash_ended_at(&state, last_alive);
        assert_eq!(open_minutes(&state), 0);
    }

    #[test]
    fn quitting_before_recovery_leaves_the_crash_for_the_next_start() {
        let mut state = state_in_working_hours();
        let last_alive = failed_recovery(&mut state);
        assert!(!state.shutdown("quit"));
        assert!(state.is_clocked_in());
        unblock_recovery(&state);
        state.startup(false);
        assert_crash_ended_at(&state, last_alive);
    }

    #[test]
    fn manual_startup_recovers_a_crash_but_never_opens_a_session() {
        let mut state = manual_state();
        crate::db::clock_in(&state.conn, "manual", minutes_ago(50)).unwrap();
        crate::db::heartbeat(&state.conn, minutes_ago(10)).unwrap();
        assert_eq!(state.startup(true), [Effect::Sync]);
        assert_eq!(closed(&state), [("manual".into(), 40)]);
        assert_eq!(
            crate::db::unsynced(&state.conn).unwrap()[0].end_reason,
            "crash"
        );
        for reason in ["resume", "unlock"] {
            assert_eq!(state.wake(reason), [Effect::Sync]);
        }
        assert!(state.check_idle_with(0, false).is_empty());
        assert!(state.check_idle_with(960, true).is_empty());
        assert!(state.prompt().is_none());
        assert_eq!(state.status_line(), "Clocked out");
        assert_eq!(state.manual, ManualClock::Off);
    }

    #[test]
    fn manual_toggle_never_pauses_and_explicit_start_replaces_the_question() {
        let mut state = manual_state();
        state.toggle_pause();
        assert!(state.status_line().starts_with("Clocked in since "));
        assert_eq!(state.manual, ManualClock::Working);
        assert!(!state.is_paused());
        state
            .conn
            .execute(
                "UPDATE sessions SET start_utc = ?1",
                [minutes_ago(20).to_rfc3339()],
            )
            .unwrap();
        state.toggle_pause();
        assert!(!state.is_paused());
        assert_eq!(state.manual, ManualClock::Off);
        assert_eq!(closed(&state), [("manual".into(), 20)]);
        assert_eq!(
            crate::db::unsynced(&state.conn).unwrap()[0].end_reason,
            "manual"
        );
        assert!(state.open_event("unlock").is_empty());
        assert!(!state.is_clocked_in());
        state.keep_questions_until_answered();
        return_from_idle(&mut state);
        let old = prompt_id(&state);
        set_return(&mut state, 5);
        assert_eq!(state.toggle_pause(), [Effect::PromptChanged, Effect::Sync]);
        assert!(state.answer_prompt(old, PromptAnswer::CountAway).is_empty());
        count_gaps(&mut state, &[15, 5]);
        assert_eq!(open_minutes(&state), 0);
        assert_eq!(state.after_hours_answer, None);
    }

    #[test]
    fn manual_idle_return_preserves_since_even_when_answered_late() {
        for persistent in [false, true] {
            let mut state = manual_state();
            if persistent {
                state.keep_questions_until_answered();
            }
            state.clock_in_at("manual", minutes_ago(60));
            assert!(matches!(
                state.check_idle_with(800, false)[..],
                [Effect::IdleWarning { .. }]
            ));
            assert_eq!(
                state.check_idle_with(960, false),
                [Effect::ClearIdleWarning, Effect::Sync]
            );
            assert_eq!(closed(&state), [("manual".into(), 44)]);
            assert_eq!(state.check_idle_with(1, false), [Effect::PromptChanged]);
            let prompt = *state.prompt().unwrap();
            let text = prompt.text();
            assert_eq!(text.title, "Are you still working?");
            assert_eq!(text.options[0].0, PromptAnswer::SinceAsked);
            assert!(text.options[0].1.starts_with("Yes, since "));
            assert_eq!(
                text.options[1],
                (PromptAnswer::CountAway, "Yes, count the 16 min".into())
            );
            assert_eq!(
                text.options[2],
                (PromptAnswer::NotWorking, "Not working".into())
            );
            assert!(!prompt.accepts(PromptAnswer::FromNow));
            let PromptKind::StillWorking { gap } = &mut state.prompt.as_mut().unwrap().kind else {
                panic!()
            };
            gap.end = minutes_ago(8);
            state.check_idle_with(2, false);
            assert!(!state.is_clocked_in());
            assert_eq!(prompt_id(&state), prompt.id);
            answer(&mut state, PromptAnswer::SinceAsked);
            assert_eq!(open_minutes(&state), 8);
            assert!(state.shutdown("quit"));
            assert_eq!(closed(&state)[1], ("active".into(), 8));
        }
    }

    #[test]
    fn manual_short_lock_resumes_and_long_sleep_expires() {
        let mut state = manual_state();
        state.clock_in_at("manual", minutes_ago(20));
        state.close_event_at("lock", minutes_ago(2));
        assert_eq!(state.open_event("unlock"), [Effect::Sync]);
        assert_eq!(open_minutes(&state), 0);
        assert!(state.prompt().is_none());
        assert_eq!(closed(&state), [("manual".into(), 18)]);
        let mut state = manual_state();
        state.clock_in_at("manual", minutes_ago(360));
        state.close_event_at("suspend", minutes_ago(300));
        assert!(state.open_event("resume").is_empty());
        assert!(state.open_event("unlock").is_empty());
        assert_eq!(state.manual, ManualClock::Off);
        assert!(!state.is_clocked_in());
        assert!(state.prompt().is_none());
    }

    #[test]
    fn manual_three_hour_lock_asks_once_and_dismissal_ends_the_day() {
        let mut state = manual_state();
        state.clock_in_at("manual", minutes_ago(240));
        state.close_event_at("lock", minutes_ago(180));
        state.close_event_at("suspend", minutes_ago(10));
        assert!(state.open_event("resume").is_empty());
        assert_eq!(state.open_event("unlock"), [Effect::PromptChanged]);
        let prompt = *state.prompt().unwrap();
        assert_eq!(prompt.text().options[1].1, "Yes, count the 180 min");
        assert!(state.open_event("unlock").is_empty());
        assert_eq!(prompt_id(&state), prompt.id);
        assert_eq!(prompt.dismissed_answer(), PromptAnswer::NotWorking);
        answer(&mut state, prompt.dismissed_answer());
        assert_eq!(state.manual, ManualClock::Off);
        state.check_idle_with(0, false);
        state.open_event("unlock");
        assert!(!state.is_clocked_in());
        assert!(state.prompt().is_none());
    }

    #[test]
    fn manual_suspend_then_return_records_the_resume_reason() {
        let mut state = manual_state();
        state.clock_in_at("manual", minutes_ago(60));
        state.close_event_at("suspend", minutes_ago(30));
        assert_eq!(
            crate::db::unsynced(&state.conn).unwrap()[0].end_reason,
            "suspend"
        );
        assert!(state.open_event("resume").is_empty());
        assert!(state.prompt().is_none());
        state.manual_wake = Some(minutes_ago(10));
        assert_eq!(state.check_idle_with(300, false), [Effect::PromptChanged]);
        assert_eq!(
            state.still_working_gap().unwrap().end,
            state.last_input.unwrap()
        );
        assert_eq!(state.still_working_gap().unwrap().minutes(), 25);
        answer(&mut state, PromptAnswer::SinceAsked);
        switch(&mut state, ClockIn::Automatic);
        assert_eq!(state.manual, ManualClock::Off);
        assert_eq!(open_minutes(&state), 5);
        state.shutdown("quit");
        assert_eq!(closed(&state)[1], ("resume".into(), 5));
    }

    #[test]
    fn manual_idle_then_lock_counts_from_last_input() {
        let mut state = manual_state();
        state.clock_in_at("manual", minutes_ago(60));
        state.check_idle_with(45 * 60, false);
        state.close_event_at("lock", minutes_ago(1));
        assert!(state.check_idle_with(0, false).is_empty());
        state.open_event("unlock");
        answer(&mut state, PromptAnswer::CountAway);
        assert_eq!(open_minutes(&state), 45);
        assert!(state.shutdown("shutdown"));
        assert_eq!(closed(&state)[1], ("reclaimed".into(), 45));
        assert_eq!(
            crate::db::unsynced(&state.conn).unwrap()[1].end_reason,
            "shutdown"
        );
    }

    #[test]
    fn manual_ignores_team_hours_but_obeys_team_idle_and_call_detection() {
        let mut state = state_outside_working_hours();
        state.config.bearer_token = "clk_test_device".into();
        state.config.idle_timeout_secs = 0;
        switch(&mut state, ClockIn::Manual);
        assert!(state.open_event("start").is_empty());
        crate::working_hours::assign_for_test(
            &state.conn,
            &state.config,
            Some(crate::working_hours::WorkingHours::Disabled),
        );
        crate::inactivity::assign_for_test(
            &state.conn,
            &state.config,
            Some(InactivityPolicy {
                timeout_secs: 600,
                warning_secs: 120,
            }),
        );
        state.set_after_hours_answer(false);
        assert!(state.maybe_enter_working_hours().is_empty());
        assert!(state.open_event("unlock").is_empty());
        assert!(!state.is_clocked_in());
        state.clock_in_at("manual", minutes_ago(50));
        assert!(state.check_idle_with(601, true).is_empty());
        assert_eq!(state.check_idle_with(610, false), [Effect::Sync]);
        assert_eq!(state.check_idle_with(611, true), [Effect::PromptChanged]);
        assert!(!state.is_clocked_in());
        assert_eq!(state.prompt_reason, "call");
        answer(&mut state, PromptAnswer::SinceAsked);
        assert!(state.is_clocked_in());
    }

    fn set_return(state: &mut DesktopState, minutes: i64) {
        let PromptKind::StillWorking { gap } = &mut state.prompt.as_mut().unwrap().kind else {
            panic!()
        };
        gap.end = minutes_ago(minutes);
    }

    fn count_gaps(state: &mut DesktopState, lengths: &[i64]) {
        let before = closed(state).len();
        for &length in lengths {
            let PromptKind::Reclaim { gap } = state.prompt().unwrap().kind else {
                panic!()
            };
            assert_eq!(gap.minutes(), length);
            answer(state, PromptAnswer::Count);
        }
        assert!(state.prompt().is_none());
        assert_eq!(
            &closed(state)[before..],
            lengths
                .iter()
                .map(|&n| ("reclaimed".into(), n))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn lock_input_after_the_last_tick_counts_as_seeing_the_return_question() {
        let mut state = manual_state();
        state.keep_questions_until_answered();
        return_from_idle(&mut state);
        let gap = state.still_working_gap().unwrap();
        state.last_input = Some(gap.start);
        let now = gap.end + chrono::Duration::minutes(5);
        state.note_input_at_close(now, 0);
        state.close_event_at("lock", now);
        assert_eq!(
            state.manual,
            ManualClock::Away {
                start: now,
                confirmed: false
            }
        );
        count_gaps(&mut state, &[20, 5]);
    }

    #[test]
    fn lock_with_input_predating_the_return_question_keeps_the_original_absence() {
        let mut state = manual_state();
        state.keep_questions_until_answered();
        return_from_idle(&mut state);
        let gap = state.still_working_gap().unwrap();
        let now = gap.end + chrono::Duration::minutes(5);
        state.note_input_at_close(now, 6 * 60);
        state.close_event_at("lock", now);
        assert_eq!(
            state.manual,
            ManualClock::Away {
                start: gap.start,
                confirmed: true
            }
        );
        assert!(state.prompt().is_none());
    }

    #[test]
    fn manual_unanswered_return_is_reasked_after_lock_or_idle() {
        for lock in [false, true] {
            for persistent in [false, true] {
                let mut state = manual_state();
                if persistent {
                    state.keep_questions_until_answered();
                }
                return_from_idle(&mut state);
                let id = prompt_id(&state);
                set_return(&mut state, 18);
                if lock {
                    state.check_idle_with(180, false);
                    state.close_event_at("lock", minutes_ago(2));
                } else {
                    state.check_idle_with(960, false);
                }
                assert_eq!(state.prompt().is_some(), persistent);
                if lock {
                    state.open_event("unlock");
                } else {
                    state.check_idle_with(0, false);
                }
                assert_ne!(prompt_id(&state), id);
                assert!(!state.is_clocked_in());
                assert_eq!(
                    state.still_working_gap().unwrap().minutes(),
                    if lock { 2 } else { 16 }
                );
                set_return(&mut state, 1);
                answer(&mut state, PromptAnswer::SinceAsked);
                assert_eq!(open_minutes(&state), 1);
                if persistent {
                    count_gaps(&mut state, &[2, if lock { 16 } else { 2 }]);
                }
                assert!(state.prompt().is_none());
            }
        }
    }

    #[test]
    fn unanswered_manual_return_expires_but_past_work_can_still_be_counted() {
        for persistent in [false, true] {
            let mut state = manual_state();
            if persistent {
                state.keep_questions_until_answered();
            }
            state.clock_in_at("manual", minutes_ago(400));
            state.close_event_at("lock", minutes_ago(350));
            state.ask(PromptKind::StillWorking {
                gap: Gap {
                    start: minutes_ago(350),
                    end: minutes_ago(320),
                },
            });
            state.last_input = Some(minutes_ago(301));
            state.close_event_at("lock", minutes_ago(300));
            state.open_event("unlock");
            assert_eq!(state.manual, ManualClock::Off);
            assert!(!state.is_clocked_in());
            if persistent {
                count_gaps(&mut state, &[30, 20]);
            }
            assert!(state.prompt().is_none());
        }
    }

    #[test]
    fn a_question_asked_at_unlock_outlives_an_idle_reading_from_before_the_absence() {
        let mut state = manual_state();
        state.keep_questions_until_answered();
        state.clock_in_at("manual", minutes_ago(60));
        let left = minutes_ago(30);
        state.close_event_at("lock", left);
        assert_eq!(state.open_event("unlock"), [Effect::PromptChanged]);
        let id = prompt_id(&state);

        assert!(state.check_idle_with(30 * 60 + 5, false).is_empty());
        assert_eq!(prompt_id(&state), id);
        assert!(!state.idle_out);

        set_return(&mut state, 16);
        assert_eq!(
            state.check_idle_with(46 * 60, false),
            [Effect::PromptChanged]
        );
        assert!(state.prompt().is_none());
        assert_eq!(
            state.manual,
            ManualClock::Away {
                start: left,
                confirmed: true
            }
        );

        assert_eq!(state.check_idle_with(0, false), [Effect::PromptChanged]);
        assert_ne!(prompt_id(&state), id);
        assert_eq!(state.still_working_gap().unwrap().start, left);
        assert!(!state.is_clocked_in());
    }

    #[test]
    fn input_inside_the_idle_readings_rounding_is_not_input_after_the_question() {
        for (millis, seen) in [(900, false), (3000, true)] {
            let mut state = manual_state();
            state.keep_questions_until_answered();
            state.clock_in_at("manual", minutes_ago(60));
            let left = minutes_ago(30);
            state.close_event_at("lock", left);
            state.open_event("unlock");
            let gap = state.still_working_gap().unwrap();
            state.last_input = Some(gap.end + chrono::Duration::milliseconds(millis));

            let again = gap.end + chrono::Duration::minutes(5);
            state.close_event_at("lock", again);
            if seen {
                assert_eq!(
                    state.manual,
                    ManualClock::Away {
                        start: again,
                        confirmed: false
                    }
                );
                count_gaps(&mut state, &[30, 5]);
            } else {
                assert_eq!(
                    state.manual,
                    ManualClock::Away {
                        start: left,
                        confirmed: true
                    }
                );
                assert!(state.prompt().is_none());
            }
        }
    }

    #[test]
    fn a_return_after_seconds_never_offers_to_count_zero_minutes() {
        let end = Utc::now();
        let prompt = Prompt {
            id: 1,
            kind: PromptKind::StillWorking {
                gap: Gap {
                    start: end - chrono::Duration::seconds(10),
                    end,
                },
            },
        };
        assert_eq!(prompt.text().options[1].1, "Yes, count the 1 min");
    }

    #[test]
    fn stale_idle_after_wake_or_call_never_bounds_a_manual_answer() {
        for call in [false, true] {
            for choice in [PromptAnswer::CountAway, PromptAnswer::SinceAsked] {
                let mut state = manual_state();
                state.keep_questions_until_answered();
                state.clock_in_at("manual", minutes_ago(60));
                if call {
                    state.check_idle_with(1200, false);
                    state.check_idle_with(1260, true);
                    let id = prompt_id(&state);
                    state.check_idle_with(1320, false);
                    assert_eq!(prompt_id(&state), id);
                    set_return(&mut state, 16);
                    state.check_idle_with(1320, false);
                } else {
                    state.close_event_at("suspend", minutes_ago(30));
                    state.open_event("resume");
                    state.check_idle_with(31 * 60, false);
                }
                assert!(state.prompt().is_none());
                assert!(state.prompt_end.is_none());
                if call {
                    state.check_idle_with(0, false);
                } else {
                    state.open_event("unlock");
                }
                set_return(&mut state, 3);
                answer(&mut state, choice);
                assert_eq!(
                    open_minutes(&state),
                    if choice == PromptAnswer::SinceAsked {
                        3
                    } else if call {
                        20
                    } else {
                        30
                    }
                );
                assert!(state.prompt().is_none());
            }
        }
    }

    #[test]
    fn manual_clock_in_skips_past_stretches_shorter_than_a_minute() {
        for persistent in [false, true] {
            let mut state = manual_state();
            if persistent {
                state.keep_questions_until_answered();
            }
            return_from_idle(&mut state);
            state.toggle_pause();
            if persistent {
                count_gaps(&mut state, &[20]);
            } else {
                assert!(state.prompt().is_none());
                assert_eq!(closed(&state), [("active".into(), 40)]);
            }
            assert_eq!(open_minutes(&state), 0);
        }
    }

    #[test]
    fn maintenance_wakes_preserve_only_the_original_absence() {
        let mut state = manual_state();
        state.keep_questions_until_answered();
        state.clock_in_at("manual", minutes_ago(90));
        state.close_event_at("suspend", minutes_ago(60));
        let away = state.manual;
        for _ in 0..3 {
            assert!(state.open_event("resume").is_empty());
            assert!(state.check_idle_with(3600, false).is_empty());
            assert!(!state.is_clocked_in());
            assert!(state.prompt().is_none());
            state.close_event("suspend");
            assert!(state.manual_wake.is_none());
            assert!(state.prompt().is_none());
            assert_eq!(state.manual, away);
            assert!(!state.waiting_for_open);
            assert!(state.prompt_end.is_none());
        }
    }

    #[test]
    fn manual_start_before_return_detection_offers_the_absence() {
        for minutes in [2, 10, 300] {
            let mut state = manual_state();
            state.clock_in_at("manual", minutes_ago(360));
            state.close_event_at("lock", minutes_ago(minutes));
            state.toggle_pause();
            assert_eq!(open_minutes(&state), 0);
            if minutes == 10 {
                count_gaps(&mut state, &[10]);
            }
            assert!(state.prompt().is_none());
        }
    }

    #[test]
    fn manual_short_wake_waits_for_fresh_input_even_without_idle_timeout() {
        for timeout in [0, 900] {
            let mut state = manual_state();
            state.config.idle_timeout_secs = timeout;
            state.clock_in_at("manual", minutes_ago(60));
            state.close_event_at("suspend", minutes_ago(2));
            assert!(state.open_event("resume").is_empty());
            assert!(state.manual_wake.is_some());
            state.manual_wake = Some(minutes_ago(1));
            assert!(state.check_idle_with(120, false).is_empty());
            assert!(!state.is_clocked_in());
            assert!(state.prompt().is_none());
            assert_eq!(state.check_idle_with(1, false), [Effect::Sync]);
            assert_eq!(
                crate::db::open_session_start(&state.conn).unwrap(),
                state.last_input
            );
            assert!(state.prompt().is_none());
        }
    }

    #[test]
    fn dropped_manual_session_cannot_reclaim_already_recorded_time() {
        let mut state = manual_state();
        state.clock_in_at("manual", minutes_ago(80));
        state.close_event_at("suspend", minutes_ago(20));
        state.manual_return("unlock", minutes_ago(18));
        let resumed = crate::db::open_session_start(&state.conn).unwrap().unwrap();
        state.check_idle_with(30 * 60, false);
        state.check_idle_with(0, false);
        assert_eq!(state.still_working_gap().unwrap().start, resumed);
        answer(&mut state, PromptAnswer::CountAway);
        assert_eq!(open_minutes(&state), 18);
        assert_eq!(closed(&state), [("manual".into(), 60)]);
    }

    #[test]
    fn stale_clock_out_ends_an_absence_and_keeps_only_past_questions() {
        for returned in [false, true] {
            let mut state = manual_state();
            state.keep_questions_until_answered();
            state.clock_in_at("manual", minutes_ago(60));
            state.ask(PromptKind::Reclaim {
                gap: Gap {
                    start: minutes_ago(90),
                    end: minutes_ago(80),
                },
            });
            let old = prompt_id(&state);
            state.check_idle_with(1200, false);
            if returned {
                state.check_idle_with(0, false);
                assert!(state.still_working_gap().is_some());
            }
            state.toggle_shown(Some(true));
            assert!(state.check_idle_with(0, false).is_empty());
            assert_eq!(state.manual, ManualClock::Off);
            assert!(!state.is_clocked_in());
            assert_eq!(prompt_id(&state), old);
        }
    }

    #[test]
    fn stale_clock_in_keeps_the_session_and_automatic_still_toggles() {
        let mut state = manual_state();
        state.clock_in_at("manual", minutes_ago(20));
        assert!(state.toggle_shown(Some(false)).is_empty());
        assert_eq!(open_minutes(&state), 20);
        switch(&mut state, ClockIn::Automatic);
        state.toggle_shown(Some(false));
        assert!(state.is_paused());
        assert!(!state.is_clocked_in());
    }

    #[test]
    fn off_the_clock_stays_off_across_locks_and_short_sleeps() {
        let mut state = manual_state();
        for declined in [false, true] {
            if declined {
                return_from_idle(&mut state);
                answer(&mut state, PromptAnswer::NotWorking);
            } else {
                state.toggle_pause();
                state.toggle_pause();
            }
            for (stop, minutes, start) in [("lock", 10, "unlock"), ("suspend", 2, "resume")] {
                state.close_event_at(stop, minutes_ago(minutes));
                assert!(state.open_event(start).is_empty());
                assert!(!state.is_clocked_in());
                assert!(state.prompt().is_none());
            }
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn manual_tray_state_ignores_work_hours() {
        use crate::icon::TrayState;
        let mut state = state_outside_working_hours();
        switch(&mut state, ClockIn::Manual);
        assert_eq!(TrayState::of(&state), TrayState::ClockedOut);
        state.toggle_pause();
        assert_eq!(TrayState::of(&state), TrayState::ClockedIn);
    }

    #[test]
    fn switching_to_manual_discards_the_automatic_idle_latch() {
        let mut state = state_in_working_hours();
        track_for(&state, 60);
        state.check_idle_with(1200, false);
        assert!(state.idle_out);
        switch(&mut state, ClockIn::Manual);
        assert!(!state.idle_out);
        assert!(state.idle_since.is_none());
        assert!(state.check_idle_with(0, false).is_empty());
        assert!(!state.is_clocked_in());
        assert!(state.prompt().is_none());
    }

    #[test]
    fn switching_to_manual_keeps_running_time_and_past_gaps() {
        let mut state = state_in_working_hours();
        state.keep_questions_until_answered();
        return_from_idle(&mut state);
        let id = prompt_id(&state);
        assert!(switch(&mut state, ClockIn::Manual).is_empty());
        assert_eq!(state.manual, ManualClock::Working);
        assert!(state.is_clocked_in());
        state.toggle_pause();
        assert_eq!(prompt_id(&state), id);
        answer(&mut state, PromptAnswer::Count);
        assert!(!state.is_clocked_in());
        assert!(closed(&state).contains(&("reclaimed".into(), 20)));
    }

    #[test]
    fn switching_modes_clears_start_questions_and_reapplies_open_rules() {
        let mut state = state_outside_working_hours();
        state.open_event("start");
        assert_eq!(switch(&mut state, ClockIn::Manual), [Effect::PromptChanged]);
        assert!(!state.is_clocked_in());
        assert!(state.prompt().is_none());
        return_from_idle(&mut state);
        let id = prompt_id(&state);
        assert!(switch(&mut state, ClockIn::Manual).is_empty());
        assert_eq!(prompt_id(&state), id);
        switch(&mut state, ClockIn::Automatic);
        assert_ne!(prompt_id(&state), id);
        assert!(state.after_hours_prompt_open());
        assert_eq!(state.manual, ManualClock::Off);
        state.toggle_pause();
        state.toggle_pause();
        assert!(state.is_paused());
        switch(&mut state, ClockIn::Manual);
        assert!(!state.is_paused());
        assert_eq!(state.after_hours_answer, None);
        state.config.work_start.clear();
        state.set_after_hours_answer(false);
        assert!(state.maybe_enter_working_hours().is_empty());
        assert_eq!(switch(&mut state, ClockIn::Automatic), [Effect::Sync]);
        assert!(state.is_clocked_in());
    }

    #[test]
    fn suspend_closes_local_session_without_needing_network() {
        let mut state = state_outside_working_hours();
        track_for(&state, 7 * 60);
        assert!(state.prepare_for_suspend().is_empty());
        assert!(!state.is_clocked_in());
        let pending = crate::db::unsynced(&state.conn).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].end_reason, "suspend");
        state.prepare_for_suspend();
        assert_eq!(crate::db::unsynced(&state.conn).unwrap().len(), 1);
    }

    // ---- In working hours -------------------------------------------------

    #[test]
    fn returning_in_hours_resumes_at_once_and_asks_about_the_gap() {
        let mut state = state_in_working_hours();
        assert_eq!(
            return_from_idle(&mut state),
            vec![Effect::Sync, Effect::PromptChanged]
        );
        assert!(state.is_clocked_in());
        assert_eq!(open_minutes(&state), 0);
        let Some(PromptKind::Reclaim { gap }) = state.prompt().map(|p| p.kind) else {
            panic!("expected a reclaim prompt");
        };
        assert_eq!(gap.minutes(), 20);
        // The gap ends where the resumed session begins.
        let resumed = crate::db::open_session_start(&state.conn).unwrap();
        assert_eq!(resumed, Some(gap.end));
        // Later checks leave the question and its fixed gap alone.
        assert!(state.check_idle_with(1, false).is_empty());
        assert_eq!(
            state.prompt().map(|p| p.kind),
            Some(PromptKind::Reclaim { gap })
        );
    }

    #[test]
    fn counting_the_gap_adds_it_without_touching_time_since_the_return() {
        let mut state = state_in_working_hours();
        return_from_idle(&mut state);
        let resumed = crate::db::open_session_start(&state.conn).unwrap();
        assert_eq!(
            answer(&mut state, PromptAnswer::Count),
            vec![Effect::PromptChanged, Effect::Sync]
        );
        assert_eq!(
            closed(&state),
            [("active".into(), 40), ("reclaimed".into(), 20)]
        );
        assert_eq!(crate::db::open_session_start(&state.conn).unwrap(), resumed);
        // Worked, reclaimed and resumed time join up into the full hour.
        let total = crate::db::today_total_secs(&state.conn, Utc::now()).unwrap();
        let today = Utc::now() - minutes_ago(60);
        assert!(total <= today.num_seconds() + 1);
    }

    #[test]
    fn leaving_the_gap_out_or_ignoring_it_keeps_the_break() {
        let mut state = state_in_working_hours();
        return_from_idle(&mut state);
        assert_eq!(
            answer(&mut state, PromptAnswer::LeaveOut),
            vec![Effect::PromptChanged]
        );
        assert!(state.is_clocked_in());
        assert_eq!(closed(&state), [("active".into(), 40)]);

        let mut state = state_in_working_hours();
        return_from_idle(&mut state);
        assert_eq!(
            state.close_event("lock"),
            vec![Effect::PromptChanged, Effect::Sync]
        );
        assert!(state.prompt().is_none());
        assert_eq!(closed(&state)[0], ("active".into(), 40));
    }

    #[test]
    fn short_and_very_long_absences_resume_without_a_question() {
        for away_mins in [1, 5 * 60] {
            let mut state = state_in_working_hours();
            state.idle_out = true;
            state.idle_since = Some(minutes_ago(away_mins));
            assert_eq!(state.check_idle_with(1, false), vec![Effect::Sync]);
            assert!(state.is_clocked_in());
            assert!(state.prompt().is_none());
        }
    }

    #[test]
    fn going_idle_again_drops_the_unanswered_question_and_asks_about_the_new_gap() {
        let mut state = state_in_working_hours();
        return_from_idle(&mut state);
        let first = prompt_id(&state);
        assert_eq!(
            state.check_idle_with(1200, false),
            vec![Effect::PromptChanged]
        );
        assert!(state.prompt().is_none());
        assert!(!state.is_clocked_in());
        // That stretch had no recorded time before it, so there is no gap to offer.
        assert_eq!(state.check_idle_with(1, false), vec![Effect::Sync]);
        assert!(state.is_clocked_in());
        assert!(state.answer_prompt(first, PromptAnswer::Count).is_empty());
        assert_eq!(closed(&state), [("active".into(), 40)]);
    }

    // ---- After hours ------------------------------------------------------

    #[test]
    fn after_hours_rejection_expires_at_local_midnight() {
        let mut state = state_outside_working_hours();
        state.set_after_hours_answer(false);
        let now = Local::now();
        assert_eq!(state.decide_open_at(now), OpenDecision::Skip);
        assert_eq!(
            state.decide_open_at(now + chrono::Duration::days(1)),
            OpenDecision::Prompt
        );
    }

    #[test]
    fn opening_after_hours_asks_once_and_tracks_nothing() {
        let mut state = state_outside_working_hours();
        assert_eq!(state.open_event("start"), vec![Effect::PromptChanged]);
        let asked = *state.prompt().unwrap();
        assert!(state.open_event("unlock").is_empty());
        assert_eq!(state.prompt(), Some(&asked));
        assert!(state.check_idle_with(1, false).is_empty());
        assert!(!state.is_clocked_in());
    }

    #[test]
    fn after_hours_answers_choose_where_tracking_starts() {
        let asked_ten_minutes_ago = |state: &mut DesktopState| {
            state.open_event("start");
            state.prompt = Some(Prompt {
                kind: PromptKind::AfterHours {
                    asked_at: minutes_ago(10),
                    away: None,
                },
                ..state.prompt.unwrap()
            });
        };

        let mut state = state_outside_working_hours();
        asked_ten_minutes_ago(&mut state);
        assert_eq!(
            answer(&mut state, PromptAnswer::SinceAsked),
            vec![Effect::PromptChanged, Effect::Sync]
        );
        assert_eq!(open_minutes(&state), 10);

        let mut state = state_outside_working_hours();
        asked_ten_minutes_ago(&mut state);
        answer(&mut state, PromptAnswer::FromNow);
        assert_eq!(open_minutes(&state), 0);
        // The yes is remembered until the computer is locked.
        assert_eq!(state.open_event("unlock"), vec![Effect::Sync]);

        let mut state = state_outside_working_hours();
        asked_ten_minutes_ago(&mut state);
        assert_eq!(
            answer(&mut state, PromptAnswer::NotWorking),
            vec![Effect::PromptChanged]
        );
        assert!(!state.is_clocked_in());
        assert!(state.open_event("unlock").is_empty());
        assert!(state.check_idle_with(1, false).is_empty());
        assert!(state.prompt().is_none());
    }

    #[test]
    fn returning_from_idle_after_hours_can_count_the_gap_resume_now_or_stop() {
        for (choice, start) in [
            (PromptAnswer::CountAway, Some(20)),
            (PromptAnswer::FromNow, Some(0)),
            (PromptAnswer::NotWorking, None),
        ] {
            let mut state = state_outside_working_hours();
            assert_eq!(return_from_idle(&mut state), vec![Effect::PromptChanged]);
            assert!(!state.is_clocked_in());
            let Some(PromptKind::AfterHours {
                away: Some(gap), ..
            }) = state.prompt().map(|p| p.kind)
            else {
                panic!("expected an after-hours prompt with a gap");
            };
            assert_eq!(gap.minutes(), 20);
            answer(&mut state, choice);
            assert!(state.check_idle_with(1, false).is_empty());
            assert!(state.prompt().is_none());
            assert_eq!(state.is_clocked_in(), start.is_some());
            if let Some(minutes) = start {
                assert_eq!(open_minutes(&state), minutes);
            }
        }
    }

    #[test]
    fn a_yes_after_hours_lets_later_idle_returns_resume_and_ask_about_the_gap() {
        let mut state = state_outside_working_hours();
        return_from_idle(&mut state);
        answer(&mut state, PromptAnswer::CountAway);
        state.check_idle_with(1000, false);
        assert!(!state.is_clocked_in());
        assert_eq!(
            state.check_idle_with(1, false),
            vec![Effect::Sync, Effect::PromptChanged]
        );
        assert!(state.is_clocked_in());
        assert!(!state.after_hours_prompt_open());
    }

    #[test]
    fn unlocking_in_hours_only_offers_the_evening_before_the_lock() {
        for choice in [PromptAnswer::Count, PromptAnswer::LeaveOut] {
            let mut state = state_outside_working_hours();
            state.keep_questions_until_answered();
            let start = minutes_ago(720);
            let end = start + chrono::Duration::minutes(31);
            state.ask(PromptKind::AfterHours {
                asked_at: start,
                away: None,
            });
            let id = prompt_id(&state);
            state.close_event_at("lock", end);
            state.config.work_start.clear();
            assert!(state.maybe_enter_working_hours().is_empty());
            assert!(!state.is_clocked_in());
            assert_eq!(
                state.open_event("unlock"),
                [Effect::PromptChanged, Effect::Sync]
            );
            let opened = crate::db::open_session_start(&state.conn).unwrap().unwrap();
            assert_ne!(id, prompt_id(&state));
            assert_eq!(
                state.prompt().unwrap().kind,
                PromptKind::Reclaim {
                    gap: Gap { start, end }
                }
            );
            assert!(end <= opened);
            answer(&mut state, choice);
            assert_eq!(
                crate::db::open_session_start(&state.conn).unwrap(),
                Some(opened)
            );
            if choice == PromptAnswer::Count {
                assert_eq!(closed(&state), vec![("reclaimed".into(), 31)]);
            } else {
                assert!(closed(&state).is_empty());
            }
        }
    }

    #[test]
    fn work_start_keeps_the_away_stretch_right_up_to_clock_in() {
        let mut state = state_outside_working_hours();
        state.keep_questions_until_answered();
        let start = minutes_ago(45);
        state.ask(PromptKind::AfterHours {
            asked_at: minutes_ago(10),
            away: Some(Gap {
                start,
                end: minutes_ago(10),
            }),
        });
        state.config.work_start.clear();
        assert_eq!(
            state.maybe_enter_working_hours(),
            [Effect::PromptChanged, Effect::Sync]
        );
        let end = crate::db::open_session_start(&state.conn).unwrap().unwrap();
        assert_eq!(
            state.prompt().unwrap().kind,
            PromptKind::Reclaim {
                gap: Gap { start, end }
            }
        );
        assert!(state.maybe_enter_working_hours().is_empty());
    }

    #[test]
    fn work_start_skips_only_stretches_shorter_than_a_minute() {
        for seconds in [59, 60] {
            let mut state = state_in_working_hours();
            state.keep_questions_until_answered();
            let at = Utc::now();
            state.ask(PromptKind::AfterHours {
                asked_at: at - chrono::Duration::seconds(seconds),
                away: None,
            });
            state.prompt_end = Some(at + chrono::Duration::minutes(1));
            state.workday_prompt(at);
            assert_eq!(state.prompt().is_some(), seconds == 60);
            if let Some(prompt) = state.prompt() {
                assert!(matches!(prompt.kind,PromptKind::Reclaim{gap} if gap.end==at));
            }
        }
    }

    #[test]
    fn answering_after_idle_excludes_the_absence() {
        for (away, choice, minutes) in [
            (None, PromptAnswer::SinceAsked, 10),
            (
                Some(Gap {
                    start: minutes_ago(45),
                    end: minutes_ago(30),
                }),
                PromptAnswer::CountAway,
                25,
            ),
        ] {
            let mut state = state_outside_working_hours();
            state.keep_questions_until_answered();
            state.prompt_reason = "start";
            state.ask(PromptKind::AfterHours {
                asked_at: minutes_ago(30),
                away,
            });
            let id = prompt_id(&state);
            state.check_idle_with(1200, true);
            assert!(state.prompt_end.is_none());
            state.check_idle_with(1200, false);
            let end = state.prompt_end.unwrap();
            state.check_idle_with(1500, false);
            state.check_idle_with(1, false);
            assert_eq!(state.prompt_end, Some(end));
            assert_eq!(id, prompt_id(&state));
            answer(&mut state, choice);
            assert_eq!(closed(&state)[0].1, minutes);
            assert_eq!(open_minutes(&state), 0);
        }
    }

    #[test]
    fn pause_and_resume_preserve_pending_gaps() {
        let mut state = state_in_working_hours();
        state.keep_questions_until_answered();
        track_for(&state, 10);
        let gap = Gap {
            start: minutes_ago(60),
            end: minutes_ago(45),
        };
        state.ask(PromptKind::Reclaim { gap });
        let first = prompt_id(&state);
        state.ask(PromptKind::Reclaim {
            gap: Gap {
                start: minutes_ago(40),
                end: minutes_ago(30),
            },
        });
        state.toggle_pause();
        assert!(state.is_paused());
        assert_eq!(prompt_id(&state), first);
        state.ask_after_hours("wake", None);
        assert!(state.toggle_pause().contains(&Effect::PromptChanged));
        assert_eq!(prompt_id(&state), first);
        answer(&mut state, PromptAnswer::LeaveOut);
        assert_ne!(prompt_id(&state), first);
        answer(&mut state, PromptAnswer::LeaveOut);
        assert!(state.prompt().is_none());
    }

    #[test]
    fn answering_after_unlock_does_not_count_the_lock() {
        let mut state = state_outside_working_hours();
        state.keep_questions_until_answered();
        state.prompt_reason = "start";
        state.ask(PromptKind::AfterHours {
            asked_at: minutes_ago(30),
            away: None,
        });
        let id = prompt_id(&state);
        state.close_event_at("lock", minutes_ago(20));
        state.close_event_at("suspend", minutes_ago(15));
        state.open_event("wake");
        assert_eq!(prompt_id(&state), id);
        answer(&mut state, PromptAnswer::SinceAsked);
        assert_eq!(closed(&state), vec![("start".into(), 10)]);
        assert_eq!(open_minutes(&state), 0);
    }

    #[test]
    fn persistent_gaps_wait_for_an_answer_in_order() {
        let mut state = state_in_working_hours();
        state.keep_questions_until_answered();
        return_from_idle(&mut state);
        let id = prompt_id(&state);
        state.check_idle_with(1200, false);
        assert_eq!(prompt_id(&state), id);
        state.ask(PromptKind::Reclaim {
            gap: Gap {
                start: minutes_ago(20),
                end: Utc::now(),
            },
        });
        assert_eq!(prompt_id(&state), id);
        state.answer_prompt(id, PromptAnswer::LeaveOut);
        assert_ne!(prompt_id(&state), id);
        answer(&mut state, PromptAnswer::LeaveOut);
        assert!(state.prompt().is_none());
    }

    #[test]
    fn after_hours_prompt_expires_when_the_user_goes_idle_and_asks_again_on_return() {
        let mut state = state_outside_working_hours();
        state.open_event("start");
        let first = prompt_id(&state);
        // Still at the computer, on a call.
        assert!(state.check_idle_with(1000, true).is_empty());
        assert_eq!(
            state.check_idle_with(1000, false),
            vec![Effect::PromptChanged]
        );
        assert!(state.prompt().is_none());
        assert!(state.check_idle_with(1005, false).is_empty());
        assert!(!state.is_clocked_in());

        assert_eq!(state.check_idle_with(1, false), vec![Effect::PromptChanged]);
        assert_ne!(prompt_id(&state), first);
        assert!(!state.is_clocked_in());
        answer(&mut state, PromptAnswer::FromNow);
        assert!(state.is_clocked_in());
    }

    #[test]
    fn lock_and_suspend_clear_the_question_and_the_next_open_asks_again() {
        for reason in ["lock", "suspend"] {
            let mut state = state_outside_working_hours();
            return_from_idle(&mut state);
            let first = prompt_id(&state);
            assert_eq!(state.close_event(reason), vec![Effect::PromptChanged]);
            // Typing a password is not coming back from idle.
            assert!(state.check_idle_with(1, false).is_empty());
            assert!(!state.is_clocked_in());

            assert_eq!(state.open_event("unlock"), vec![Effect::PromptChanged]);
            assert_ne!(prompt_id(&state), first);
            answer(&mut state, PromptAnswer::FromNow);
            assert!(state.is_clocked_in());

            // Nothing left behind blocks the next idle cycle.
            state.check_idle_with(1000, false);
            assert!(!state.is_clocked_in());
            state.check_idle_with(1, false);
            assert!(state.is_clocked_in());
        }
    }

    #[test]
    fn working_hours_starting_answers_the_prompt() {
        let mut state = state_outside_working_hours();
        state.open_event("start");
        assert!(state.maybe_enter_working_hours().is_empty());
        state.config.work_start.clear();
        assert_eq!(
            state.maybe_enter_working_hours(),
            vec![Effect::PromptChanged, Effect::Sync]
        );
        assert!(state.is_clocked_in());
        assert!(state.maybe_enter_working_hours().is_empty());

        // The same after an explicit "not working".
        let mut state = state_outside_working_hours();
        state.open_event("start");
        answer(&mut state, PromptAnswer::NotWorking);
        state.config.work_start.clear();
        assert_eq!(state.maybe_enter_working_hours(), vec![Effect::Sync]);
        assert!(state.is_clocked_in());
    }

    #[test]
    fn working_hours_starting_leaves_a_reclaim_question_open() {
        let mut state = state_in_working_hours();
        return_from_idle(&mut state);
        assert!(state.maybe_enter_working_hours().is_empty());
        assert_eq!(state.open_event("resume"), vec![Effect::Sync]);
        assert!(state.prompt().is_some());
    }

    // ---- Any prompt -------------------------------------------------------

    #[test]
    fn stale_ids_and_mismatched_answers_change_nothing() {
        let mut state = state_outside_working_hours();
        assert!(state.answer_prompt(1, PromptAnswer::FromNow).is_empty());
        state.open_event("start");
        let id = prompt_id(&state);
        assert!(state
            .answer_prompt(id + 1, PromptAnswer::FromNow)
            .is_empty());
        for wrong in [
            PromptAnswer::Count,
            PromptAnswer::LeaveOut,
            PromptAnswer::CountAway,
        ] {
            assert!(state.answer_prompt(id, wrong).is_empty());
        }
        assert_eq!(prompt_id(&state), id);
        state.answer_prompt(id, PromptAnswer::NotWorking);
        assert!(state.answer_prompt(id, PromptAnswer::FromNow).is_empty());
        assert!(!state.is_clocked_in());
    }

    #[test]
    fn manual_pause_and_resume_clear_the_question() {
        let mut state = state_outside_working_hours();
        state.open_event("start");
        assert_eq!(
            state.toggle_pause(),
            vec![Effect::PromptChanged, Effect::Sync]
        );
        assert!(state.is_clocked_in());
        assert!(state.prompt().is_none());

        let mut state = state_in_working_hours();
        return_from_idle(&mut state);
        assert_eq!(
            state.toggle_pause(),
            vec![Effect::PromptChanged, Effect::Sync]
        );
        assert!(state.is_paused());
        assert!(state.check_idle_with(1, false).is_empty());
        assert!(!state.is_clocked_in());
        state.toggle_pause();
        assert!(state.is_clocked_in());
    }

    #[test]
    fn pause_toggle_uses_the_same_transition_for_every_desktop() {
        let mut state = state_outside_working_hours();
        assert_eq!(state.toggle_pause(), vec![Effect::Sync]);
        assert!(state.is_clocked_in());
        assert_eq!(state.toggle_pause(), vec![Effect::Sync]);
        assert!(state.is_paused());
        assert!(!state.is_clocked_in());
    }

    #[test]
    fn every_offered_option_is_accepted_and_so_is_closing_the_dialog() {
        let gap = Gap {
            start: minutes_ago(20),
            end: Utc::now(),
        };
        let asked_at = gap.end;
        for kind in [
            PromptKind::Reclaim { gap },
            PromptKind::AfterHours {
                asked_at,
                away: None,
            },
            PromptKind::AfterHours {
                asked_at,
                away: Some(gap),
            },
        ] {
            let prompt = Prompt { id: 1, kind };
            let text = prompt.text();
            assert!(text.options.iter().all(|(a, _)| prompt.accepts(*a)));
            let dismissed = prompt.dismissed_answer();
            assert!(text.options.iter().any(|(a, _)| *a == dismissed));
        }
        let since = Prompt {
            id: 1,
            kind: PromptKind::AfterHours {
                asked_at,
                away: None,
            },
        };
        let clock = crate::clock::time(asked_at.with_timezone(&Local));
        assert_eq!(since.text().options[0].1, format!("Yes, since {clock}"));
    }

    // ---- Idle warning -----------------------------------------------------

    #[test]
    fn skipping_call_detection_preserves_the_idle_decision() {
        let cap = engine::MEDIA_PRESENCE_MAX_SECS;
        let long = cap + 3600;
        let around = |timeout: u64| [timeout - 121, timeout - 120, timeout - 1, timeout];
        let idle: Vec<u64> = [0, cap - 1, cap, cap + 1]
            .into_iter()
            .chain(around(900))
            .chain(around(long))
            .collect();
        let cases = [0, 900, long].into_iter().flat_map(|timeout_secs| {
            let policy = InactivityPolicy {
                timeout_secs,
                warning_secs: 120,
            };
            idle.iter().map(move |secs| (policy, *secs))
        });
        for (policy, idle_secs) in cases {
            for idle_out in [false, true] {
                for clocked_in in [false, true] {
                    if call_can_matter(policy, idle_secs, idle_out, false, || clocked_in) {
                        continue;
                    }
                    for paused in [false, true] {
                        let params = engine::IdleParams {
                            paused,
                            timeout_secs: policy.timeout_secs,
                            warning_secs: policy.warning_secs,
                            idle_secs,
                            in_call: false,
                            clocked_in,
                            idle_out,
                            idle_since_secs_ago: Some(1200),
                        };
                        assert_eq!(
                            engine::decide_idle(&params),
                            engine::decide_idle(&engine::IdleParams {
                                in_call: true,
                                ..params
                            }),
                            "{params:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn call_detection_only_reads_session_state_when_needed() {
        let policy = InactivityPolicy {
            timeout_secs: 900,
            warning_secs: 120,
        };
        let no_read = || panic!("unexpected session lookup");
        assert!(!call_can_matter(policy, 779, false, false, no_read));
        assert!(!call_can_matter(policy, 900, false, false, || false));
        assert!(call_can_matter(policy, 900, true, false, no_read));
        assert!(call_can_matter(policy, 900, false, true, no_read));
        assert!(!call_can_matter(
            policy,
            engine::MEDIA_PRESENCE_MAX_SECS,
            false,
            false,
            no_read
        ));
    }

    #[test]
    fn idle_warning_is_announced_once_and_cleared_by_input() {
        let mut state = state_in_working_hours();
        track_for(&state, 60);
        assert_eq!(state.policy_interval(), POLICY_INTERVAL);
        let effects = state.check_idle_with(800, false);
        let [Effect::IdleWarning { deadline }] = effects[..] else {
            panic!("expected one warning, got {effects:?}");
        };
        assert_eq!(state.policy_interval(), COUNTDOWN_INTERVAL);
        let left = (deadline - Utc::now()).num_seconds();
        assert!((98..=100).contains(&left), "{left}");
        state.idle_warning = Some(deadline - chrono::Duration::seconds(5));
        assert!(state.check_idle_with(805, false).is_empty());
        assert_eq!(
            state.check_idle_with(0, false),
            vec![Effect::ClearIdleWarning]
        );
        assert_eq!(state.policy_interval(), POLICY_INTERVAL);
        assert!(state.check_idle_with(0, false).is_empty());
        assert!(state.is_clocked_in());
    }

    #[test]
    fn idle_warning_never_outlives_its_reason() {
        let warned = || {
            let mut state = state_in_working_hours();
            track_for(&state, 60);
            assert_eq!(state.check_idle_with(800, false).len(), 1);
            state
        };
        let cleared = |effects: Vec<Effect>| {
            assert!(effects.contains(&Effect::ClearIdleWarning), "{effects:?}");
        };
        cleared(warned().check_idle_with(800, true)); // a call started
        cleared(warned().check_idle_with(900, false)); // the deadline passed
        cleared(warned().close_event("lock"));
        cleared(warned().prepare_for_suspend());
        cleared(warned().toggle_pause());
        let mut state = warned();
        state.config.idle_timeout_secs = 0;
        cleared(state.check_idle_with(805, false));
    }

    #[test]
    fn a_policy_change_moves_the_warning() {
        let mut state = state_in_working_hours();
        state.config.bearer_token = "clk_test_device".into();
        track_for(&state, 60);
        assert_eq!(state.check_idle_with(800, false).len(), 1);
        crate::inactivity::assign_for_test(
            &state.conn,
            &state.config,
            Some(InactivityPolicy {
                timeout_secs: 1000,
                warning_secs: 300,
            }),
        );
        let effects = state.check_idle_with(805, false);
        assert!(matches!(effects[..], [Effect::IdleWarning { .. }]));
    }

    // ---- Managed working hours --------------------------------------------

    #[test]
    fn idle_return_uses_the_schedule_already_read_for_this_tick() {
        let mut state = state_outside_working_hours();
        state.config.bearer_token = "clk_test_device".into();
        track_for(&state, 60);
        assert_eq!(state.check_idle_with(1200, false), [Effect::Sync]);
        crate::working_hours::assign_for_test(
            &state.conn,
            &state.config,
            Some(WorkingHours::Disabled),
        );
        let policy = state.refresh_policies();
        crate::working_hours::assign_for_test(&state.conn, &state.config, None);
        assert_eq!(
            state.check_idle_policy(policy, 1, false),
            [Effect::Sync, Effect::PromptChanged]
        );
        assert!(state.is_clocked_in());
        state.close_event("lock");
        state.open_event("unlock");
        assert!(state.after_hours_prompt_open());
    }

    #[test]
    fn tray_respects_team_disabling_personal_hours_without_changing_the_answer() {
        let mut state = state_outside_working_hours();
        state.config.bearer_token = "clk_test_device".into();
        state.set_after_hours_answer(false);
        crate::working_hours::assign_for_test(
            &state.conn,
            &state.config,
            Some(WorkingHours::Disabled),
        );
        assert!(!state.outside_working_hours(Local::now()));
        assert_eq!(state.after_hours_answer, Some(false));
        assert!(state.managed_hours.is_none());
    }

    #[test]
    fn tray_uses_team_hours_even_when_personal_hours_are_off() {
        use chrono::Datelike;

        let mut state = state_in_working_hours();
        state.config.bearer_token = "clk_test_device".into();
        let now = Local::now();
        let hours = WorkingHours::Scheduled {
            start: "09:00".into(),
            end: "17:00".into(),
            days: vec![now.weekday().succ().number_from_monday()],
        };
        crate::working_hours::assign_for_test(&state.conn, &state.config, Some(hours));
        assert!(state.outside_working_hours(now));
    }

    #[test]
    fn tray_uses_personal_hours_without_a_team_schedule() {
        let now = Local::now();
        assert!(state_outside_working_hours().outside_working_hours(now));
        assert!(!state_in_working_hours().outside_working_hours(now));
    }

    #[test]
    fn manager_policy_changes_the_prompt_and_removal_restores_personal_settings() {
        let mut state = state_outside_working_hours();
        state.config.bearer_token = "clk_test_device".into();
        let personal = state.config.clone();
        assert_eq!(state.open_event("start"), vec![Effect::PromptChanged]);
        crate::working_hours::assign_for_test(
            &state.conn,
            &state.config,
            Some(crate::working_hours::WorkingHours::Disabled),
        );
        state.maybe_enter_working_hours();
        assert!(state.prompt().is_none());
        assert!(state.is_clocked_in());
        assert_eq!(state.config, personal);
        state.close_event("lock");
        crate::working_hours::assign_for_test(&state.conn, &state.config, None);
        assert_eq!(state.open_event("unlock"), vec![Effect::PromptChanged]);
        assert_eq!(state.config, personal);
    }

    #[test]
    fn policy_change_keeps_an_explicit_rejection_clocked_out_until_the_next_open() {
        let mut state = state_outside_working_hours();
        state.config.bearer_token = "clk_test_device".into();
        state.open_event("start");
        answer(&mut state, PromptAnswer::NotWorking);
        assert!(!state.is_clocked_in());
        crate::working_hours::assign_for_test(
            &state.conn,
            &state.config,
            Some(crate::working_hours::WorkingHours::Disabled),
        );
        state.maybe_enter_working_hours();
        assert!(!state.is_clocked_in());
        state.open_event("unlock");
        assert!(state.is_clocked_in());
    }

    #[test]
    fn losing_a_managed_assignment_does_not_resume_an_explicit_rejection() {
        let mut state = state_outside_working_hours();
        state.config.bearer_token = "clk_test_device".into();
        state.config.work_start.clear(); // Personal hours have no prompt.
        let now = Local::now();
        let hours = crate::working_hours::WorkingHours::Scheduled {
            start: (now + chrono::Duration::hours(1))
                .format("%H:%M")
                .to_string(),
            end: (now + chrono::Duration::hours(2))
                .format("%H:%M")
                .to_string(),
            days: (1..=7).collect(),
        };
        crate::working_hours::assign_for_test(&state.conn, &state.config, Some(hours));
        assert_eq!(state.open_event("start"), vec![Effect::PromptChanged]);
        answer(&mut state, PromptAnswer::NotWorking);
        crate::working_hours::assign_for_test(&state.conn, &state.config, None);
        state.maybe_enter_working_hours();
        assert!(!state.is_clocked_in());
        state.open_event("unlock");
        assert!(state.is_clocked_in());
    }
}

use crate::config::{ClockIn, Config};

pub const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

pub const CLOCK_IN: [(ClockIn, &str); 2] = [
    (ClockIn::Automatic, "Automatic"),
    (ClockIn::Manual, "Manual"),
];
/// Shown under the Manual choice, one line each.
pub const MANUAL_HINT: [&str; 2] = [
    "Nothing is tracked until you click Clock in.",
    "Locking, sleep and inactivity still stop the clock.",
];
pub const TEAM_HINT: &str = "Set by your team";

#[cfg(any(windows, target_os = "macos", test))]
pub fn server_url(raw: &str) -> Result<String, &'static str> {
    let raw = raw.trim();
    if !raw.is_empty()
        && (!raw.contains("://")
            || raw.chars().any(char::is_whitespace)
            || !reqwest::Url::parse(raw).is_ok_and(|u| {
                matches!(u.scheme(), "http" | "https")
                    && u.has_host()
                    && u.username().is_empty()
                    && u.password().is_none()
                    && u.query().is_none()
                    && u.fragment().is_none()
            }))
    {
        return Err("Enter a valid server URL.");
    }
    Ok(Config {
        worker_url: raw.into(),
        ..Default::default()
    }
    .effective_worker_url()
    .into())
}

#[cfg(any(windows, test))]
pub fn keep_running_change(loaded: Option<bool>, touched: bool, wanted: bool) -> Option<bool> {
    (touched && loaded != Some(wanted)).then_some(wanted)
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    General,
    Hours,
    Projects,
    Account,
}

impl Tab {
    pub const ALL: [Self; 4] = [Self::General, Self::Hours, Self::Projects, Self::Account];

    /// The tab before or after this one, going round.
    pub fn next(self, backwards: bool) -> Self {
        let step = if backwards { Self::ALL.len() - 1 } else { 1 };
        Self::ALL[(self as usize + step) % Self::ALL.len()]
    }
}

/// Something that reacts to the mouse or takes keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Tab(Tab),
    SignIn,
    /// A native child control, by id.
    #[cfg(windows)]
    Child(i32),
    ClockIn(ClockIn),
    Stepper(Amount),
    /// The − or + (true) button inside a stepper. Not a tab stop of its own.
    Step(Amount, bool),
    /// Personal work start (0) or end (1).
    Time(usize),
    Day(usize),
    Autostart,
    #[cfg(windows)]
    KeepRunning,
    Projects,
    Rail,
    /// Index into RingStyle::ALL.
    RailRing(usize),
    /// Index into ShowName::ALL.
    RailName(usize),
    /// Index into Theme::ALL.
    Theme(usize),
    Cancel,
    Save,
    #[cfg(windows)]
    Scrollbar,
}

/// A number set with a stepper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Amount {
    IdleTimeout,
    DailyGoal,
}

pub const MAX_IDLE_MINUTES: u64 = 240;
pub const MAX_GOAL_HOURS: f64 = 24.0;
pub const MINUTES_PER_DAY: i32 = 24 * 60;
/// What a personal work time starts from when it is turned back on.
pub const DEFAULT_TIMES: [u32; 2] = [9 * 60, 17 * 60];
pub const TIME_LABELS: [&str; 2] = ["Work start", "Work end"];

/// The values that have no native control behind them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Schedule {
    /// Kept in seconds so that a hand-written value survives an unrelated Save.
    pub idle_secs: u64,
    pub goal_hours: f64,
    /// Personal work start and end in minutes since midnight; `None` is off.
    pub times: [Option<u32>; 2],
}

impl Schedule {
    pub fn from_config(c: &Config) -> Self {
        // "nan" and "inf" are valid TOML, but `Config::to_toml` cannot write them back.
        let goal_ok = c.target_hours.is_finite() && c.target_hours > 0.0;
        Self {
            idle_secs: c.idle_timeout_secs,
            goal_hours: if goal_ok { c.target_hours } else { 0.0 },
            times: [&c.work_start, &c.work_end].map(|time| parse_hhmm(time)),
        }
    }

    /// `HH:MM` for the config file, or blank when off.
    #[cfg(any(windows, test))]
    pub fn time_text(&self, i: usize) -> String {
        self.times[i].map(format_hhmm).unwrap_or_default()
    }

    /// The text shown in a schedule field, and whether the field is off.
    pub fn label(&self, hit: Hit, twelve: bool) -> (String, bool) {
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
    pub fn step(&mut self, hit: Hit, up: bool) -> bool {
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
                    Some(time) => {
                        step_to_multiple(time as i32, 15, up).rem_euclid(MINUTES_PER_DAY) as u32
                    }
                    None => DEFAULT_TIMES[i],
                };
                self.times[i] = Some(time);
            }
            _ => {}
        }
        *self != before
    }

    #[cfg(any(windows, test))]
    pub fn turn_off(&mut self, hit: Hit) {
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
pub struct Switches {
    pub clock_in: ClockIn,
    pub days: [bool; 7],
    pub autostart: bool,
    #[cfg(windows)]
    pub keep_running: bool,
    pub projects: bool,
    pub rail: bool,
    /// Index into RingStyle::ALL.
    pub rail_ring: usize,
    /// Index into ShowName::ALL.
    pub rail_name: usize,
    /// Index into the platform theme choices.
    pub theme: usize,
}

impl Switches {
    fn slot(&mut self, hit: Hit) -> Option<&mut bool> {
        match hit {
            Hit::Day(i) => self.days.get_mut(i),
            Hit::Autostart => Some(&mut self.autostart),
            #[cfg(windows)]
            Hit::KeepRunning => Some(&mut self.keep_running),
            Hit::Projects => Some(&mut self.projects),
            Hit::Rail => Some(&mut self.rail),
            _ => None,
        }
    }

    /// Whether `hit` is on; `None` when it is not a switch.
    pub fn get(mut self, hit: Hit) -> Option<bool> {
        match hit {
            Hit::ClockIn(mode) => Some(self.clock_in == mode),
            Hit::RailRing(i) => Some(self.rail_ring == i),
            Hit::RailName(i) => Some(self.rail_name == i),
            Hit::Theme(i) => Some(self.theme == i),
            _ => self.slot(hit).copied(),
        }
    }

    /// Flip or choose `hit`. Returns false when it is not a switch.
    pub fn toggle(&mut self, hit: Hit) -> bool {
        match hit {
            Hit::ClockIn(mode) => {
                self.clock_in = mode;
                return true;
            }
            Hit::RailRing(i) => {
                self.rail_ring = i;
                return true;
            }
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

    pub fn work_days(&self) -> Vec<String> {
        DAYS.iter()
            .zip(self.days)
            .filter(|(_, on)| *on)
            .map(|(day, _)| day.to_string())
            .collect()
    }
}

/// Only a personal, automatic schedule needs its time fields read and validated.
pub fn edited_config(
    existing: Config,
    schedule: Schedule,
    switches: Switches,
    worker_url: &str,
    token: &str,
    managed: bool,
    times: impl FnOnce() -> Result<[String; 2], &'static str>,
) -> Result<Config, &'static str> {
    let mut cfg = Config {
        worker_url: worker_url.trim().into(),
        idle_timeout_secs: schedule.idle_secs,
        target_hours: schedule.goal_hours,
        clock_in: switches.clock_in,
        ..existing
    };
    // The saved token is never shown, so an empty box means keep it.
    if !token.trim().is_empty() {
        cfg.bearer_token = token.trim().into();
    }
    if !managed && cfg.clock_in == ClockIn::Automatic {
        [cfg.work_start, cfg.work_end] = times()?;
        cfg.work_days = switches.work_days();
    }
    Ok(cfg)
}

/// Parse a 24-hour `H:MM` or `HH:MM` time into minutes since midnight.
pub fn parse_hhmm(s: &str) -> Option<u32> {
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

#[derive(Clone, Copy)]
pub struct Palette {
    pub window: u32,
    pub card: u32,
    pub border: u32,
    pub input: u32,
    pub input_border: u32,
    pub text: u32,
    pub text_dim: u32,
    pub button: u32,
    /// Track of a switch that is off.
    pub switch_off: u32,
    /// Background and text of the green "Connected" pill.
    pub connected: (u32, u32),
}

impl Palette {
    pub fn new(dark: bool) -> Self {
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

pub const TABS: [(Tab, &str, i32); 4] = [
    (Tab::General, "General", 72),
    (Tab::Hours, "Hours", 64),
    (Tab::Projects, "Projects", 76),
    (Tab::Account, "Account", 76),
];

pub fn selected_days(c: &Config) -> [bool; 7] {
    c.selected_days()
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

#[cfg(test)]
mod tests {
    use super::*;
    const IDLE: Hit = Hit::Stepper(Amount::IdleTimeout);
    const GOAL: Hit = Hit::Stepper(Amount::DailyGoal);

    #[test]
    fn server_url_accepts_a_blank_or_an_http_endpoint() {
        assert_eq!(
            server_url("  ").unwrap(),
            Config::default().effective_worker_url()
        );
        for url in ["http://example.org:8000", "https://example.org/api"] {
            assert_eq!(server_url(&format!(" {url} ")).unwrap(), url);
        }
        for url in [
            "example.org",
            "https://",
            "ftp://example.org",
            "https://example.org/a b",
            "https://me@example.org",
            "https://:pw@example.org",
            "https://example.org?q",
            "https://example.org#part",
        ] {
            assert_eq!(server_url(url), Err("Enter a valid server URL."), "{url}");
        }
    }

    #[test]
    fn keep_running_respects_edits_before_and_after_the_query() {
        for wanted in [false, true] {
            for loaded in [None, Some(false), Some(true)] {
                assert_eq!(keep_running_change(loaded, false, wanted), None);
            }
            assert_eq!(keep_running_change(None, true, wanted), Some(wanted));
            assert_eq!(
                keep_running_change(Some(!wanted), true, wanted),
                Some(wanted)
            );
            assert_eq!(keep_running_change(Some(wanted), true, wanted), None);
        }
    }

    #[test]
    fn manual_and_managed_saves_keep_personal_hours_without_parsing_hidden_fields() {
        let loaded = Config {
            bearer_token: "clk_saved".into(),
            work_start: "8:30".into(),
            work_end: "16:45".into(),
            work_days: vec!["tue".into(), "Sun".into()],
            ..Default::default()
        };
        let schedule = Schedule {
            idle_secs: 300,
            goal_hours: 6.5,
            times: [None, Some(18 * 60)],
        };
        let mut switches = Switches {
            days: selected_days(&loaded),
            ..Default::default()
        };
        switches.toggle(Hit::Day(0));
        switches.toggle(Hit::ClockIn(ClockIn::Manual));
        let url = " https://x.example ";
        let manual = Config {
            worker_url: "https://x.example".into(),
            idle_timeout_secs: 300,
            target_hours: 6.5,
            clock_in: ClockIn::Manual,
            ..loaded.clone()
        };
        let invalid = || Err("Enter a valid time.");
        for managed in [false, true] {
            assert_eq!(
                edited_config(
                    loaded.clone(),
                    schedule,
                    switches,
                    url,
                    " ",
                    managed,
                    invalid
                ),
                Ok(manual.clone())
            );
        }
        switches.toggle(Hit::ClockIn(ClockIn::Automatic));
        let save = |managed, times| {
            edited_config(
                manual.clone(),
                schedule,
                switches,
                url,
                " clk_new ",
                managed,
                || times,
            )
        };
        let automatic = Config {
            clock_in: ClockIn::Automatic,
            bearer_token: "clk_new".into(),
            ..manual.clone()
        };
        assert_eq!(save(true, invalid()), Ok(automatic.clone()));
        assert_eq!(save(false, invalid()), Err("Enter a valid time."));
        let times = [schedule.time_text(0), schedule.time_text(1)];
        assert_eq!(
            save(false, Ok(times)),
            Ok(Config {
                work_start: String::new(),
                work_end: "18:00".into(),
                work_days: vec!["Mon".into(), "Tue".into(), "Sun".into()],
                ..automatic
            })
        );
    }

    #[test]
    fn days_round_trip() {
        let c = Config {
            work_days: vec!["tue".into(), "SUN".into()],
            ..Default::default()
        };
        let switches = Switches {
            days: selected_days(&c),
            ..Default::default()
        };
        assert_eq!(switches.work_days(), ["Tue", "Sun"]);
    }

    #[test]
    fn hand_written_days_survive_a_save() {
        let c = Config {
            work_days: vec!["Monday".into(), "thurs".into(), "7".into()],
            ..Default::default()
        };
        let switches = Switches {
            days: selected_days(&c),
            ..Default::default()
        };
        assert_eq!(switches.work_days(), ["Mon", "Thu", "Sun"]);
    }

    #[test]
    fn clock_in_is_a_choice_of_one() {
        let mut switches = Switches::default();
        let chosen = |s: Switches| CLOCK_IN.map(|(mode, _)| s.get(Hit::ClockIn(mode)));
        assert_eq!(chosen(switches), [Some(true), Some(false)]);
        // Choosing the one that is already on does not turn it off.
        for _ in 0..2 {
            assert!(switches.toggle(Hit::ClockIn(ClockIn::Manual)));
            assert_eq!(chosen(switches), [Some(false), Some(true)]);
        }
        assert!(switches.toggle(Hit::ClockIn(ClockIn::Automatic)));
        assert_eq!(switches, Switches::default());
    }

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
}

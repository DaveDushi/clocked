//! The tray card shown from the Windows taskbar and the Mac menu bar.
use crate::desktop::DesktopState;
use crate::icon::TrayState;
use crate::palette::{blend, parse_hex, Palette, AMBER, GREEN, INK};
use crate::projects;
use chrono::{Local, Utc};

// Logical (96 DPI) metrics.
pub const WIDTH: i32 = 304;
pub const HEIGHT: i32 = 196;
pub const PAD: i32 = 16;
pub const ANCHOR_GAP: i32 = 10;
pub const EDGE_MARGIN: i32 = 12;

#[repr(usize)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlyoutAction {
    TogglePause = 1,
    OpenTimesheet = 2,
    SyncNow = 3,
    OpenSettings = 4,
    SignIn = 5,
    OpenMenu = 6,
    PickTeam = 7,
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
            7 => Self::PickTeam,
            _ => return None,
        })
    }

    /// Actions that open something else dismiss the card; the rest update it in place.
    pub fn dismisses(self) -> bool {
        !matches!(self, Self::TogglePause | Self::SyncNow | Self::PickTeam)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FlyoutSnapshot {
    pub state: TrayState,
    /// Seconds tracked today at the moment the snapshot was taken.
    pub today_secs: i64,
    pub target_hours: f64,
    pub subtitle: String,
    pub configured: bool,
    pub has_timesheet_url: bool,
    pub syncing: bool,
    /// Name and colour of the active project.
    pub project: Option<(String, u32)>,
    /// Who the hours go to, when there is a choice.
    pub team: Option<String>,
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

pub fn format_target(hours: f64) -> String {
    if hours.fract().abs() < 1e-9 {
        format!("/ {}h", hours as i64)
    } else {
        format!("/ {hours:.1}h")
    }
}

pub struct PillStyle {
    pub label: &'static str,
    pub bg: u32,
    pub text: u32,
    pub dot: u32,
}

pub fn pill_style(state: TrayState, dark: bool) -> PillStyle {
    let (label, dot, light_colors, dark_colors) = match state {
        TrayState::Tracking | TrayState::ClockedIn => (
            if state == TrayState::ClockedIn {
                "Clocked in"
            } else {
                "Tracking"
            },
            GREEN,
            (0xE6F7EC, 0x15803D),
            (0x1B3527, 0x4ADE80),
        ),
        TrayState::Paused => ("Paused", AMBER, (0xFDF2E0, 0xB4690E), (0x382B19, 0xF5B95C)),
        TrayState::Idle | TrayState::ClockedOut => (
            if state == TrayState::ClockedOut {
                "Clocked out"
            } else {
                "Idle"
            },
            0x8B91A0,
            (0xEFEDE8, 0x646873),
            (0x2B2E3A, 0x9BA1B0),
        ),
    };
    let (bg, text) = if dark { dark_colors } else { light_colors };
    PillStyle {
        label,
        bg,
        text,
        dot,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FooterButton {
    pub action: FlyoutAction,
    pub label: &'static str,
    pub left: i32,
    pub width: i32,
    pub enabled: bool,
}

impl FlyoutSnapshot {
    pub fn new(core: &DesktopState, syncing: bool) -> Self {
        let now = Utc::now();
        let config = &core.config;
        let state = TrayState::of(core);
        let subtitle = match state {
            TrayState::ClockedIn | TrayState::ClockedOut => core.status_line(),
            TrayState::Tracking => {
                if let Some(started) = core.session_started_local() {
                    format!("Tracking since {}", crate::clock::time(started))
                } else {
                    "Tracking".to_string()
                }
            }
            TrayState::Paused => "Paused · Not logging time".to_string(),
            TrayState::Idle
                if config.within_working_hours(now.with_timezone(&Local)) == Some(false) =>
            {
                "Idle · Outside working hours".to_string()
            }
            TrayState::Idle => "Not tracking".to_string(),
        };
        let view = projects::view(&core.conn).unwrap_or_default();
        FlyoutSnapshot {
            state,
            today_secs: crate::db::today_total_secs(&core.conn, now).unwrap_or(0),
            target_hours: config.target_hours,
            subtitle,
            configured: config.is_configured(),
            has_timesheet_url: !config.effective_worker_url().trim().is_empty(),
            syncing,
            team: (config.is_configured() && view.several_scopes).then_some(view.scope_name),
            project: view
                .active
                .map(|p| (p.name, parse_hex(&p.color).unwrap_or(AMBER))),
        }
    }

    pub fn counter_color(&self, palette: &Palette) -> u32 {
        match self.state {
            TrayState::Tracking | TrayState::ClockedIn => palette.text,
            TrayState::Paused | TrayState::Idle | TrayState::ClockedOut => {
                blend(palette.card, palette.text, 0.68)
            }
        }
    }

    pub fn primary(
        state: TrayState,
        dark: bool,
        hot: bool,
        pressed: bool,
    ) -> (&'static str, u32, u32) {
        let (label, fill, text) = match (state, dark) {
            (TrayState::ClockedIn, _) => (
                "Clock out",
                if dark { 0x323644 } else { 0x181A22 },
                0xFFFFFF,
            ),
            (TrayState::ClockedOut, _) => ("Clock in", AMBER, INK),
            (TrayState::Tracking, false) => ("Pause tracking", 0x181A22, 0xFFFFFF),
            (TrayState::Tracking, true) => ("Pause tracking", 0x323644, 0xFFFFFF),
            (TrayState::Paused, _) => ("Resume tracking", AMBER, INK),
            (TrayState::Idle, _) => ("Start tracking", AMBER, INK),
        };
        let fill = if hot {
            blend(fill, if pressed { 0 } else { 0xFFFFFF }, 0.12)
        } else {
            fill
        };
        (label, fill, text)
    }

    pub fn footer(
        &self,
        px: impl Fn(i32) -> i32,
        measure: impl Fn(&str) -> i32,
    ) -> Vec<FooterButton> {
        let (left, right) = (px(PAD), px(WIDTH) - px(PAD));
        let button = |action, label, left, width, enabled| FooterButton {
            action,
            label,
            left,
            width,
            enabled,
        };
        let label_width = |label: &str| measure(label) + px(16);
        // Buttons overhang the padding by their own inset so the labels line up
        // with the card's content edges.
        let mut footer = Vec::new();
        let left_button = if !self.configured {
            Some((FlyoutAction::SignIn, "Sign in"))
        } else if self.has_timesheet_url {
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
        if self.configured {
            let label = if self.syncing { "Syncing…" } else { "Sync" };
            let sync_width = label_width(label);
            footer.push(button(
                FlyoutAction::SyncNow,
                label,
                cursor - sync_width,
                sync_width,
                !self.syncing,
            ));
        }

        footer
    }
}

impl FooterButton {
    pub fn colors(
        self,
        p: &Palette,
        over: bool,
        pressed: Option<FlyoutAction>,
    ) -> (Option<u32>, u32) {
        let fill = if !self.enabled || !over {
            None
        } else {
            match pressed {
                Some(a) if a == self.action => Some(blend(p.hover, p.text, 0.08)),
                None => Some(p.hover),
                _ => None,
            }
        };
        let ink = if !self.enabled {
            blend(p.card, p.text_dim, 0.7)
        } else if over {
            p.text
        } else {
            p.text_dim
        };
        (fill, ink)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            FlyoutAction::PickTeam,
        ] {
            assert_eq!(FlyoutAction::from_usize(action as usize), Some(action));
        }
        assert_eq!(FlyoutAction::from_usize(0), None);
        assert_eq!(FlyoutAction::from_usize(8), None);
    }

    #[test]
    fn only_actions_on_the_card_keep_it_open() {
        use FlyoutAction::*;
        for action in [TogglePause, SyncNow, PickTeam] {
            assert!(!action.dismisses());
        }
        for action in [OpenTimesheet, OpenSettings, SignIn, OpenMenu] {
            assert!(action.dismisses());
        }
    }

    #[test]
    fn manual_pill_tooltip_and_button_follow_the_session() {
        for (state, label, action) in [
            (TrayState::ClockedIn, "Clocked in", "Clock out"),
            (TrayState::ClockedOut, "Clocked out", "Clock in"),
        ] {
            assert!(state.tip(0).contains(label));
            for dark in [false, true] {
                assert_eq!(pill_style(state, dark).label, label);
                assert_eq!(FlyoutSnapshot::primary(state, dark, false, false).0, action);
            }
        }
    }

    #[test]
    fn footer_shows_only_available_actions() {
        use FlyoutAction::*;
        let mut snapshot = FlyoutSnapshot {
            state: TrayState::Idle,
            today_secs: 0,
            target_hours: 8.,
            subtitle: String::new(),
            configured: false,
            has_timesheet_url: true,
            syncing: false,
            project: None,
            team: None,
        };
        let enabled = |s: &FlyoutSnapshot| {
            let mut footer = s.footer(|i| i, |label| label.chars().count() as i32 * 6);
            footer.sort_by_key(|b| b.left);
            assert!(footer
                .windows(2)
                .all(|b| b[0].left + b[0].width <= b[1].left));
            footer
                .into_iter()
                .filter(|b| b.enabled)
                .map(|b| b.action)
                .collect::<Vec<_>>()
        };
        assert_eq!(enabled(&snapshot), [SignIn, OpenSettings, OpenMenu]);
        snapshot.configured = true;
        assert_eq!(
            enabled(&snapshot),
            [OpenTimesheet, SyncNow, OpenSettings, OpenMenu]
        );
        snapshot.syncing = true;
        assert_eq!(enabled(&snapshot), [OpenTimesheet, OpenSettings, OpenMenu]);
        snapshot.has_timesheet_url = false;
        assert_eq!(enabled(&snapshot), [OpenSettings, OpenMenu]);
    }
}

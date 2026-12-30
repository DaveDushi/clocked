//! macOS UI layer: the `NSApplication` run loop that mirrors what the Windows
//! `window.rs` does — observes sleep/wake and screen lock/unlock, hosts a status
//! bar (menu bar) item, and drives the heartbeat / sync / update timers. Clock
//! decisions come from the shared [`crate::engine`], so behavior matches Windows.
//!
//! The shared state machine owns tracking policy; this module only adapts its
//! effects to AppKit and macOS services.

mod drawing;
mod hotkey;
mod panel;
mod popup;
mod runloop;
mod settings;

use crate::{
    db,
    edge::{
        actions::{Actions, Change, META_RAIL_PINNED, META_RAIL_POSITION},
        Board, RailAction, RailPrefs,
    },
    palette::META_THEME,
    projects,
};
use objc2_foundation::NSPoint;

/// The stored names, in the order Settings shows them.
const THEMES: [&str; 3] = ["mac", "light", "dark"];

/// Portable clock state machine for macOS. Holds no AppKit handles — the run
/// loop calls these methods in response to observers and timers, and performs the
/// UI side effects (notify / prompt) the returned intents imply. Deliberately a
/// close analog of the Windows `AppState` so the two can converge on `engine`.
pub struct AppState {
    core: crate::desktop::DesktopState,
    sync: crate::sync::Queue,
    board: Board,
    actions: Actions,
    shortcut: Option<hotkey::Hotkey>,
    theme: String,
    menu: Option<RailAction>,
    /// What the menu's project list currently shows.
    shown_projects: Option<crate::projects::View>,
}

impl AppState {
    pub fn new() -> Self {
        let mut core = crate::desktop::DesktopState::new();
        core.keep_questions_until_answered();
        let mut board = Board::default();
        if db::meta_get(&core.conn, META_RAIL_PINNED)
            .ok()
            .flatten()
            .as_deref()
            == Some("1")
        {
            board.rail.pinned = true;
            board.rail.expand();
        }
        board
            .rail
            .set_prefs(RailPrefs::load(&core.conn).unwrap_or_default());
        let theme = db::meta_get(&core.conn, META_THEME)
            .ok()
            .flatten()
            .unwrap_or_default();
        Self {
            core,
            board,
            theme,
            actions: Actions::default(),
            shortcut: None,
            menu: None,
            sync: Default::default(),
            shown_projects: None,
        }
    }

    fn apply_effects(&mut self, effects: Vec<crate::desktop::Effect>) {
        for effect in effects {
            match effect {
                crate::desktop::Effect::Sync => self.start_sync(false),
                crate::desktop::Effect::Notify(body) => runloop::notify("clocked", &body),
                crate::desktop::Effect::PromptChanged => {
                    self.board.set_prompt(self.core.prompt().copied())
                }
                crate::desktop::Effect::IdleWarning { deadline } => {
                    self.board.idle_deadline = Some(deadline)
                }
                crate::desktop::Effect::ClearIdleWarning => self.board.idle_deadline = None,
            }
        }
        self.board.rail.tracking = self.core.is_clocked_in();
        self.board.rail.paused = self.core.is_paused();
        self.board.rail.manual = self.core.is_manual();
    }

    fn start_sync(&mut self, manual: bool) {
        if let Err(text) = self.core.begin_sync(&mut self.sync) {
            if manual {
                runloop::notify("clocked", text);
            }
            return;
        }
        crate::sync::spawn(self.core.config.clone(), manual, runloop::sync_done);
    }

    pub(crate) fn on_startup(&mut self) {
        crate::live::start(&self.core.config, runloop::live_hint);
        let effects = self.core.startup(true);
        self.apply_effects(effects);
        self.check_for_updates();
        self.refresh_projects();
    }

    /// Redraw the project list if a click, a sync or the command line changed it.
    fn refresh_projects(&mut self) {
        let conn = &self.core.conn;
        let view = match projects::view(conn) {
            Ok(v) => v,
            Err(e) => return crate::logln!("projects error: {e}"),
        };
        let enabled = view.in_use();
        if self.shown_projects.as_ref() != Some(&view) {
            if enabled != self.board.rail.view.is_some() {
                self.shortcut = if enabled {
                    hotkey::Hotkey::register()
                } else {
                    None
                };
                self.board.rail.hotkey = self.shortcut.is_some();
            }
            self.board.rail.set_view(enabled.then_some(view.clone()));
            self.shown_projects = Some(view);
        }
        self.board.rail.goal = self.core.goal_minutes();
        if enabled {
            match projects::today(conn, chrono::Utc::now()) {
                Ok(today) => self.board.rail.today = today,
                Err(e) => crate::logln!("projects error: {e}"),
            }
            match projects::morning_peek(conn, chrono::Local::now()) {
                Ok(Some(_)) => self.board.rail.peek(),
                Ok(None) => {}
                Err(e) => crate::logln!("projects error: {e}"),
            }
        }
    }

    fn anchor(&self) -> Option<NSPoint> {
        let raw = db::meta_get(&self.core.conn, META_RAIL_POSITION).ok()??;
        let (x, y) = raw.split_once(',')?;
        Some(NSPoint::new(x.parse().ok()?, y.parse().ok()?))
    }

    fn rail_action(&mut self, action: RailAction) {
        match action {
            RailAction::TogglePause => self.toggle_pause_cmd(),
            RailAction::Menu | RailAction::PickTeam => self.menu = Some(action),
            _ => match self.actions.apply(&self.core.conn, action) {
                Ok(Change::Saved) => {}
                Ok(Change::Denied) => {
                    runloop::notify("clocked", "You can't add that project here.")
                }
                Ok(Change::Projects { start, strip }) => {
                    if let Some(start) = start {
                        self.board.rail.set_start(start);
                    }
                    self.board.rail.set_strip(strip);
                    self.refresh_projects();
                    self.start_sync(false);
                }
                Err(e) => {
                    crate::logln!("projects error: {e}");
                    runloop::notify("clocked", "Couldn't save that. Try again.");
                }
            },
        }
    }

    fn set_rail_prefs(&mut self, prefs: RailPrefs) -> rusqlite::Result<()> {
        // Applying hidden preferences again would close a rail opened with ⌃⌥P.
        if prefs == self.board.rail.prefs {
            return Ok(());
        }
        prefs.save(&self.core.conn)?;
        self.board.rail.set_prefs(prefs);
        Ok(())
    }

    fn toggle_rail_hidden(&mut self) -> rusqlite::Result<()> {
        let prefs = self.board.rail.prefs;
        self.set_rail_prefs(RailPrefs {
            hidden: !prefs.hidden,
            ..prefs
        })
    }

    /// `index` is into [`THEMES`].
    fn set_theme(&mut self, index: usize) -> rusqlite::Result<()> {
        let theme = THEMES[index];
        db::meta_set(&self.core.conn, META_THEME, theme)?;
        self.theme = theme.into();
        Ok(())
    }

    fn select_team(&self, team: String) {
        let cfg = self.core.config.clone();
        std::thread::spawn(move || match projects::switch_team(&cfg, &team) {
            Ok(()) => runloop::team_changed(),
            Err(e) => {
                crate::logln!("team switch error: {e}");
                runloop::notify(
                    "clocked",
                    "Couldn't switch. Check your connection and try again.",
                );
            }
        });
    }

    pub(crate) fn heartbeat_tick(&mut self) {
        let effects = self.core.heartbeat();
        self.apply_effects(effects);
    }

    pub(crate) fn policy_tick(&mut self) {
        let effects = self.core.policy_tick();
        self.apply_effects(effects);
        self.refresh_projects();
    }

    pub(crate) fn open_cmd(&mut self, reason: &'static str) {
        let effects = self.core.wake(reason);
        self.apply_effects(effects);
    }

    pub(crate) fn close_cmd(&mut self, reason: &'static str) {
        let effects = if reason == "suspend" {
            self.core.prepare_for_suspend()
        } else {
            self.core.close_event(reason)
        };
        self.apply_effects(effects);
    }

    pub(crate) fn sync_now(&mut self) {
        self.start_sync(true);
    }

    pub(crate) fn toggle_pause_cmd(&mut self) {
        self.toggle_shown_cmd(None);
    }

    fn toggle_shown_cmd(&mut self, shown_clocked_in: Option<bool>) {
        let effects = match shown_clocked_in {
            Some(shown) => self.core.toggle_shown(Some(shown)),
            None => self.core.toggle_pause(),
        };
        self.apply_effects(effects);
        self.refresh_projects();
    }

    pub(crate) fn quit(&mut self) {
        self.core.shutdown_and_sync("quit");
    }

    pub(crate) fn answer_prompt(&mut self, id: u64, answer: crate::desktop::PromptAnswer) {
        let effects = self.core.answer_prompt(id, answer);
        self.apply_effects(effects);
    }

    pub(crate) fn open_timesheet(&mut self) {
        let config = self.core.config.clone();
        let fallback = config.effective_worker_url().to_string();
        if fallback.trim().is_empty() {
            return;
        }
        std::thread::spawn(move || {
            let url = crate::sync::desktop_login_url(&config).unwrap_or(fallback);
            let _ = std::process::Command::new("open").arg(url).status();
        });
    }

    pub(crate) fn check_for_updates(&mut self) {
        std::thread::spawn(|| match crate::update::check_latest() {
            Ok(crate::update::UpdateStatus::Available { version, .. }) => {
                crate::logln!("update available: v{version}");
                runloop::notify(
                    "clocked update available",
                    &format!(
                        "Version v{version} is ready — download at {}",
                        crate::update::DOWNLOAD_URL
                    ),
                );
            }
            Ok(_) => {}
            Err(e) => crate::logln!("update check error: {e}"),
        });
    }

    /// Sign in through the browser; the run loop hands the outcome back.
    pub(crate) fn sign_in(&self) {
        self.sign_in_at(self.core.config.effective_worker_url().to_string());
    }

    fn sign_in_at(&self, server: String) {
        crate::signin::start(
            server,
            |url| {
                let _ = std::process::Command::new("open").arg(url).status();
            },
            runloop::sign_in_done,
        );
    }

    pub(crate) fn sign_in_finished(
        &mut self,
        result: Result<crate::signin::SignedIn, String>,
    ) -> bool {
        let effects = self.core.finish_sign_in(result);
        let saved = effects
            .iter()
            .any(|effect| matches!(effect, crate::desktop::Effect::Sync));
        self.apply_effects(effects);
        saved
    }

    pub(crate) fn set_start_at_login(&mut self, enable: bool) -> bool {
        let result = if enable {
            crate::autostart::enable()
        } else {
            crate::autostart::disable()
        };
        if let Err(e) = result {
            crate::logln!("start-at-login toggle error: {e}");
        }
        crate::autostart::is_enabled()
    }

    pub(crate) fn start_at_login_enabled(&self) -> bool {
        crate::autostart::is_enabled()
    }
}

/// Entry point for the macOS build. Delegates to the AppKit run loop.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    runloop::run()
}

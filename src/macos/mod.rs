//! macOS UI layer: the `NSApplication` run loop that mirrors what the Windows
//! `window.rs` does — observes sleep/wake and screen lock/unlock, hosts a status
//! bar (menu bar) item, and drives the heartbeat / sync / update timers. Clock
//! decisions come from the shared [`crate::engine`], so behavior matches Windows.
//!
//! The shared state machine owns tracking policy; this module only adapts its
//! effects to AppKit and macOS services.

mod runloop;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Blocking-sync budget on quit/power-off, mirroring the Windows shutdown path.
const SHUTDOWN_SYNC_TIMEOUT: Duration = Duration::from_secs(3);

/// Portable clock state machine for macOS. Holds no AppKit handles — the run
/// loop calls these methods in response to observers and timers, and performs the
/// UI side effects (notify / prompt) the returned intents imply. Deliberately a
/// close analog of the Windows `AppState` so the two can converge on `engine`.
pub struct AppState {
    core: crate::desktop::DesktopState,
    syncing: Arc<AtomicBool>,
    /// What the menu's project list currently shows.
    shown_projects: Option<crate::projects::View>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            core: crate::desktop::DesktopState::new(),
            syncing: Arc::new(AtomicBool::new(false)),
            shown_projects: None,
        }
    }

    fn apply_effects(&mut self, effects: Vec<crate::desktop::Effect>) {
        for effect in effects {
            match effect {
                crate::desktop::Effect::Sync => self.start_sync(false),
                crate::desktop::Effect::Notify(body) => runloop::notify("clocked", &body),
                crate::desktop::Effect::PromptChanged => runloop::prompt_changed(),
                crate::desktop::Effect::IdleWarning { deadline } => {
                    runloop::notify("clocked", &crate::desktop::idle_warning_text(deadline))
                }
                // A delivered notification cannot be taken back.
                crate::desktop::Effect::ClearIdleWarning => {}
            }
        }
    }

    fn start_sync(&mut self, manual: bool) {
        if !self.core.config.is_configured() {
            if manual {
                runloop::notify(
                    "clocked",
                    "Sign in first: click the clocked icon and choose Sign in.",
                );
            }
            return;
        }
        if self.syncing.swap(true, Ordering::SeqCst) {
            if manual {
                runloop::notify("clocked", "Sync already in progress…");
            }
            return;
        }
        runloop::spawn_sync(self.core.config.clone(), Arc::clone(&self.syncing), manual);
    }

    pub(crate) fn on_startup(&mut self) {
        let effects = self.core.startup(true);
        self.apply_effects(effects);
        self.check_for_updates();
        self.refresh_projects();
    }

    /// Redraw the project list if a click, a sync or the command line changed it.
    fn refresh_projects(&mut self) {
        match crate::projects::view(&self.core.conn) {
            Ok(view) if self.shown_projects.as_ref() != Some(&view) => {
                runloop::show_projects(&view);
                self.shown_projects = Some(view);
            }
            Ok(_) => {}
            Err(e) => crate::logln!("projects error: {e}"),
        }
    }

    /// Work on `project` from now on, or on none.
    pub(crate) fn pick_project(&mut self, project: Option<String>) {
        let now = chrono::Utc::now();
        if let Err(e) = crate::projects::switch(&self.core.conn, project.as_deref(), now) {
            crate::logln!("projects error: {e}");
        }
        self.refresh_projects();
        self.start_sync(false);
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
        let effects = self.core.open_event(reason);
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
        let effects = self.core.toggle_pause();
        self.apply_effects(effects);
    }

    pub(crate) fn quit(&mut self) {
        if self.core.shutdown("quit") && self.core.config.is_configured() {
            match crate::sync::run_blocking(&self.core.config, SHUTDOWN_SYNC_TIMEOUT, false) {
                Ok(n) if n > 0 => crate::logln!("synced {n} item(s) before exit"),
                Ok(_) => {}
                Err(e) => crate::logln!("shutdown sync error: {e}"),
            }
        }
    }

    pub(crate) fn prompt(&self) -> Option<crate::desktop::Prompt> {
        self.core.prompt().copied()
    }

    pub(crate) fn answer_prompt(&mut self, id: u64, answer: crate::desktop::PromptAnswer) {
        let effects = self.core.answer_prompt(id, answer);
        self.apply_effects(effects);
    }

    pub(crate) fn open_timesheet(&mut self, work: bool) {
        let config = self.core.config.clone();
        let fallback = config.effective_worker_url().to_string();
        if fallback.trim().is_empty() {
            return;
        }
        std::thread::spawn(move || {
            let mut url = crate::sync::desktop_login_url(&config).unwrap_or(fallback);
            if work {
                url.push_str("#work");
            }
            let _ = std::process::Command::new("open").arg(url).spawn();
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
        crate::signin::start(
            self.core.config.effective_worker_url().to_string(),
            |url| {
                let _ = std::process::Command::new("open").arg(url).spawn();
            },
            runloop::sign_in_done,
        );
    }

    pub(crate) fn sign_in_finished(&mut self, result: Result<crate::signin::SignedIn, String>) {
        let effects = self.core.finish_sign_in(result);
        self.apply_effects(effects);
    }

    pub(crate) fn set_sync_token(&mut self, token: String) {
        self.core.config.bearer_token = token;
        if let Err(e) = self.core.config.save() {
            crate::logln!("save token error: {e}");
            return;
        }
        self.core.reload();
        self.start_sync(false);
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

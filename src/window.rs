//! Hidden top-level Win32 window: the single message loop that captures power,
//! session (lock/unlock), and shutdown events, hosts the tray icon, and drives
//! the heartbeat/sync timers.
//!
//! NOTE: a *top-level* window is required — message-only (`HWND_MESSAGE`)
//! windows never receive `WM_POWERBROADCAST`. The window is created but never
//! shown.

use std::time::{Duration, Instant};

use chrono::{Local, Utc};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::RegisterSuspendResumeNotification;
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};
use windows::Win32::UI::Shell::{ShellExecuteW, NOTIFYICONDATAW};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::desktop::{format_duration, idle_warning_text, Effect};
use crate::edge::{RailAction, RailPrefs, Start, Strip};
use crate::events::{map_power, map_session, Action};
use crate::flyout::{FlyoutAction, FlyoutSnapshot};
use crate::projects::{self, Choice, Removed, Switched};
use crate::tray::{TrayIcons, TrayState};
use crate::ui::task_dialog;
use crate::ui::theme::{parse_hex, Theme, AMBER};
use crate::ui::window::{screen_reader_active, wide};

const CLASS_NAME: PCWSTR = w!("ClockedHiddenWindow");

// Custom + timer identifiers.
const WM_TRAY: u32 = WM_APP + 1;
const WM_SYNC_DONE: u32 = WM_APP + 2;
/// Ask the open question in a native dialog instead of at the screen edge.
const WM_NATIVE_PROMPT: u32 = WM_APP + 3;
const WM_SETTINGS_SAVED: u32 = WM_APP + 4;
const WM_UPDATE_CHECK_DONE: u32 = WM_APP + 5;
/// An answer clicked at the screen edge; see [`crate::edge::decode_answer`].
const WM_PROMPT_ANSWER: u32 = WM_APP + 6;
/// WPARAM: `Box<String>` with the Worker URL to sign in to.
const WM_SIGN_IN: u32 = WM_APP + 7;
/// WPARAM: `Box<Result<SignedIn, String>>`.
const WM_SIGN_IN_DONE: u32 = WM_APP + 8;
const WM_FLYOUT_ACTION: u32 = WM_APP + 9;
/// WPARAM: `Box<RailAction>`.
const WM_RAIL_ACTION: u32 = WM_APP + 10;
const WM_SYNC_REQUEST: u32 = WM_APP + 11;

/// Ctrl+Alt+P: pick a project from the keyboard.
const HOTKEY_PROJECTS: i32 = 1;
// Keys in the local database.
const META_RAIL_POSITION: &str = "rail_position";
const META_RAIL_PINNED: &str = "rail_pinned";
const TIMER_HEARTBEAT: usize = 1;
const TIMER_SYNC: usize = 2;
const TIMER_UPDATE_CHECK: usize = 3;
/// Working hours starting, going idle and coming back.
const TIMER_POLICY: usize = 4;
const POLICY_INTERVAL_MS: u32 = 5_000;
/// While the idle countdown is up, so that input takes it down promptly.
const COUNTDOWN_INTERVAL_MS: u32 = 1_000;

// Blocking-sync budget on shutdown/quit. Windows only guarantees a few seconds
// after `WM_QUERYENDSESSION`, so keep this well under that.
const SHUTDOWN_SYNC_TIMEOUT: Duration = Duration::from_secs(3);

// How long a successful "up to date" result keeps showing before the tray menu
// offers a manual re-check again.
const UP_TO_DATE_TTL: Duration = Duration::from_secs(30 * 60);

// Menu command ids.
const IDM_SYNC_NOW: usize = 101;
const IDM_QUIT: usize = 104;
const IDM_OPEN_TIMESHEET: usize = 105;
const IDM_PAUSE: usize = 106;
const IDM_SETTINGS: usize = 107;
const IDM_DOWNLOAD_UPDATE: usize = 108;
const IDM_WORK_TEAM: usize = 109;
const IDM_SIGN_IN: usize = 110;
const IDM_RAIL: usize = 111;

struct AppState {
    core: crate::desktop::DesktopState,
    hwnd: HWND,
    nid: NOTIFYICONDATAW,
    icons: TrayIcons,
    taskbar_created: u32,
    syncing: bool,
    /// Something changed during a sync, which may have missed it.
    sync_again: bool,
    projects_in_use: bool,
    /// What the rail's strip can still correct or undo.
    last_switch: Option<Switched>,
    last_removed: Option<Removed>,
    /// Whether the popup window at the screen edge exists.
    edge: bool,
    native_prompt_up: bool,
    update_status: crate::update::UpdateStatus,
    update_checked_at: Option<Instant>,
}

impl std::ops::Deref for AppState {
    type Target = crate::desktop::DesktopState;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl std::ops::DerefMut for AppState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.core
    }
}

impl AppState {
    fn tray_state(&self) -> TrayState {
        if self.core.is_paused() {
            TrayState::Paused
        } else if self.core.is_clocked_in() {
            TrayState::Tracking
        } else {
            TrayState::Idle
        }
    }

    fn flyout_snapshot(&self) -> FlyoutSnapshot {
        let now = Utc::now();
        let config = &self.core.config;
        let state = self.tray_state();
        let subtitle = match state {
            TrayState::Tracking => {
                if let Some(started) = self.core.session_started_local() {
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
        FlyoutSnapshot {
            state,
            today_secs: crate::db::today_total_secs(&self.core.conn, now).unwrap_or(0),
            target_hours: config.target_hours,
            subtitle,
            configured: config.is_configured(),
            has_timesheet_url: !config.effective_worker_url().trim().is_empty(),
            syncing: self.syncing,
            project: projects::view(&self.core.conn)
                .ok()
                .and_then(|view| view.active)
                .map(|p| (p.name, parse_hex(&p.color).unwrap_or(AMBER))),
        }
    }

    /// Show the current projects on the rail. Also picks up what the command line
    /// or a sync changed.
    fn refresh_projects(&mut self) {
        let view = match projects::view(&self.core.conn) {
            Ok(view) => view,
            Err(e) => return crate::logln!("projects error: {e}"),
        };
        let in_use = view.in_use();
        if std::mem::replace(&mut self.projects_in_use, in_use) != in_use {
            // Only taken from other apps while there is something to open.
            let works = unsafe {
                if in_use {
                    let modifiers = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
                    RegisterHotKey(Some(self.hwnd), HOTKEY_PROJECTS, modifiers, 'P' as u32)
                        .map_err(|e| crate::logln!("Ctrl+Alt+P is taken: {e}"))
                        .is_ok()
                } else {
                    let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_PROJECTS);
                    false
                }
            };
            crate::edge::set_rail_hotkey(works);
        }
        let today = projects::today(&self.core.conn, Utc::now()).unwrap_or_else(|e| {
            crate::logln!("projects error: {e}");
            projects::Today::default()
        });
        let tracking = self.core.is_clocked_in();
        let paused = self.core.is_paused();
        crate::edge::set_projects(in_use.then_some(view), today, tracking, paused);
        if in_use {
            match projects::morning_peek(&self.core.conn, Local::now()) {
                Ok(Some(_)) => crate::edge::peek_project(),
                Ok(None) => {}
                Err(e) => crate::logln!("projects error: {e}"),
            }
        }
    }

    fn rail_action(&mut self, action: RailAction) {
        if let Err(e) = self.try_rail_action(action) {
            crate::logln!("projects error: {e}");
            self.notify("clocked", "Couldn't save that. Try again.");
        }
    }

    fn try_rail_action(&mut self, action: RailAction) -> rusqlite::Result<()> {
        let conn = &self.core.conn;
        let now = Utc::now();
        let strip = match action {
            RailAction::PickTeam => {
                self.pick_work_team();
                return Ok(());
            }
            // The window procedure handles these.
            RailAction::Menu | RailAction::TogglePause => return Ok(()),
            RailAction::Pinned(pinned) => {
                if pinned {
                    let prefs = RailPrefs {
                        hidden: false,
                        ..RailPrefs::load(conn)?
                    };
                    prefs.save(conn)?;
                }
                return crate::db::meta_set(conn, META_RAIL_PINNED, if pinned { "1" } else { "0" });
            }
            RailAction::Moved(x, y) => {
                return crate::db::meta_set(conn, META_RAIL_POSITION, &format!("{x},{y}"));
            }
            RailAction::Switch(project) => {
                let Some(switched) = projects::switch(conn, project.as_deref(), now)? else {
                    return Ok(());
                };
                self.offer_start(switched);
                None
            }
            RailAction::Choose(name) => match projects::choose(conn, &name, now)? {
                Choice::Switched(switched) => {
                    self.offer_start(switched);
                    None
                }
                Choice::AlreadyActive => return Ok(()),
                Choice::NotAllowed | Choice::InvalidName => {
                    self.notify("clocked", "You can't add that project here.");
                    return Ok(());
                }
            },
            RailAction::Remove(id) => {
                let Some(removed) = projects::remove(conn, &id, now)? else {
                    return Ok(());
                };
                let strip = Strip {
                    name: removed.project.name.clone(),
                    hidden: removed.hidden,
                };
                self.last_removed = Some(removed);
                Some(strip)
            }
            RailAction::Since(minutes) => {
                if let Some(switched) = &self.last_switch {
                    projects::set_since(conn, switched, Some(minutes))?;
                }
                None
            }
            RailAction::UndoSwitch => {
                if let Some(switched) = self.last_switch.take() {
                    projects::set_since(conn, &switched, None)?;
                }
                crate::edge::set_start(None);
                None
            }
            RailAction::UndoRemove => {
                if let Some(removed) = self.last_removed.take() {
                    projects::undo_remove(conn, &removed)?;
                }
                None
            }
        };
        crate::edge::show_strip(strip);
        self.update_tooltip();
        self.do_sync();
        Ok(())
    }

    /// Let the rail correct when `switched` began.
    fn offer_start(&mut self, switched: Switched) {
        crate::edge::set_start(Some(Start::new(
            switched.project(),
            switched.previous(),
            switched.at(),
        )));
        self.last_switch = Some(switched);
    }

    fn rail_prefs(&self) -> RailPrefs {
        RailPrefs::load(&self.core.conn).unwrap_or_else(|e| {
            crate::logln!("rail settings error: {e}");
            RailPrefs::default()
        })
    }

    fn rail_hidden(&self) -> bool {
        self.rail_prefs().hidden
    }

    fn set_rail_hidden(&self, hidden: bool) {
        let prefs = RailPrefs {
            hidden,
            ..self.rail_prefs()
        };
        if let Err(e) = prefs.save(&self.core.conn) {
            crate::logln!("rail update error: {e}");
        }
        crate::edge::set_rail_prefs(prefs);
        if hidden {
            crate::edge::toast(
                "Project rail hidden",
                "To bring it back, right-click the clocked tray icon and choose Show project rail.",
            );
        }
    }

    /// Ask which team to work for, off this thread, then fetch its projects.
    fn pick_work_team(&self) {
        let cfg = self.core.config.clone();
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || unsafe {
            if choose_work_team(&cfg).is_err() {
                MessageBoxW(None, w!("Could not confirm the active team. Check your connection and reopen Working for."), w!("clocked"), MB_ICONWARNING | MB_SETFOREGROUND);
                return;
            }
            projects::request_refresh();
            let hwnd = HWND(hwnd as *mut core::ffi::c_void);
            let _ = PostMessageW(Some(hwnd), WM_SYNC_REQUEST, WPARAM(0), LPARAM(0));
        });
    }

    fn update_tooltip(&mut self) {
        let snapshot = self.flyout_snapshot();
        self.nid.hIcon = self.icons.for_state(snapshot.state);
        let state = match snapshot.state {
            TrayState::Tracking => "tracking",
            TrayState::Paused => "paused",
            TrayState::Idle => "idle",
        };
        let tip = format!(
            "clocked · {state} · {}",
            format_duration(snapshot.today_secs)
        );
        crate::tray::set_tip(&mut self.nid, &tip);
        crate::tray::modify(&self.nid);
        crate::flyout::update_if_visible(snapshot);
        self.refresh_projects();
    }

    /// Painted popups are invisible to screen readers, which do read native
    /// dialogs and notifications.
    fn use_edge(&self) -> bool {
        self.edge && !screen_reader_active()
    }

    fn notify(&self, title: &str, body: &str) {
        if self.use_edge() {
            crate::edge::toast(title, body);
        } else {
            crate::tray::notify(&self.nid, title, body);
        }
    }

    fn show_prompt(&self) {
        let prompt = self.core.prompt().copied();
        if prompt.is_none() || self.use_edge() {
            crate::edge::set_prompt(prompt);
        } else {
            // The dialog blocks, so it must not run inside this event.
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_NATIVE_PROMPT, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn show_idle_warning(&self, deadline: Option<chrono::DateTime<Utc>>) {
        let interval = if deadline.is_some() {
            COUNTDOWN_INTERVAL_MS
        } else {
            POLICY_INTERVAL_MS
        };
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_POLICY, interval, None);
        }
        match deadline {
            Some(at) if !self.use_edge() => {
                crate::tray::notify(&self.nid, "clocked", &idle_warning_text(at));
            }
            _ => crate::edge::set_idle_warning(deadline),
        }
    }

    fn do_sync(&mut self) {
        self.start_sync(false);
    }

    fn do_sync_manual(&mut self) {
        self.start_sync(true);
    }

    fn start_sync(&mut self, manual: bool) {
        if !self.core.config.is_configured() {
            if manual {
                self.notify(
                    "clocked",
                    "Sign in first: click the clocked icon and choose Sign in.",
                );
            }
            return;
        }
        if self.syncing {
            if manual {
                self.notify("clocked", "Sync already in progress…");
            }
            self.sync_again = true;
            return;
        }
        self.syncing = true;
        crate::flyout::update_if_visible(self.flyout_snapshot());
        crate::sync::spawn(
            self.hwnd.0 as isize,
            WM_SYNC_DONE,
            self.core.config.clone(),
            manual,
        );
    }

    fn clock_out_blocking(&mut self, reason: &str) {
        if !self.core.shutdown(reason) || !self.core.config.is_configured() {
            return;
        }
        match crate::sync::run_blocking(&self.core.config, SHUTDOWN_SYNC_TIMEOUT, false) {
            Ok(n) if n > 0 => crate::logln!("synced {n} item(s) before exit"),
            Ok(_) => {}
            Err(e) => crate::logln!("shutdown sync error: {e}"),
        }
    }

    fn check_for_updates(&mut self, manual: bool) {
        if matches!(self.update_status, crate::update::UpdateStatus::Checking) {
            return;
        }
        self.update_status = crate::update::UpdateStatus::Checking;
        crate::update::spawn(self.hwnd.0 as isize, WM_UPDATE_CHECK_DONE, manual);
    }

    fn effective_update_status(&self) -> crate::update::UpdateStatus {
        self.update_status
            .for_menu(self.update_checked_at.map(|t| t.elapsed()), UP_TO_DATE_TTL)
    }

    fn finish_update_check(&mut self, result: crate::update::UpdateCheckResult) {
        let manual = result.manual;
        self.update_status = result.status;
        self.update_checked_at = Some(Instant::now());
        match &self.update_status {
            crate::update::UpdateStatus::Available { version, .. } => {
                crate::logln!("update available: v{version}");
                self.notify(
                    "clocked update available",
                    &format!("Version v{version} is ready to download from the tray menu."),
                );
            }
            crate::update::UpdateStatus::UpToDate { version } => {
                crate::logln!("clocked is up to date: v{version}");
                if manual {
                    self.notify("clocked", &format!("You're up to date on v{version}."));
                }
            }
            crate::update::UpdateStatus::Failed if manual => {
                self.notify("clocked", "Couldn't check for updates. Try again later.");
            }
            crate::update::UpdateStatus::Failed => {}
            crate::update::UpdateStatus::Unknown | crate::update::UpdateStatus::Checking => {}
        }
    }
}

// Runs off the window thread so a slow connection never stalls time tracking.
fn choose_work_team(cfg: &crate::config::Config) -> Result<(), Box<dyn std::error::Error>> {
    #[derive(serde::Deserialize)]
    struct Team {
        id: String,
        name: String,
    }
    #[derive(serde::Deserialize)]
    struct State {
        teams: Vec<Team>,
        active: String,
    }
    let url = format!(
        "{}/desktop/work",
        cfg.effective_worker_url().trim_end_matches('/')
    );
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()?;
    let mut state: State = client
        .get(&url)
        .bearer_auth(&cfg.bearer_token)
        .send()?
        .error_for_status()?
        .json()?;
    state.teams.push(Team {
        id: String::new(),
        name: "Personal".into(),
    });
    let labels: Vec<String> = state
        .teams
        .iter()
        .map(|team| {
            let suffix = if team.id == state.active {
                "\nCurrently active"
            } else {
                ""
            };
            format!("{}{suffix}", team.name.replace(['\r', '\n', '\0'], " "))
        })
        .collect();
    let chosen = task_dialog::choose(
        "Who are you working for?",
        "Switch now on all devices. Past hours stay where they are.",
        &labels,
        &|| true,
    )?;
    if let Some(team) = chosen.and_then(|i| state.teams.get(i)) {
        client
            .post(url)
            .bearer_auth(&cfg.bearer_token)
            .json(&serde_json::json!({"action":"switch", "to":team.id, "expected":state.active}))
            .send()?
            .error_for_status()?;
    }
    Ok(())
}

/// Ask the open question in a native dialog. Tracking carries on underneath: the
/// dialog pumps messages, closes itself once its question is out of date, and a
/// newer question is asked next.
unsafe fn ask_natively(ptr: *mut AppState) {
    if std::mem::replace(&mut (*ptr).native_prompt_up, true) {
        return;
    }
    while let Some(prompt) = (*ptr).core.prompt().copied() {
        let text = prompt.text();
        let labels: Vec<String> = text.options.iter().map(|(_, l)| l.clone()).collect();
        let still_open = || (*ptr).core.prompt().is_some_and(|p| p.id == prompt.id);
        let chosen = task_dialog::choose(&text.title, "", &labels, &still_open);
        let answer = match chosen {
            Ok(Some(i)) => text.options[i].0,
            Ok(None) => prompt.dismissed_answer(),
            Err(e) => {
                crate::logln!("prompt dialog error: {e}");
                break;
            }
        };
        let effects = (*ptr).core.answer_prompt(prompt.id, answer);
        apply_effects(ptr, effects);
    }
    (*ptr).native_prompt_up = false;
}

unsafe fn apply_effects(ptr: *mut AppState, effects: Vec<Effect>) {
    for effect in effects {
        match effect {
            Effect::Sync => (*ptr).do_sync(),
            Effect::Notify(body) => (*ptr).notify("clocked", &body),
            Effect::PromptChanged => (*ptr).show_prompt(),
            Effect::IdleWarning { deadline } => (*ptr).show_idle_warning(Some(deadline)),
            Effect::ClearIdleWarning => (*ptr).show_idle_warning(None),
        }
    }
    (*ptr).update_tooltip();
}

/// Use the colours chosen in Settings.
fn apply_theme(conn: &rusqlite::Connection) {
    match Theme::load(conn) {
        Ok(theme) => theme.apply(),
        Err(e) => crate::logln!("theme error: {e}"),
    }
}

/// Open a URL in the default browser. Used to launch the Worker dashboard,
/// whose month picker defaults to the current month — i.e. this month's
/// timesheet.
fn open_url(url: &str) {
    let url = url.trim();
    if url.is_empty() {
        return;
    }
    let wide = wide(url);
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Exchange the sync token for a one-time login URL off the UI thread.
/// Fall back to the plain dashboard if the exchange is unavailable.
fn open_timesheet(config: &crate::config::Config) {
    let cfg = config.clone();
    std::thread::spawn(move || {
        let url = crate::sync::desktop_login_url(&cfg);
        open_url(url.as_deref().unwrap_or_else(|| cfg.effective_worker_url()));
    });
}

/// Sign in through the browser and post the outcome back to the window thread.
fn sign_in(hwnd: HWND, worker_url: String) {
    let hwnd_raw = hwnd.0 as isize;
    crate::signin::start(worker_url, open_url, move |result| unsafe {
        let ptr = Box::into_raw(Box::new(result));
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        let _ = PostMessageW(Some(hwnd), WM_SIGN_IN_DONE, WPARAM(ptr as usize), LPARAM(0));
    });
}

/// The rail's own right-click menu. Like [`show_menu`], holds no borrow of
/// `AppState` while the menu is up.
unsafe fn show_rail_menu(hwnd: HWND, ptr: *mut AppState) {
    let label = if (*ptr).rail_hidden() {
        w!("Keep project rail on screen")
    } else {
        w!("Hide project rail")
    };
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let _ = AppendMenuW(menu, MF_STRING, IDM_RAIL, label);
    if track_menu(hwnd, menu) == IDM_RAIL {
        let hidden = (*ptr).rail_hidden();
        (*ptr).set_rail_hidden(!hidden);
    }
}

/// Show `menu` at the pointer, free it, and return the chosen command or 0.
unsafe fn track_menu(hwnd: HWND, menu: HMENU) -> usize {
    let _ = SetForegroundWindow(hwnd);
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RIGHTBUTTON | TPM_RETURNCMD,
        pt.x,
        pt.y,
        None,
        hwnd,
        None,
    );
    let _ = DestroyMenu(menu);
    // Classic dismissal fix so the menu closes on outside click.
    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
    cmd.0 as usize
}

/// Build and show the tray context menu. Uses `TPM_RETURNCMD` and holds no
/// borrow of `AppState` while `TrackPopupMenu` pumps its own modal loop.
unsafe fn show_menu(hwnd: HWND, ptr: *mut AppState) {
    let (status, today, worker_url, clocked_in, configured, update_label, update_enabled) = {
        let app = &*ptr;
        let update = app.effective_update_status();
        (
            app.status_line(),
            app.today_line(),
            app.config.effective_worker_url().to_string(),
            app.is_clocked_in(),
            app.config.is_configured(),
            update.menu_label(),
            update.menu_enabled(),
        )
    };

    let Ok(menu) = CreatePopupMenu() else {
        return;
    };

    // —— Status (gray, scannable) ——
    let wstatus = wide(&status);
    let wtoday = wide(&today);
    let _ = AppendMenuW(menu, MF_GRAYED, 0, PCWSTR(wstatus.as_ptr()));
    let _ = AppendMenuW(menu, MF_GRAYED, 0, PCWSTR(wtoday.as_ptr()));

    // —— Primary actions ——
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    if !configured {
        let _ = AppendMenuW(menu, MF_STRING, IDM_SIGN_IN, w!("Sign in"));
    }
    let pause_label = if clocked_in {
        w!("Pause")
    } else {
        w!("Resume")
    };
    let _ = AppendMenuW(menu, MF_STRING, IDM_PAUSE, pause_label);
    if !worker_url.trim().is_empty() {
        let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN_TIMESHEET, w!("Open timesheet"));
    }
    let _ = AppendMenuW(menu, MF_STRING, IDM_SETTINGS, w!("Settings"));
    if (*ptr).projects_in_use && (*ptr).edge {
        let flags = if (*ptr).rail_hidden() {
            MF_STRING
        } else {
            MF_STRING | MF_CHECKED
        };
        let _ = AppendMenuW(menu, flags, IDM_RAIL, w!("Show project rail"));
    }

    // —— Secondary (only when useful) ——
    if configured {
        let _ = AppendMenuW(menu, MF_STRING, IDM_WORK_TEAM, w!("Working for..."));
        let _ = AppendMenuW(menu, MF_STRING, IDM_SYNC_NOW, w!("Sync now"));
    }
    // Always show updates: clickable to re-check, or opens download when one exists.
    // Only grayed while a check is in flight (`update_enabled` false).
    let update_flags = if update_enabled { MF_STRING } else { MF_GRAYED };
    let wupdate = wide(&update_label);
    let _ = AppendMenuW(
        menu,
        update_flags,
        IDM_DOWNLOAD_UPDATE,
        PCWSTR(wupdate.as_ptr()),
    );

    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, IDM_QUIT, w!("Quit"));

    match track_menu(hwnd, menu) {
        IDM_RAIL => {
            let hidden = (*ptr).rail_hidden();
            (*ptr).set_rail_hidden(!hidden);
        }
        IDM_PAUSE => {
            let effects = (*ptr).core.toggle_pause();
            apply_effects(ptr, effects);
        }
        IDM_SIGN_IN => sign_in(hwnd, worker_url),
        IDM_SETTINGS => crate::settings::open(hwnd.0 as isize, WM_SETTINGS_SAVED, WM_SIGN_IN),
        IDM_OPEN_TIMESHEET => open_timesheet(&(*ptr).core.config),
        IDM_WORK_TEAM => (*ptr).pick_work_team(),
        IDM_SYNC_NOW => (*ptr).do_sync_manual(),
        IDM_DOWNLOAD_UPDATE => {
            let url = (*ptr).update_status.download_url().map(str::to_owned);
            if let Some(url) = url {
                open_url(&url);
            } else {
                (*ptr).check_for_updates(true);
            }
        }
        IDM_QUIT => {
            let _ = DestroyWindow(hwnd);
        }
        _ => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    // Re-add the icon if Explorer restarted (runtime message id, not a const).
    {
        let app = &*ptr;
        if msg == app.taskbar_created {
            crate::tray::add(&app.nid);
            return LRESULT(0);
        }
    }

    match msg {
        WM_POWERBROADCAST => {
            let effects = match map_power(wparam.0 as u32) {
                Action::ClockIn(r) => (*ptr).core.open_event(r),
                Action::Close("suspend") => (*ptr).core.prepare_for_suspend(),
                Action::Close(r) => (*ptr).core.close_event(r),
                Action::Ignore => Vec::new(),
            };
            apply_effects(ptr, effects);
            LRESULT(1)
        }
        WM_WTSSESSION_CHANGE => {
            let effects = match map_session(wparam.0 as u32) {
                Action::ClockIn(r) => (*ptr).core.open_event(r),
                Action::Close(r) => (*ptr).core.close_event(r),
                Action::Ignore => Vec::new(),
            };
            apply_effects(ptr, effects);
            LRESULT(0)
        }
        WM_NATIVE_PROMPT => {
            ask_natively(ptr);
            LRESULT(0)
        }
        WM_PROMPT_ANSWER => {
            if let Some((id, answer)) = crate::edge::decode_answer(wparam, lparam) {
                let effects = (*ptr).core.answer_prompt(id, answer);
                apply_effects(ptr, effects);
            }
            LRESULT(0)
        }
        WM_RAIL_ACTION => {
            let raw = wparam.0 as *mut RailAction;
            if !raw.is_null() {
                match *Box::from_raw(raw) {
                    RailAction::Menu => show_rail_menu(hwnd, ptr),
                    RailAction::TogglePause => {
                        let effects = (*ptr).core.toggle_pause();
                        apply_effects(ptr, effects);
                    }
                    action => (*ptr).rail_action(action),
                }
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            if wparam.0 == HOTKEY_PROJECTS as usize {
                crate::edge::toggle_rail_input();
            }
            LRESULT(0)
        }
        WM_SYNC_REQUEST => {
            (*ptr).do_sync();
            LRESULT(0)
        }
        WM_SETTINGS_SAVED => {
            (*ptr).core.reload();
            apply_theme(&(*ptr).core.conn);
            crate::edge::refresh_theme();
            crate::edge::set_rail_prefs((*ptr).rail_prefs());
            (*ptr).do_sync();
            (*ptr).update_tooltip();
            LRESULT(0)
        }
        WM_SIGN_IN => {
            let raw = wparam.0 as *mut String;
            if !raw.is_null() {
                sign_in(hwnd, *Box::from_raw(raw));
            }
            LRESULT(0)
        }
        WM_SIGN_IN_DONE => {
            let raw = wparam.0 as *mut Result<crate::signin::SignedIn, String>;
            if !raw.is_null() {
                let result = *Box::from_raw(raw);
                let signed_in = result.is_ok();
                let effects = (*ptr).core.finish_sign_in(result);
                apply_effects(ptr, effects);
                crate::settings::refresh_account(signed_in);
            }
            LRESULT(0)
        }
        WM_QUERYENDSESSION => {
            (*ptr).clock_out_blocking("shutdown");
            LRESULT(1)
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_HEARTBEAT => {
                    let effects = (*ptr).core.heartbeat();
                    apply_effects(ptr, effects);
                }
                TIMER_POLICY => {
                    let effects = (*ptr).core.policy_tick();
                    if !effects.is_empty() {
                        apply_effects(ptr, effects);
                    }
                    (*ptr).refresh_projects();
                }
                TIMER_SYNC => (*ptr).do_sync(),
                TIMER_UPDATE_CHECK => (*ptr).check_for_updates(false),
                _ => {}
            }
            LRESULT(0)
        }
        WM_TRAY => {
            match (lparam.0 as u32) & 0xFFFF {
                WM_LBUTTONUP => crate::flyout::toggle(
                    hwnd,
                    WM_FLYOUT_ACTION,
                    crate::tray::icon_rect(hwnd),
                    (*ptr).flyout_snapshot(),
                ),
                WM_MBUTTONUP => {
                    let effects = (*ptr).core.toggle_pause();
                    apply_effects(ptr, effects);
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    crate::flyout::hide();
                    show_menu(hwnd, ptr);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_FLYOUT_ACTION => {
            match FlyoutAction::from_usize(wparam.0) {
                Some(FlyoutAction::TogglePause) => {
                    let effects = (*ptr).core.toggle_pause();
                    apply_effects(ptr, effects);
                }
                Some(FlyoutAction::OpenTimesheet) => {
                    crate::flyout::hide();
                    open_timesheet(&(*ptr).core.config);
                }
                Some(FlyoutAction::SyncNow) => (*ptr).do_sync_manual(),
                Some(FlyoutAction::OpenSettings) => {
                    crate::flyout::hide();
                    crate::settings::open(hwnd.0 as isize, WM_SETTINGS_SAVED, WM_SIGN_IN);
                }
                Some(FlyoutAction::SignIn) => {
                    crate::flyout::hide();
                    let url = (*ptr).core.config.effective_worker_url().to_string();
                    sign_in(hwnd, url);
                }
                Some(FlyoutAction::OpenMenu) => {
                    crate::flyout::hide();
                    show_menu(hwnd, ptr);
                }
                None => {}
            }
            LRESULT(0)
        }
        WM_SYNC_DONE => {
            let app = &mut *ptr;
            app.syncing = false;
            let raw = wparam.0 as *mut crate::sync::SyncResult;
            if !raw.is_null() {
                let result = *Box::from_raw(raw);
                if result.manual {
                    app.notify("clocked", &result.notify_body());
                }
            }
            if std::mem::take(&mut app.sync_again) {
                app.do_sync();
            }
            app.update_tooltip();
            LRESULT(0)
        }
        WM_UPDATE_CHECK_DONE => {
            let app = &mut *ptr;
            let raw = wparam.0 as *mut crate::update::UpdateCheckResult;
            if !raw.is_null() {
                app.finish_update_check(*Box::from_raw(raw));
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let app = &mut *ptr;
            app.clock_out_blocking("quit");
            crate::tray::remove(&app.nid);
            let _ = WTSUnRegisterSessionNotification(hwnd);
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_PROJECTS);
            crate::flyout::destroy();
            crate::edge::destroy();
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Create the window, wire up notifications/tray/timers, and run the loop.
pub fn run() -> windows::core::Result<()> {
    unsafe {
        // Single-instance guard: bail out if another clocked is already running in
        // this user session. CreateMutexW still returns a valid handle when the named
        // mutex already exists, but sets the last error to ERROR_ALREADY_EXISTS. The
        // kernel releases the mutex automatically when the process exits (even on a
        // crash), so there is no stale lock to clean up. `_mutex` is held for the whole
        // process lifetime — dropping it early would release the guard.
        let _mutex = CreateMutexW(None, true, w!("Local\\ClockedSingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            logln!("another instance is already running; exiting");
            return Ok(());
        }

        let hinstance = HINSTANCE(GetModuleHandleW(None)?.0);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance,
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(windows::core::Error::from_thread());
        }

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS_NAME,
            w!("clocked"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )?;

        // Build state and attach it to the window. The window is never shown.
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        let icons = TrayIcons::new();
        let nid = crate::tray::build(hwnd, WM_TRAY, icons.for_state(TrayState::Idle));
        let core = crate::desktop::DesktopState::new();
        apply_theme(&core.conn);
        let ptr = Box::into_raw(Box::new(AppState {
            core,
            hwnd,
            nid,
            icons,
            taskbar_created,
            syncing: false,
            sync_again: false,
            projects_in_use: false,
            last_switch: None,
            last_removed: None,
            edge: crate::edge::create(hwnd, WM_PROMPT_ANSWER, WM_RAIL_ACTION),
            native_prompt_up: false,
            update_status: crate::update::UpdateStatus::Unknown,
            update_checked_at: None,
        }));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);

        let meta = |key| crate::db::meta_get(&(*ptr).core.conn, key).ok().flatten();
        let position = meta(META_RAIL_POSITION).and_then(|raw| {
            let (x, y) = raw.split_once(',')?;
            Some((x.parse().ok()?, y.parse().ok()?))
        });
        let pinned = meta(META_RAIL_PINNED).as_deref() == Some("1");
        crate::edge::restore_rail(position, pinned, (*ptr).rail_prefs());

        // Apply the initial tracking state before adding the icon to the tray.
        let effects = (*ptr).core.startup(true);
        apply_effects(ptr, effects);

        let _ = RegisterSuspendResumeNotification(HANDLE(hwnd.0), DEVICE_NOTIFY_WINDOW_HANDLE);
        let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        crate::tray::add(&(*ptr).nid);

        let _ = SetTimer(Some(hwnd), TIMER_HEARTBEAT, 60_000, None);
        let _ = SetTimer(Some(hwnd), TIMER_POLICY, POLICY_INTERVAL_MS, None);
        let _ = SetTimer(
            Some(hwnd),
            TIMER_SYNC,
            crate::sync::SYNC_INTERVAL.as_millis() as u32,
            None,
        );
        let _ = SetTimer(Some(hwnd), TIMER_UPDATE_CHECK, 21_600_000, None);
        (*ptr).check_for_updates(false);

        // Message loop.
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Window destroyed — reclaim state.
        drop(Box::from_raw(ptr));
    }
    Ok(())
}

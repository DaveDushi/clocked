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

use crate::desktop::{idle_warning_text, Effect, POLICY_INTERVAL};
use crate::edge::actions::{Actions, Change};
use crate::edge::{Placement, RailAction, RailPrefs};
use crate::events::{map_power, map_session, Action};
use crate::flyout_model::{FlyoutAction, FlyoutSnapshot};
use crate::icon::TrayState;
use crate::projects;
use crate::tray::TrayIcons;
use crate::ui::task_dialog;
use crate::ui::theme::Theme;
use crate::ui::window::{screen_reader_active, wide, DpiScope};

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
const WM_TEAM_SWITCHED: u32 = WM_APP + 11;
const WM_LIVE: u32 = WM_APP + 12;

/// Ctrl+Alt+P: pick a project from the keyboard.
const HOTKEY_PROJECTS: i32 = 1;
const TIMER_HEARTBEAT: usize = 1;
const TIMER_SYNC: usize = 2;
const TIMER_UPDATE_CHECK: usize = 3;
/// Working hours starting, going idle and coming back.
const TIMER_POLICY: usize = 4;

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
const IDM_SIGN_IN: usize = 110;
const IDM_RAIL: usize = 111;
/// The first of the teams, one id each. Keep it the highest.
const IDM_TEAM_FIRST: usize = 1000;

struct AppState {
    core: crate::desktop::DesktopState,
    hwnd: HWND,
    nid: NOTIFYICONDATAW,
    tray_current: bool,
    icons: TrayIcons,
    taskbar_created: u32,
    sync: crate::sync::Queue,
    projects_in_use: bool,
    /// What the rail's strip can still correct or undo.
    actions: Actions,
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
    fn flyout_snapshot(&self) -> FlyoutSnapshot {
        FlyoutSnapshot::new(&self.core, self.sync.running)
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
                if crate::paths::isolated() {
                    false
                } else if in_use {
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
        let today = if in_use {
            projects::today(&self.core.conn, Utc::now()).unwrap_or_else(|e| {
                crate::logln!("projects error: {e}");
                projects::Today::default()
            })
        } else {
            projects::Today::default()
        };
        let tracking = self.core.is_clocked_in();
        let paused = self.core.is_paused();
        let goal = self.core.goal_minutes();
        crate::edge::set_projects(
            in_use.then_some(view),
            today,
            goal,
            tracking,
            paused,
            self.core.is_manual(),
        );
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
        match self.actions.apply(&self.core.conn, action)? {
            Change::Saved => {}
            Change::Denied => self.notify("clocked", "You can't add that project here."),
            Change::Projects { start, strip } => {
                if let Some(start) = start {
                    crate::edge::set_start(start);
                }
                crate::edge::show_strip(strip);
                self.update_tooltip();
                self.do_sync();
            }
        }
        Ok(())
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

    /// Switch to the team behind a [`team_menu`] command. Anything else is ignored.
    fn pick_team(&self, command: usize) {
        let Some(index) = command.checked_sub(IDM_TEAM_FIRST) else {
            return;
        };
        let Ok((active, teams)) = projects::teams(&self.core.conn) else {
            return;
        };
        let Some((id, _)) = teams.into_iter().nth(index).filter(|(id, _)| *id != active) else {
            return;
        };
        let cfg = self.core.config.clone();
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let switched = projects::switch_team(&cfg, &id)
                .inspect_err(|e| crate::logln!("team switch error: {e}"))
                .is_ok();
            let hwnd = HWND(hwnd as *mut core::ffi::c_void);
            unsafe {
                let _ = PostMessageW(
                    Some(hwnd),
                    WM_TEAM_SWITCHED,
                    WPARAM(switched as usize),
                    LPARAM(0),
                );
            }
        });
    }

    fn update_tooltip(&mut self) {
        let snapshot = crate::flyout::is_visible().then(|| self.flyout_snapshot());
        let (state, today) = match &snapshot {
            Some(s) => (s.state, s.today_secs),
            None => (
                TrayState::of(&self.core),
                crate::db::today_total_secs(&self.core.conn, Utc::now()).unwrap_or(0),
            ),
        };
        let old_icon = self.nid.hIcon;
        let old_tip = self.nid.szTip;
        self.nid.hIcon = self.icons.for_state(state);
        crate::tray::set_tip(&mut self.nid, &state.tip(today));
        if !self.tray_current || self.nid.hIcon != old_icon || self.nid.szTip != old_tip {
            self.tray_current = crate::tray::modify(&self.nid);
        }
        if let Some(snapshot) = snapshot {
            crate::flyout::update_if_visible(snapshot);
        }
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
        let interval = self.core.policy_interval().as_millis() as u32;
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
        if let Err(text) = self.core.begin_sync(&mut self.sync) {
            if manual {
                self.notify("clocked", text);
            }
            return;
        }
        if crate::flyout::is_visible() {
            crate::flyout::update_if_visible(self.flyout_snapshot());
        }
        let hwnd = self.hwnd.0 as isize;
        crate::sync::spawn(self.core.config.clone(), manual, move |result| unsafe {
            let hwnd = HWND(hwnd as *mut core::ffi::c_void);
            let ptr = Box::into_raw(Box::new(result));
            if PostMessageW(Some(hwnd), WM_SYNC_DONE, WPARAM(ptr as usize), LPARAM(0)).is_err() {
                drop(Box::from_raw(ptr));
            }
        });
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

/// Menu of who hours can go to, or `None` when there is no choice.
unsafe fn team_menu(ptr: *mut AppState) -> Option<HMENU> {
    if !(*ptr).core.config.is_configured() {
        return None;
    }
    let (active, teams) = projects::teams(&(*ptr).core.conn).ok()?;
    if teams.is_empty() {
        return None;
    }
    let menu = CreatePopupMenu().ok()?;
    for (i, (id, name)) in teams.iter().enumerate() {
        let flags = if *id == active {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        // `&` would underline the next letter.
        let label = wide(&name.replace('&', "&&"));
        let _ = AppendMenuW(menu, flags, IDM_TEAM_FIRST + i, PCWSTR(label.as_ptr()));
    }
    Some(menu)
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
    crate::ui::theme::apply_to_menus();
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
    let manual = (*ptr).core.is_manual();
    let pause_label = if manual {
        if clocked_in {
            w!("Clock out")
        } else {
            w!("Clock in")
        }
    } else if clocked_in {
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
        if let Some(teams) = team_menu(ptr) {
            let _ = AppendMenuW(menu, MF_POPUP, teams.0 as usize, w!("Working for"));
        }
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
            let effects = (*ptr).core.toggle_shown(manual.then_some(clocked_in));
            apply_effects(ptr, effects);
        }
        IDM_SIGN_IN => sign_in(hwnd, worker_url),
        IDM_SETTINGS => crate::settings::open(hwnd.0 as isize, WM_SETTINGS_SAVED, WM_SIGN_IN),
        IDM_OPEN_TIMESHEET => open_timesheet(&(*ptr).core.config),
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
        chosen => (*ptr).pick_team(chosen),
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
                Action::ClockIn(r) => (*ptr).core.wake(r),
                Action::Close("suspend") => (*ptr).core.prepare_for_suspend(),
                Action::Close(r) => (*ptr).core.close_event(r),
                Action::Ignore => Vec::new(),
            };
            apply_effects(ptr, effects);
            LRESULT(1)
        }
        WM_WTSSESSION_CHANGE => {
            let effects = match map_session(wparam.0 as u32) {
                Action::ClockIn(r) => {
                    crate::edge::set_locked(false);
                    (*ptr).core.wake(r)
                }
                Action::Close(r) => {
                    crate::edge::set_locked(true);
                    (*ptr).core.close_event(r)
                }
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
                    RailAction::PickTeam => {
                        if let Some(menu) = team_menu(ptr) {
                            (*ptr).pick_team(track_menu(hwnd, menu));
                        }
                    }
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
        WM_TEAM_SWITCHED => {
            if wparam.0 != 0 {
                (*ptr).do_sync();
            } else {
                (*ptr).notify(
                    "clocked",
                    "Couldn't switch. Check your connection and try again.",
                );
            }
            LRESULT(0)
        }
        WM_SETTINGS_SAVED => {
            let effects = (*ptr).core.reload();
            apply_theme(&(*ptr).core.conn);
            crate::edge::refresh_theme();
            crate::edge::set_rail_prefs((*ptr).rail_prefs());
            (*ptr).do_sync();
            apply_effects(ptr, effects);
            if wparam.0 != 0 {
                (*ptr).notify(
                    "clocked",
                    "Settings saved, but some options could not be updated.",
                );
            }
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
            (*ptr).core.shutdown_and_sync("shutdown");
            LRESULT(1)
        }
        WM_ENDSESSION => {
            if wparam.0 == 0 {
                let effects = (*ptr).core.shutdown_cancelled();
                apply_effects(ptr, effects);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_HEARTBEAT => {
                    let effects = (*ptr).core.heartbeat();
                    apply_effects(ptr, effects);
                }
                TIMER_POLICY => {
                    crate::edge::check_visibility();
                    let effects = (*ptr).core.policy_tick();
                    if effects.is_empty() {
                        (*ptr).refresh_projects();
                    } else {
                        apply_effects(ptr, effects);
                    }
                }
                TIMER_SYNC => {
                    crate::sync::periodic_refresh();
                    if (*ptr).core.periodic_sync_due() {
                        (*ptr).do_sync();
                    }
                }
                TIMER_UPDATE_CHECK => (*ptr).check_for_updates(false),
                _ => {}
            }
            LRESULT(0)
        }
        WM_TRAY => {
            match (lparam.0 as u32) & 0xFFFF {
                WM_LBUTTONUP => {
                    if crate::flyout::toggle(
                        hwnd,
                        WM_FLYOUT_ACTION,
                        crate::tray::icon_rect(hwnd),
                        (*ptr).flyout_snapshot(),
                    ) {
                        projects::request_refresh();
                        (*ptr).do_sync();
                    }
                }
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
                Some(FlyoutAction::PickTeam) => {
                    if let Some(menu) = team_menu(ptr) {
                        crate::ui::theme::apply_to_menus();
                        let chosen = crate::flyout::drop_down(menu);
                        let _ = DestroyMenu(menu);
                        (*ptr).pick_team(chosen);
                    }
                }
                Some(FlyoutAction::OpenMenu) => {
                    crate::flyout::hide();
                    show_menu(hwnd, ptr);
                }
                None => {}
            }
            LRESULT(0)
        }
        WM_LIVE => {
            (*ptr).do_sync();
            LRESULT(0)
        }
        WM_SYNC_DONE => {
            let app = &mut *ptr;
            let again = app.sync.finish();
            let raw = wparam.0 as *mut crate::sync::SyncResult;
            if !raw.is_null() {
                let result = *Box::from_raw(raw);
                if result.manual {
                    app.notify("clocked", &result.notify_body());
                }
            }
            if again {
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
            app.core.shutdown_and_sync("quit");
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
        let name = if crate::paths::isolated() {
            w!("Local\\ClockedSingleInstanceDebug")
        } else {
            w!("Local\\ClockedSingleInstance")
        };
        let _mutex = CreateMutexW(None, true, name)?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            logln!("another instance is already running; exiting");
            return Ok(());
        }

        let _dpi = DpiScope::enter();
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
        let mut core = crate::desktop::DesktopState::new();
        core.keep_questions_until_answered();
        apply_theme(&core.conn);
        let ptr = Box::into_raw(Box::new(AppState {
            core,
            hwnd,
            nid,
            tray_current: false,
            icons,
            taskbar_created,
            sync: Default::default(),
            projects_in_use: false,
            actions: Actions::default(),
            edge: crate::edge::create(hwnd, WM_PROMPT_ANSWER, WM_RAIL_ACTION),
            native_prompt_up: false,
            update_status: crate::update::UpdateStatus::Unknown,
            update_checked_at: None,
        }));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);

        let prefs = (*ptr).rail_prefs();
        let placement = Placement::load(&(*ptr).core.conn, prefs).unwrap_or_else(|e| {
            crate::logln!("rail placement error: {e}");
            Placement::default()
        });
        crate::edge::restore_rail(placement.anchor, placement.pinned, prefs);

        // Apply the initial tracking state before adding the icon to the tray.
        let address = hwnd.0 as isize;
        crate::live::start(&(*ptr).core.config, move || {
            let hwnd = HWND(address as *mut core::ffi::c_void);
            let _ = PostMessageW(Some(hwnd), WM_LIVE, WPARAM(0), LPARAM(0));
        });
        let effects = (*ptr).core.startup(true);
        apply_effects(ptr, effects);

        let _ = RegisterSuspendResumeNotification(HANDLE(hwnd.0), DEVICE_NOTIFY_WINDOW_HANDLE);
        let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        crate::tray::add(&(*ptr).nid);

        let _ = SetTimer(Some(hwnd), TIMER_HEARTBEAT, 60_000, None);
        let _ = SetTimer(
            Some(hwnd),
            TIMER_POLICY,
            POLICY_INTERVAL.as_millis() as u32,
            None,
        );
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

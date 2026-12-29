//! Hidden top-level Win32 window: the single message loop that captures power,
//! session (lock/unlock), and shutdown events, hosts the tray icon, and drives
//! the heartbeat/sync timers.
//!
//! NOTE: a *top-level* window is required — message-only (`HWND_MESSAGE`)
//! windows never receive `WM_POWERBROADCAST`. The window is created but never
//! shown.

use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, FALSE, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT,
    TRUE, WPARAM,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Power::RegisterSuspendResumeNotification;
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId};
use windows::Win32::UI::Controls::{
    TASKDIALOGCONFIG, TASKDIALOG_BUTTON, TASKDIALOG_NOTIFICATIONS, TDF_USE_COMMAND_LINKS,
    TDM_CLICK_BUTTON, TDN_CREATED, TDN_DESTROYED,
};
use windows::Win32::UI::Shell::{ShellExecuteW, NOTIFYICONDATAW};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::desktop::format_duration;
use crate::events::{map_power, map_session, Action};
use crate::flyout::{FlyoutAction, FlyoutSnapshot};
use crate::tray::{TrayIcons, TrayState};

const CLASS_NAME: PCWSTR = w!("ClockedHiddenWindow");

// Custom + timer identifiers.
const WM_TRAY: u32 = WM_APP + 1;
const WM_SYNC_DONE: u32 = WM_APP + 2;
const WM_PROMPT_AFTER_HOURS: u32 = WM_APP + 3;
const WM_SETTINGS_SAVED: u32 = WM_APP + 4;
const WM_UPDATE_CHECK_DONE: u32 = WM_APP + 5;
const WM_PROMPT_IDLE_RECLAIM: u32 = WM_APP + 6;
/// WPARAM: `Box<String>` with the Worker URL to sign in to.
const WM_SIGN_IN: u32 = WM_APP + 7;
/// WPARAM: `Box<Result<SignedIn, String>>`.
const WM_SIGN_IN_DONE: u32 = WM_APP + 8;
const WM_FLYOUT_ACTION: u32 = WM_APP + 9;
const TIMER_HEARTBEAT: usize = 1;
const TIMER_SYNC: usize = 2;
const TIMER_UPDATE_CHECK: usize = 3;
/// Fast poll for foreground focus changes (segment-accurate app timing).
const TIMER_ACTIVITY: usize = 4;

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

// Keep the tray short: a few project lines, at most one site line.
const BREAKDOWN_MAX_ROWS: usize = 3;
const CONTEXT_MAX_ROWS: usize = 2;

struct AppState {
    core: crate::desktop::DesktopState,
    hwnd: HWND,
    nid: NOTIFYICONDATAW,
    icons: TrayIcons,
    taskbar_created: u32,
    syncing: bool,
    after_hours_dialog_up: bool,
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

    fn project_breakdown(&self, now: DateTime<Utc>) -> Vec<(String, i64)> {
        if !self.core.config.track_projects {
            return Vec::new();
        }
        let mut rows = crate::db::today_by_project(&self.core.conn, now).unwrap_or_default();
        if rows.len() > BREAKDOWN_MAX_ROWS {
            let other = rows.drain(BREAKDOWN_MAX_ROWS..).map(|(_, secs)| secs).sum();
            rows.push(("Other".into(), other));
        }
        rows
    }

    fn flyout_snapshot(&self) -> FlyoutSnapshot {
        let now = Utc::now();
        let config = &self.core.config;
        let state = self.tray_state();
        let subtitle = match state {
            TrayState::Tracking => {
                if let Some(label) = self.core.current_activity_label() {
                    format!("Today · {label}")
                } else if let Some(started) = self.core.session_started_local() {
                    format!("Tracking since {}", started.format("%H:%M"))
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
            breakdown: self.project_breakdown(now),
            configured: config.is_configured(),
            has_timesheet_url: !config.effective_worker_url().trim().is_empty(),
            syncing: self.syncing,
        }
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
                crate::tray::notify(
                    &self.nid,
                    "clocked",
                    "Sign in first: click the clocked icon and choose Sign in.",
                );
            }
            return;
        }
        if self.syncing {
            if manual {
                crate::tray::notify(&self.nid, "clocked", "Sync already in progress…");
            }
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
                crate::tray::notify(
                    &self.nid,
                    "clocked update available",
                    &format!("Version v{version} is ready to download from the tray menu."),
                );
            }
            crate::update::UpdateStatus::UpToDate { version } => {
                crate::logln!("clocked is up to date: v{version}");
                if manual {
                    crate::tray::notify(
                        &self.nid,
                        "clocked",
                        &format!("You're up to date on v{version}."),
                    );
                }
            }
            crate::update::UpdateStatus::Failed if manual => {
                crate::tray::notify(
                    &self.nid,
                    "clocked",
                    "Couldn't check for updates. Try again later.",
                );
            }
            crate::update::UpdateStatus::Failed => {}
            crate::update::UpdateStatus::Unknown | crate::update::UpdateStatus::Checking => {}
        }
    }
}

fn prompt_after_hours(hwnd: HWND) -> bool {
    let text = to_wide("It's outside your working hours. Are you working?");
    let title = to_wide("clocked");
    unsafe {
        MessageBoxW(
            Some(hwnd),
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
        ) == IDYES
    }
}

const AWAY_COUNT: i32 = 100;
const AWAY_FROM_NOW: i32 = 101;
const AWAY_DONE: i32 = 102;

thread_local! {
    /// The open after-hours away task dialog, so work-hours start can click it closed.
    static AWAY_DIALOG: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

type TaskDialogIndirectFn = unsafe extern "system" fn(
    *const TASKDIALOGCONFIG,
    *mut i32,
    *mut i32,
    *mut windows::core::BOOL,
) -> windows::core::HRESULT;

/// Resolved at runtime: only Common-Controls v6 exports it, and a missing manifest
/// must not stop the app from launching.
fn task_dialog_indirect() -> Option<TaskDialogIndirectFn> {
    unsafe {
        let module = LoadLibraryW(w!("comctl32.dll")).ok()?;
        let proc = GetProcAddress(module, windows::core::s!("TaskDialogIndirect"))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            TaskDialogIndirectFn,
        >(proc))
    }
}

unsafe extern "system" fn away_dialog_callback(
    hwnd: HWND,
    msg: TASKDIALOG_NOTIFICATIONS,
    _wparam: WPARAM,
    _lparam: LPARAM,
    _data: isize,
) -> windows::core::HRESULT {
    if msg == TDN_CREATED {
        AWAY_DIALOG.with(|d| d.set(hwnd.0 as isize));
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE,
        );
        let _ = SetForegroundWindow(hwnd);
    } else if msg == TDN_DESTROYED {
        AWAY_DIALOG.with(|d| d.set(0));
    }
    windows::core::HRESULT(0)
}

fn prompt_away_after_hours(hwnd: HWND, minutes: i64) -> crate::desktop::AwayAnswer {
    use crate::desktop::AwayAnswer;
    let Some(task_dialog) = task_dialog_indirect() else {
        return if prompt_after_hours(hwnd) {
            AwayAnswer::FromNow
        } else {
            AwayAnswer::Done
        };
    };
    let title = to_wide("clocked");
    let main = to_wide(&format!(
        "You were away for about {minutes} min, and it's outside your working hours."
    ));
    let count = to_wide(&format!(
        "Count it and keep working\nAdds the {minutes} min you were away"
    ));
    let from_now = to_wide("Keep working from now\nThe away time isn't counted");
    let done = to_wide("I'm done\nStay clocked out for the rest of the day");
    let buttons = [
        TASKDIALOG_BUTTON {
            nButtonID: AWAY_COUNT,
            pszButtonText: PCWSTR(count.as_ptr()),
        },
        TASKDIALOG_BUTTON {
            nButtonID: AWAY_FROM_NOW,
            pszButtonText: PCWSTR(from_now.as_ptr()),
        },
        TASKDIALOG_BUTTON {
            nButtonID: AWAY_DONE,
            pszButtonText: PCWSTR(done.as_ptr()),
        },
    ];
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: hwnd,
        dwFlags: TDF_USE_COMMAND_LINKS,
        pszWindowTitle: PCWSTR(title.as_ptr()),
        pszMainInstruction: PCWSTR(main.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: AWAY_FROM_NOW,
        pfCallback: Some(away_dialog_callback),
        ..Default::default()
    };
    let mut clicked = 0;
    let result = unsafe {
        task_dialog(
            &config,
            &mut clicked,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if result.is_err() {
        crate::logln!("away prompt failed: {result:?}");
    }
    match clicked {
        AWAY_COUNT => AwayAnswer::CountAway,
        AWAY_DONE => AwayAnswer::Done,
        _ => AwayAnswer::FromNow,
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
    let labels: Vec<_> = state
        .teams
        .iter()
        .map(|team| {
            let suffix = if team.id == state.active {
                "\nCurrently active"
            } else {
                ""
            };
            to_wide(&format!(
                "{}{suffix}",
                team.name.replace(['\r', '\n', '\0'], " ")
            ))
        })
        .collect();
    let buttons: Vec<_> = labels
        .iter()
        .enumerate()
        .map(|(i, label)| TASKDIALOG_BUTTON {
            nButtonID: 100 + i as i32,
            pszButtonText: PCWSTR(label.as_ptr()),
        })
        .collect();
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_USE_COMMAND_LINKS
            | windows::Win32::UI::Controls::TDF_ALLOW_DIALOG_CANCELLATION,
        pszWindowTitle: w!("clocked"),
        pszMainInstruction: w!("Who are you working for?"),
        pszContent: w!("Switch now on all devices. Past hours stay where they are."),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        ..Default::default()
    };
    let dialog = task_dialog_indirect().ok_or("Team dialog unavailable")?;
    let mut clicked = 0;
    unsafe {
        dialog(
            &config,
            &mut clicked,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
        .ok()?
    };
    if let Some(team) = state.teams.get((clicked - 100) as usize) {
        client
            .post(url)
            .bearer_auth(&cfg.bearer_token)
            .json(&serde_json::json!({"action":"switch", "to":team.id, "expected":state.active}))
            .send()?
            .error_for_status()?;
    }
    Ok(())
}

fn prompt_reclaim(hwnd: HWND, minutes: i64) -> bool {
    let text = to_wide(&format!(
        "You were away for about {minutes} min with no keyboard or mouse activity.\n\n\
         Were you still working (e.g. in a meeting, on a call, or reading)? \
         Count that time as worked?"
    ));
    let title = to_wide("clocked");
    unsafe {
        MessageBoxW(
            Some(hwnd),
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
        ) == IDYES
    }
}

unsafe fn apply_effects(ptr: *mut AppState, effects: Vec<crate::desktop::Effect>) {
    for effect in effects {
        match effect {
            crate::desktop::Effect::Sync => (*ptr).do_sync(),
            crate::desktop::Effect::Notify(body) => {
                crate::tray::notify(&(*ptr).nid, "clocked", &body)
            }
            crate::desktop::Effect::PromptAfterHours => {
                let _ = PostMessageW(
                    Some((*ptr).hwnd),
                    WM_PROMPT_AFTER_HOURS,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            crate::desktop::Effect::PromptReclaim { minutes } => {
                let _ = PostMessageW(
                    Some((*ptr).hwnd),
                    WM_PROMPT_IDLE_RECLAIM,
                    WPARAM(minutes as usize),
                    LPARAM(0),
                );
            }
            crate::desktop::Effect::DismissAfterHoursPrompt => {
                let away = AWAY_DIALOG.with(|d| d.get());
                if away != 0 {
                    let _ = SendMessageW(
                        HWND(away as *mut core::ffi::c_void),
                        TDM_CLICK_BUTTON.0 as u32,
                        Some(WPARAM(AWAY_FROM_NOW as usize)),
                        None,
                    );
                } else if (*ptr).after_hours_dialog_up {
                    dismiss_owned_message_box((*ptr).hwnd);
                }
            }
        }
    }
    (*ptr).update_tooltip();
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// End a `MessageBoxW` owned by `owner` (dialog class `#32770`) by simulating
/// Yes. Called from the nested pump while the after-hours box is up so work
/// start can clear it without a click. No-op when no matching dialog exists.
fn dismiss_owned_message_box(owner: HWND) {
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        let owner = HWND(lparam.0 as *mut core::ffi::c_void);
        let dlg_owner = match GetWindow(hwnd, GW_OWNER) {
            Ok(h) => h,
            Err(_) => return TRUE,
        };
        if dlg_owner.0 != owner.0 {
            return TRUE;
        }
        let mut class = [0u16; 32];
        let n = GetClassNameW(hwnd, &mut class);
        if n <= 0 {
            return TRUE;
        }
        let class_name = String::from_utf16_lossy(&class[..n as usize]);
        if class_name != "#32770" {
            return TRUE;
        }
        // Prefer EndDialog (MessageBox is a dialog). IDYES matches a Yes click.
        let _ = EndDialog(hwnd, IDYES.0 as isize);
        FALSE
    }
    unsafe {
        let _ = EnumThreadWindows(
            GetCurrentThreadId(),
            Some(enum_proc),
            LPARAM(owner.0 as isize),
        );
    }
}

/// Format a duration in seconds as `2h 05m`, or `45m` under an hour, for the
/// tray breakdown lines.
fn truncate(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        s.to_string()
    } else {
        let t: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{t}…")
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
    let wide = to_wide(url);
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

/// Build and show the tray context menu. Uses `TPM_RETURNCMD` and holds no
/// borrow of `AppState` while `TrackPopupMenu` pumps its own modal loop.
unsafe fn show_menu(hwnd: HWND, ptr: *mut AppState) {
    let (
        status,
        today,
        breakdown,
        contexts,
        suggestions,
        worker_url,
        clocked_in,
        configured,
        update_label,
        update_enabled,
    ) = {
        let app = &*ptr;
        let update = app.effective_update_status();
        let now = Utc::now();
        let (contexts, suggestions) = if app.config.track_projects {
            (
                crate::db::today_by_context(&app.conn, now).unwrap_or_default(),
                crate::db::suggest_assignments(&app.conn, &app.rules, 3).unwrap_or_default(),
            )
        } else {
            (Vec::new(), Vec::new())
        };
        (
            app.status_line(),
            app.today_line(),
            app.project_breakdown(now),
            contexts,
            suggestions,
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
    let wstatus = to_wide(&status);
    let wtoday = to_wide(&today);
    let _ = AppendMenuW(menu, MF_GRAYED, 0, PCWSTR(wstatus.as_ptr()));
    let _ = AppendMenuW(menu, MF_GRAYED, 0, PCWSTR(wtoday.as_ptr()));

    // —— Compact breakdown (projects, then top sites) ——
    if !breakdown.is_empty() || !contexts.is_empty() {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    }
    for (project, secs) in &breakdown {
        // Fixed-width feel: "  Coding              1h 20m"
        let line = to_wide(&format!(
            "  {:<18}  {}",
            truncate(project, 18),
            format_duration(*secs)
        ));
        let _ = AppendMenuW(menu, MF_GRAYED, 0, PCWSTR(line.as_ptr()));
    }
    if !contexts.is_empty() {
        // Indent sites under projects so the menu reads as one block.
        for (ctx, secs) in contexts.iter().take(CONTEXT_MAX_ROWS) {
            let line = to_wide(&format!(
                "    · {:<16} {}",
                truncate(ctx, 16),
                format_duration(*secs)
            ));
            let _ = AppendMenuW(menu, MF_GRAYED, 0, PCWSTR(line.as_ptr()));
        }
    }
    // Unassigned apps with enough time — nudge to Settings → Projects.
    if !suggestions.is_empty() {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_GRAYED, 0, w!("Unassigned (set in Settings)"));
        for (app, secs) in suggestions.iter() {
            let label = crate::rules::pretty_app_name(app);
            let line = to_wide(&format!(
                "  {:<18}  {}",
                truncate(&label, 18),
                format_duration(*secs)
            ));
            let _ = AppendMenuW(menu, MF_GRAYED, 0, PCWSTR(line.as_ptr()));
        }
    }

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

    // —— Secondary (only when useful) ——
    if configured {
        let _ = AppendMenuW(menu, MF_STRING, IDM_WORK_TEAM, w!("Working for..."));
        let _ = AppendMenuW(menu, MF_STRING, IDM_SYNC_NOW, w!("Sync now"));
    }
    // Always show updates: clickable to re-check, or opens download when one exists.
    // Only grayed while a check is in flight (`update_enabled` false).
    let update_flags = if update_enabled { MF_STRING } else { MF_GRAYED };
    let wupdate = to_wide(&update_label);
    let _ = AppendMenuW(
        menu,
        update_flags,
        IDM_DOWNLOAD_UPDATE,
        PCWSTR(wupdate.as_ptr()),
    );

    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, IDM_QUIT, w!("Quit"));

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

    match cmd.0 as usize {
        IDM_PAUSE => {
            let effects = (*ptr).core.toggle_pause();
            apply_effects(ptr, effects);
        }
        IDM_SIGN_IN => sign_in(hwnd, worker_url),
        IDM_SETTINGS => crate::settings::open(hwnd.0 as isize, WM_SETTINGS_SAVED, WM_SIGN_IN),
        IDM_OPEN_TIMESHEET => open_timesheet(&(*ptr).core.config),
        IDM_WORK_TEAM => {
            let cfg = (*ptr).core.config.clone();
            std::thread::spawn(move || {
                if choose_work_team(&cfg).is_err() {
                    MessageBoxW(None, w!("Could not confirm the active team. Check your connection and reopen Working for."), w!("clocked"), MB_ICONWARNING | MB_SETFOREGROUND);
                }
            });
        }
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
            if matches!(map_power(wparam.0 as u32), Action::Close("suspend")) {
                (*ptr).core.prepare_for_suspend();
                return LRESULT(1);
            }
            let effects = match map_power(wparam.0 as u32) {
                Action::ClockIn(r) => (*ptr).core.open_event(r),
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
        WM_PROMPT_AFTER_HOURS => {
            let (show, effects) = (*ptr).core.begin_after_hours_prompt();
            apply_effects(ptr, effects);
            if show {
                (*ptr).after_hours_dialog_up = true;
                let effects = match (*ptr).core.pending_away_minutes() {
                    Some(minutes) => {
                        let answer = prompt_away_after_hours(hwnd, minutes);
                        (*ptr).after_hours_dialog_up = false;
                        (*ptr).core.answer_away_after_hours(answer)
                    }
                    None => {
                        let working = prompt_after_hours(hwnd);
                        (*ptr).after_hours_dialog_up = false;
                        (*ptr).core.answer_after_hours(working)
                    }
                };
                apply_effects(ptr, effects);
            }
            LRESULT(0)
        }
        WM_PROMPT_IDLE_RECLAIM => {
            let reclaim = prompt_reclaim(hwnd, wparam.0 as i64);
            let effects = (*ptr).core.answer_reclaim(reclaim);
            apply_effects(ptr, effects);
            LRESULT(0)
        }
        WM_SETTINGS_SAVED => {
            (*ptr).core.reload();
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
                    (*ptr).core.record_activity_tick();
                    let effects = (*ptr).core.heartbeat();
                    apply_effects(ptr, effects);
                }
                TIMER_ACTIVITY => {
                    // ~5s: auto-dismiss after-hours dialog soon after work start
                    // (heartbeat alone is 60s and can leave the box up too long).
                    let effects = (*ptr).core.maybe_enter_working_hours();
                    (*ptr).core.record_activity_tick();
                    apply_effects(ptr, effects);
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
                    crate::tray::notify(&app.nid, "clocked", &result.notify_body());
                }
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
            crate::flyout::destroy();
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
        let ptr = Box::into_raw(Box::new(AppState {
            core: crate::desktop::DesktopState::new(),
            hwnd,
            nid,
            icons,
            taskbar_created,
            syncing: false,
            after_hours_dialog_up: false,
            update_status: crate::update::UpdateStatus::Unknown,
            update_checked_at: None,
        }));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);

        // Apply the initial tracking state before adding the icon to the tray.
        let effects = (*ptr).core.startup(true);
        apply_effects(ptr, effects);

        let _ = RegisterSuspendResumeNotification(HANDLE(hwnd.0), DEVICE_NOTIFY_WINDOW_HANDLE);
        let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        crate::tray::add(&(*ptr).nid);

        let _ = SetTimer(Some(hwnd), TIMER_HEARTBEAT, 60_000, None);
        // 5s focus poll — segment tracker attributes exact elapsed times.
        let _ = SetTimer(Some(hwnd), TIMER_ACTIVITY, 5_000, None);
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

//! Linux desktop layer: GTK/AppIndicator tray UI, Wayland idle tracking,
//! Hyprland/logind lock detection, and suspend-aware session accounting.

mod gtk;
mod settings;
mod sleep;

use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::ops::{Deref, DerefMut};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::Utc;

use crate::desktop::{DesktopState, Effect};
use crate::projects::{self, View};

const TICK_SECS: u32 = 5;

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let Some(_instance_lock) = InstanceLock::acquire()? else {
        crate::logln!("another instance is already running; exiting");
        return Ok(());
    };
    if !gtk::init() {
        return Err("GTK could not connect to the current desktop session".into());
    }

    let mut app = Box::new(AppState::new());
    let app_ptr = (&mut *app) as *mut AppState;
    let app_address = app_ptr as usize;
    // SIGINT and SIGTERM.
    for signal in [2, 15] {
        gtk::on_signal(signal, stop_callback, app_ptr.cast());
    }
    if !crate::paths::isolated() {
        app.sleep_requests = Some(sleep::start(move || {
            gtk::post(sleep_callback, app_address as *mut std::ffi::c_void)
        }));
    }
    app.ui = Some(Ui::new(app_ptr));
    crate::live::start(&app.core.config, move || {
        gtk::post(live_callback, app_address as *mut _)
    });
    let startup_effects = app.on_startup();
    apply_effects(app_ptr, startup_effects);

    gtk::timer(TICK_SECS, tick_callback, app_ptr.cast());
    gtk::main_loop();

    if !app.shut_down {
        app.shutdown("quit");
    }
    Ok(())
}

struct AppState {
    core: DesktopState,
    sync: crate::sync::Queue,
    ui: Option<Ui>,
    ticks: u64,
    last_locked: Option<bool>,
    sleep_clock: SleepClock,
    /// Tracking was stopped for a sleep whose end has not been handled yet.
    awaiting_resume: bool,
    shut_down: bool,
    sleep_requests: Option<std::sync::mpsc::Receiver<sleep::Request>>,
    sign_in_outcome: Option<std::sync::mpsc::Receiver<Result<crate::signin::SignedIn, String>>>,
    /// `prompt_callback` is running; it picks up newer questions by itself.
    asking: bool,
}

impl Deref for AppState {
    type Target = DesktopState;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl DerefMut for AppState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.core
    }
}

impl AppState {
    fn new() -> Self {
        let locked = session_locked();
        if locked.is_none() {
            crate::logln!(
                "screen lock state unavailable; locking will not stop the clock until it can be read"
            );
        }
        Self {
            core: DesktopState::new(),
            sync: Default::default(),
            ui: None,
            ticks: 0,
            last_locked: locked,
            sleep_clock: SleepClock::new(),
            awaiting_resume: false,
            shut_down: false,
            sleep_requests: None,
            sign_in_outcome: None,
            asking: false,
        }
    }

    fn on_startup(&mut self) -> Vec<Effect> {
        // Do not begin a session when autostart happens into an already-locked
        // desktop. The first unlock transition will start it.
        let effects = self.core.startup(self.last_locked != Some(true));
        self.check_for_updates();
        // Starts the Wayland listener immediately instead of waiting one minute.
        let _ = crate::idle::idle_duration();
        effects
    }

    fn tick(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        let locked_now = session_locked().or(self.last_locked);
        if let Some(slept) = self.sleep_clock.suspend_duration() {
            effects.extend(self.resume_after_suspend(slept, locked_now == Some(true)));
        }
        if let (Some(previous), Some(current)) = (self.last_locked, locked_now) {
            if current != previous {
                if current {
                    effects.extend(self.core.close_event("lock"));
                } else {
                    effects.extend(self.core.wake("unlock"));
                }
            }
        }
        self.last_locked = locked_now;

        effects.extend(self.take_sign_in());

        self.ticks = self.ticks.wrapping_add(1);
        effects.extend(if self.ticks.is_multiple_of(60 / TICK_SECS as u64) {
            self.core.heartbeat()
        } else {
            self.core.policy_tick()
        });
        if self
            .ticks
            .is_multiple_of(crate::sync::SYNC_INTERVAL.as_secs() / TICK_SECS as u64)
        {
            crate::sync::periodic_refresh();
            if self.core.periodic_sync_due() {
                effects.push(Effect::Sync);
            }
        }
        if self.ticks.is_multiple_of(6 * 3600 / TICK_SECS as u64) {
            self.check_for_updates();
        }
        effects
    }

    /// The outcome of a finished browser sign-in, if one is waiting.
    fn take_sign_in(&mut self) -> Vec<Effect> {
        let outcome = self.sign_in_outcome.as_ref().map(|rx| rx.try_recv());
        let Some(Ok(result)) = outcome else {
            return Vec::new();
        };
        self.sign_in_outcome = None;
        self.core.finish_sign_in(result)
    }

    fn resume_after_suspend(&mut self, slept: Duration, still_locked: bool) -> Vec<Effect> {
        self.awaiting_resume = false;
        let at = Utc::now()
            - chrono::Duration::from_std(slept).unwrap_or_else(|_| chrono::Duration::zero());
        let mut effects = self.core.close_event_at("suspend", at);
        crate::logln!(
            "resume detected after {:.1}s suspended",
            slept.as_secs_f64()
        );
        if !still_locked {
            effects.extend(self.core.wake("resume"));
        } else {
            crate::live::wake("resume");
            projects::request_refresh();
            effects.push(Effect::Sync);
        }
        effects
    }

    fn do_sync(&mut self) {
        self.start_sync(false);
    }

    fn start_sync(&mut self, manual: bool) {
        if let Err(text) = self.core.begin_sync(&mut self.sync) {
            if manual {
                notify(text);
            }
            return;
        }
        let address = self as *mut Self as usize;
        crate::sync::spawn(self.config.clone(), manual, move |result| {
            gtk::post(sync_done, address as *mut _);
            if result.manual {
                notify(&result.notify_body());
            }
        });
    }

    fn open_timesheet(&self, work: bool) {
        let config = self.config.clone();
        let fallback = config.effective_worker_url().to_string();
        std::thread::spawn(move || {
            let mut url = crate::sync::desktop_login_url(&config).unwrap_or(fallback);
            if work {
                url.push_str("#work");
            }
            open_url(&url);
        });
    }

    /// Sign in through the browser; `sign_in_callback` picks up the outcome.
    fn sign_in(&mut self) {
        let (done, outcome) = std::sync::mpsc::channel();
        self.sign_in_outcome = Some(outcome);
        let address = self as *mut Self as usize;
        crate::signin::start(
            self.config.effective_worker_url().to_string(),
            open_url,
            move |result| {
                let _ = done.send(result);
                gtk::post(sign_in_callback, address as *mut _);
            },
        );
    }

    /// `autostart` and `projects` are what the dialog opened with.
    fn apply_settings(&mut self, update: settings::Update, autostart: bool, projects: bool) {
        if let Err(e) = update.config.save() {
            crate::logln!("settings save error: {e}");
            notify(&format!("Could not save settings: {e}"));
            return;
        }

        let mut autostart_error = None;
        if update.autostart != autostart {
            let result = if update.autostart {
                crate::autostart::enable()
            } else {
                crate::autostart::disable()
            };
            if let Err(e) = result {
                crate::logln!("autostart update error: {e}");
                autostart_error = Some(e);
            }
        }
        if update.projects != projects {
            if let Err(e) = projects::set_enabled(&self.core.conn, update.projects) {
                crate::logln!("projects error: {e}");
            }
        }
        let effects = self.core.reload();
        if let Some(e) = autostart_error {
            notify(&format!(
                "Settings saved, but start at login could not be updated: {e}"
            ));
        } else {
            notify("Settings saved.");
        }
        self.do_sync();
        apply_effects(self, effects);
    }

    fn toggle_autostart(&mut self) {
        let result = if crate::autostart::is_enabled() {
            crate::autostart::disable()
        } else {
            crate::autostart::enable()
        };
        if let Err(e) = result {
            crate::logln!("autostart update error: {e}");
            notify(&format!("Could not update login startup: {e}"));
        }
    }

    fn check_for_updates(&self) {
        std::thread::spawn(|| match crate::update::check_latest() {
            Ok(crate::update::UpdateStatus::Available { version, .. }) => notify(&format!(
                "clocked v{version} is available at {}",
                crate::update::DOWNLOAD_URL
            )),
            Ok(_) => {}
            Err(e) => crate::logln!("update check error: {e}"),
        });
    }

    fn shutdown(&mut self, reason: &str) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.core.shutdown_and_sync(reason);
    }

    /// Work on `project` from now on, or on none.
    fn pick_project(&mut self, project: Option<&str>) {
        if let Err(e) = projects::switch(&self.core.conn, project, Utc::now()) {
            crate::logln!("projects error: {e}");
        }
        self.do_sync();
        self.refresh_ui();
    }

    fn refresh_ui(&self) {
        let Some(ui) = &self.ui else {
            return;
        };
        match projects::view(&self.core.conn) {
            Ok(view) => ui.show_projects(view),
            Err(e) => crate::logln!("projects error: {e}"),
        }
        let status = self.status_line();
        let today = self.today_line();
        let pause = if self.is_manual() {
            if self.is_clocked_in() {
                "Clock out"
            } else {
                "Clock in"
            }
        } else if self.is_clocked_in() {
            "Pause tracking"
        } else {
            "Resume tracking"
        };
        let autostart = if crate::autostart::is_enabled() {
            "Disable start at login"
        } else {
            "Enable start at login"
        };
        let sign_in = if self.config.is_configured() {
            "Sign in again…"
        } else {
            "Sign in…"
        };
        let tooltip = format!("{status} · {today}");
        let text = [
            status,
            today,
            pause.into(),
            autostart.into(),
            sign_in.into(),
        ];
        if ui.shown_text.borrow().as_ref() == Some(&text) {
            return;
        }
        let items = [ui.status, ui.today, ui.pause, ui.autostart, ui.sign_in];
        for (item, label) in items.into_iter().zip(&text) {
            gtk::set_label(item, label);
        }
        gtk::tooltip(ui.indicator, &ui.icon_name, &tooltip);
        ui.shown_text.replace(Some(text));
    }
}

struct Ui {
    indicator: gtk::Widget,
    icon_name: String,
    status: gtk::Widget,
    today: gtk::Widget,
    pause: gtk::Widget,
    autostart: gtk::Widget,
    sign_in: gtk::Widget,
    app: *mut AppState,
    projects: gtk::Widget,
    /// What the project list currently shows.
    shown_projects: RefCell<Option<View>>,
    /// What the other menu items show, in the order `refresh_ui` lists them.
    shown_text: RefCell<Option<[String; 5]>>,
}

/// What a click on a project in the menu means.
struct Pick {
    app: *mut AppState,
    project: Option<String>,
}

impl Ui {
    fn new(app: *mut AppState) -> Self {
        let data = app.cast();
        let menu = gtk::menu();
        let status = gtk::menu_item(menu, "Starting…", None, data);
        let today = gtk::menu_item(menu, "Today", None, data);
        gtk::set_sensitive(status, false);
        gtk::set_sensitive(today, false);
        gtk::separator(menu);
        let pause = gtk::menu_item(menu, "Pause tracking", Some(on_pause), data);
        gtk::menu_item(menu, "Open timesheet", Some(on_timesheet), data);
        let projects = gtk::menu_item(menu, "Working on", None, data);
        gtk::menu_item(menu, "Working for...", Some(on_work), data);
        gtk::menu_item(menu, "Sync now", Some(on_sync), data);
        gtk::separator(menu);
        let sign_in = gtk::menu_item(menu, "Sign in…", Some(on_sign_in), data);
        gtk::menu_item(menu, "Settings…", Some(on_settings), data);
        let autostart = gtk::menu_item(menu, "Enable start at login", Some(on_autostart), data);
        gtk::separator(menu);
        gtk::menu_item(menu, "Quit", Some(on_quit), data);
        gtk::on_map(menu, on_open, data);
        gtk::show_all(menu);
        gtk::set_visible(projects, false);

        let icon_name = "clocked-symbolic".to_string();
        let indicator = gtk::indicator(menu, &icon_name, tray_icon_theme_path().as_deref());
        Self {
            indicator,
            icon_name,
            status,
            today,
            pause,
            autostart,
            sign_in,
            app,
            projects,
            shown_projects: RefCell::new(None),
            shown_text: RefCell::new(None),
        }
    }

    /// List the projects under "Working on", which is hidden while not in use.
    fn show_projects(&self, view: View) {
        if self.shown_projects.borrow().as_ref() == Some(&view) {
            return;
        }
        let menu = gtk::menu();
        let add = |name: &str, project: Option<&str>, active: bool| {
            let mark = if active { "✓ " } else { "    " };
            let pick = Box::new(Pick {
                app: self.app,
                project: project.map(str::to_string),
            });
            gtk::menu_item_owning(
                menu,
                &format!("{mark}{name}"),
                Some(on_project),
                Box::into_raw(pick).cast(),
                Some(free_pick),
            );
        };
        let active = view.active.as_ref().map(|p| p.id.as_str());
        for project in &view.projects {
            let id = project.id.as_str();
            add(&project.name, Some(id), active == Some(id));
        }
        if !view.projects.is_empty() {
            gtk::separator(menu);
        }
        add("No project", None, active.is_none());
        gtk::separator(menu);
        let app = self.app.cast();
        gtk::menu_item(menu, "Manage projects…", Some(on_timesheet), app);
        gtk::set_submenu(self.projects, menu);
        gtk::set_visible(self.projects, view.in_use());
        self.shown_projects.replace(Some(view));
    }
}

fn apply_effects(app: *mut AppState, effects: Vec<Effect>) {
    for effect in effects {
        match effect {
            Effect::Sync => unsafe { (&mut *app).do_sync() },
            Effect::Notify(body) => notify(&body),
            // GLib never re-enters a timer that is still running, so a dialog opened
            // from the tick would stop time tracking until it was answered.
            Effect::PromptChanged if unsafe { !(*app).asking } => {
                gtk::post(prompt_callback, app.cast());
            }
            Effect::PromptChanged => gtk::close_choice(),
            Effect::IdleWarning { deadline } => {
                notify(&crate::desktop::idle_warning_text(deadline))
            }
            // A delivered notification cannot be taken back.
            Effect::ClearIdleWarning => {}
        }
    }
    unsafe { (&*app).refresh_ui() };
}

/// Ask the open question, then whatever question replaced it meanwhile. Holds no
/// borrow of `AppState` during the dialog, which keeps the main loop running.
unsafe extern "C" fn prompt_callback(data: *mut std::ffi::c_void) -> i32 {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let app = data.cast::<AppState>();
        if (*app).shut_down || std::mem::replace(&mut (*app).asking, true) {
            return;
        }
        while let Some(prompt) = (&*app).core.prompt().copied() {
            let text = prompt.text();
            let labels: Vec<&str> = text.options.iter().map(|(_, l)| l.as_str()).collect();
            let answer = gtk::choose("clocked", &text.title, &labels, 0)
                .map_or(prompt.dismissed_answer(), |i| text.options[i].0);
            if (*app).shut_down {
                break;
            }
            // Does nothing when the question went out of date.
            let effects = (&mut *app).core.answer_prompt(prompt.id, answer);
            apply_effects(app, effects);
        }
        (*app).asking = false;
    }));
    0
}

unsafe extern "C" fn sleep_callback(data: *mut std::ffi::c_void) -> i32 {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let ptr = data.cast::<AppState>();
        let app = &mut *ptr;
        let mut effects = Vec::new();
        let mut preparing = false;
        while let Some(Ok(request)) = app
            .sleep_requests
            .as_ref()
            .map(|receiver| receiver.try_recv())
        {
            preparing = true;
            if std::time::Instant::now() < request.deadline && !app.shut_down {
                effects.extend(app.core.prepare_for_suspend());
                app.awaiting_resume = true;
            }
            let _ = request.done.send(());
        }
        if !preparing && !app.shut_down {
            // A failed or very short sleep leaves no gap between the clocks.
            let slept = app.sleep_clock.suspend_duration();
            if slept.is_some() || app.awaiting_resume {
                let locked = session_locked().or(app.last_locked) == Some(true);
                effects.extend(app.resume_after_suspend(slept.unwrap_or_default(), locked));
            }
        }
        apply_effects(ptr, effects);
    }));
    0
}

unsafe extern "C" fn live_callback(data: *mut std::ffi::c_void) -> i32 {
    let _ = std::panic::catch_unwind(|| {
        let app = &mut *data.cast::<AppState>();
        if !app.shut_down {
            app.do_sync();
        }
    });
    0
}

unsafe extern "C" fn sync_done(data: *mut std::ffi::c_void) -> i32 {
    let _ = std::panic::catch_unwind(|| {
        let app = &mut *data.cast::<AppState>();
        if !app.shut_down {
            if app.sync.finish() {
                app.do_sync();
            }
            app.refresh_ui();
        }
    });
    0
}

unsafe extern "C" fn sign_in_callback(data: *mut std::ffi::c_void) -> i32 {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let app = data.cast::<AppState>();
        if !(*app).shut_down {
            let effects = (&mut *app).take_sign_in();
            apply_effects(app, effects);
        }
    }));
    0
}

unsafe extern "C" fn tick_callback(data: *mut std::ffi::c_void) -> i32 {
    let app = data.cast::<AppState>();
    if (*app).shut_down {
        return 0;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let effects = (&mut *app).tick();
        apply_effects(app, effects);
    }));
    1
}

/// Leaves the main loop even when the final save fails.
unsafe fn stop(data: *mut std::ffi::c_void, reason: &str) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        (&mut *data.cast::<AppState>()).shutdown(reason);
    }));
    gtk::quit();
}

unsafe extern "C" fn stop_callback(data: *mut std::ffi::c_void) -> i32 {
    stop(data, "shutdown");
    1
}

unsafe extern "C" fn on_quit(_: gtk::Widget, data: *mut std::ffi::c_void) {
    stop(data, "quit");
}

macro_rules! callback {
    ($name:ident, $body:expr) => {
        unsafe extern "C" fn $name(_: gtk::Widget, data: *mut std::ffi::c_void) {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let app = data.cast::<AppState>();
                if (*app).shut_down {
                    return;
                }
                let effects = $body(&mut *app);
                apply_effects(app, effects);
            }));
        }
    };
}

/// The switch redraws the menu that this item is in, so it waits its turn.
unsafe extern "C" fn on_project(_: gtk::Widget, data: *mut std::ffi::c_void) {
    let pick = &*data.cast::<Pick>();
    let pick = Box::new(Pick {
        app: pick.app,
        project: pick.project.clone(),
    });
    gtk::post(pick_callback, Box::into_raw(pick).cast());
}

unsafe extern "C" fn pick_callback(data: *mut std::ffi::c_void) -> i32 {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let pick = Box::from_raw(data.cast::<Pick>());
        if !(*pick.app).shut_down {
            (&mut *pick.app).pick_project(pick.project.as_deref());
        }
    }));
    0
}

unsafe extern "C" fn free_pick(data: *mut std::ffi::c_void, _closure: *mut std::ffi::c_void) {
    drop(Box::from_raw(data.cast::<Pick>()));
}

callback!(on_open, |_app: &mut AppState| {
    projects::request_refresh();
    vec![Effect::Sync]
});

callback!(on_pause, |app: &mut AppState| app.core.toggle_pause());
callback!(on_work, |app: &mut AppState| {
    app.open_timesheet(true);
    Vec::new()
});
callback!(on_timesheet, |app: &mut AppState| {
    app.open_timesheet(false);
    Vec::new()
});
callback!(on_sync, |app: &mut AppState| {
    app.start_sync(true);
    Vec::new()
});
callback!(on_sign_in, |app: &mut AppState| {
    app.sign_in();
    Vec::new()
});
unsafe extern "C" fn on_settings(_: gtk::Widget, data: *mut std::ffi::c_void) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let app = data.cast::<AppState>();
        if (*app).shut_down {
            return;
        }
        // Do not hold a Rust borrow of AppState while gtk_dialog_run spins its
        // nested event loop: heartbeat timer callbacks remain live underneath.
        let current = (&*app).config.clone();
        let autostart = crate::autostart::is_enabled();
        let projects = projects::view(&(*app).core.conn).is_ok_and(|view| view.enabled);
        let update = settings::show(&current, autostart, projects);
        if let Some(update) = update.filter(|_| !(*app).shut_down) {
            (&mut *app).apply_settings(update, autostart, projects);
        }
    }));
}
callback!(on_autostart, |app: &mut AppState| {
    app.toggle_autostart();
    Vec::new()
});

/// Start a program without waiting for it here. The thread reaps it.
fn spawn_detached(command: &mut Command) {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = child {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

fn open_url(url: &str) {
    spawn_detached(Command::new("xdg-open").arg(url));
}

fn notify(body: &str) {
    let mut command = Command::new("notify-send");
    command.arg("--app-name=clocked");
    if let Some(icon) = notification_icon() {
        // Omarchy's Quickshell notification renderer does not reliably resolve
        // custom icon-theme names and shows its magenta missing-image texture.
        // An absolute filename is unambiguous on every notification server.
        command.arg("--icon").arg(icon);
    }
    spawn_detached(command.args(["clocked", body]));
}

fn notification_icon() -> Option<PathBuf> {
    let icon = crate::paths::data_dir()?
        .parent()?
        .join("icons/hicolor/256x256/apps/clocked.png");
    icon.is_file().then_some(icon)
}

fn session_locked() -> Option<bool> {
    static NO_OMARCHY_HELPER: AtomicBool = AtomicBool::new(false);

    // Omarchy's helper understands its ext-session-lock implementation and is
    // the most accurate source on this machine.
    if !NO_OMARCHY_HELPER.load(Ordering::Relaxed) {
        match Command::new("omarchy-hyprland-session-locked")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
        {
            Ok(status) => match status.code() {
                Some(0) => return Some(true),
                Some(1) => return Some(false),
                _ => {}
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                NO_OMARCHY_HELPER.store(true, Ordering::Relaxed);
            }
            Err(_) => {}
        }
    }

    // Standard desktop fallback. GNOME/KDE and many lockers update logind's
    // LockedHint for the active graphical session.
    let id = std::env::var("XDG_SESSION_ID").ok()?;
    let output = Command::new("loginctl")
        .args(["show-session", &id, "--property=LockedHint", "--value"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    match String::from_utf8_lossy(&output.stdout).trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

unsafe extern "C" {
    fn clock_gettime(clock_id: i32, time: *mut Timespec) -> i32;
    fn flock(fd: i32, operation: i32) -> i32;
}

fn clock_seconds(id: i32) -> f64 {
    let mut ts = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if unsafe { clock_gettime(id, &mut ts) } == 0 {
        ts.tv_sec as f64 + ts.tv_nsec as f64 / 1_000_000_000.0
    } else {
        0.0
    }
}

struct SleepClock {
    boot: f64,
    monotonic: f64,
}

impl SleepClock {
    fn new() -> Self {
        Self {
            boot: clock_seconds(7),      // CLOCK_BOOTTIME: includes suspend
            monotonic: clock_seconds(1), // CLOCK_MONOTONIC: excludes suspend
        }
    }

    fn suspend_duration(&mut self) -> Option<Duration> {
        let boot = clock_seconds(7);
        let monotonic = clock_seconds(1);
        let slept = (boot - self.boot) - (monotonic - self.monotonic);
        self.boot = boot;
        self.monotonic = monotonic;
        (slept > 1.5).then(|| Duration::from_secs_f64(slept))
    }
}

struct InstanceLock {
    _file: File,
}

impl InstanceLock {
    fn acquire() -> std::io::Result<Option<Self>> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let name = if crate::paths::isolated() {
            "clocked-debug.lock"
        } else {
            "clocked.lock"
        };
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(runtime.join(name))?;
        const LOCK_EX: i32 = 2;
        const LOCK_NB: i32 = 4;
        if unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) } == 0 {
            Ok(Some(Self { _file: file }))
        } else {
            Ok(None)
        }
    }
}

fn installed_icon_root() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("icons/hicolor"))
}

fn tray_icon_theme_path() -> Option<String> {
    let installed = installed_icon_root()?.join("scalable/apps");
    if installed.join("clocked-symbolic.svg").exists() {
        return Some(installed.to_string_lossy().into_owned());
    }
    // Development/smoke-test fallback.
    Some(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("packaging/linux/clocked.png")
            .parent()?
            .to_string_lossy()
            .into_owned(),
    )
}

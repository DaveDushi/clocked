//! AppKit run loop for macOS: status-bar item, sleep/wake + lock/unlock
//! observers, and the heartbeat/sync/update timers, all driving the shared
//! [`super::AppState`] (whose clock decisions come from [`crate::engine`]).
//!
//! Threading model — the tricky part — is kept simple by touching AppKit only on
//! the main thread. The single `AppState` lives in a main-thread-local cell; the
//! only background work is sync, guarded by a `Send` `AtomicBool` the worker
//! clears itself. Only the latest status message waits for the main thread.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::AppState;
use crate::config::Config;
use crate::events::{self, Action};

// All AppKit callbacks (timers, observers, menu actions, prompts) fire on the
// main thread, so the single AppState lives in a main-thread-local cell rather
// than behind a lock.
thread_local! {
    static STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

pub(super) fn with_state<R>(f: impl FnOnce(&mut AppState) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

// ---- Helpers called from AppState (parent module) --------------------------

static NOTICE: Mutex<Option<(String, String)>> = Mutex::new(None);
static TEAM_CHANGED: AtomicBool = AtomicBool::new(false);

pub(super) fn team_changed() {
    TEAM_CHANGED.store(true, Ordering::Release);
}

pub(super) fn notify(title: &str, body: &str) {
    if let Ok(mut notice) = NOTICE.lock() {
        *notice = Some((title.into(), body.into()));
    }
}

fn applescript_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

pub(super) fn show_projects(view: &crate::projects::View) {
    imp::show_projects(view);
}

type SignInResult = Result<crate::signin::SignedIn, String>;

/// Outcome of the latest browser sign-in, waiting for a timer on the main
/// thread that owns `AppState`.
static SIGN_IN_RESULT: Mutex<Option<SignInResult>> = Mutex::new(None);

/// Called on the sign-in thread.
pub(super) fn sign_in_done(result: SignInResult) {
    if let Ok(mut slot) = SIGN_IN_RESULT.lock() {
        *slot = Some(result);
    }
}

fn take_sign_in_result() {
    let result = SIGN_IN_RESULT.lock().ok().and_then(|mut slot| slot.take());
    let signed_in = result.and_then(|result| with_state(|app| app.sign_in_finished(result)));
    super::settings::refresh_account(signed_in);
}

/// Run a sync on a worker thread; it clears the overlap guard when done.
/// When `manual` is true (tray **Sync now**), surface a notification even if
/// nothing was pending — otherwise the menu item looks like a no-op.
pub(super) fn spawn_sync(config: Config, flag: Arc<AtomicBool>, manual: bool) {
    // Clears the overlap guard on drop — including if `run_blocking` panics — so a
    // single panic in the sync path can't strand the guard and silently disable
    // every future background sync until the app restarts.
    struct ClearOnDrop(Arc<AtomicBool>);
    impl Drop for ClearOnDrop {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }

    std::thread::spawn(move || {
        let _guard = ClearOnDrop(flag);
        let result = match crate::sync::run_blocking(&config, Duration::from_secs(30), manual) {
            Ok(n) => {
                if n > 0 {
                    crate::logln!("synced {n} item(s)");
                } else if manual {
                    crate::logln!("sync complete (nothing pending)");
                }
                crate::sync::SyncResult {
                    manual,
                    ok: true,
                    items: n,
                    error: None,
                }
            }
            Err(e) => {
                crate::logln!("sync error: {e}");
                crate::sync::SyncResult {
                    manual,
                    ok: false,
                    items: 0,
                    error: Some(e.to_string()),
                }
            }
        };
        if result.manual {
            notify("clocked", &result.notify_body());
        }
    });
}

/// Entry point: acquire the single-instance lock, seed state, run the loop.
pub(super) fn run() -> Result<(), Box<dyn std::error::Error>> {
    if let Some(_lock) = acquire_single_instance_lock() {
        // `_lock` is held for the whole call — `imp::run_app()` blocks in
        // `NSApplication.run()` until the app terminates.
        STATE.with(|s| *s.borrow_mut() = Some(AppState::new()));
        imp::run_app();
        Ok(())
    } else {
        crate::logln!("another instance is already running; exiting");
        Ok(())
    }
}

/// One-time startup: crash recovery, first heartbeat, initial open, first sync.
/// Called from `imp::run_app` after the status item/observers exist (so a
/// deferred after-hours prompt has a controller to target).
fn startup() {
    with_state(|app| app.on_startup());
}

// ---- Single-instance lock (portable) ---------------------------------------

/// Hold an exclusive advisory lock for the lifetime of the returned guard.
/// Mirrors the Windows named mutex; released automatically on process exit.
fn acquire_single_instance_lock() -> Option<InstanceLock> {
    let path = crate::paths::data_dir()?.join("clocked.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        extern "C" {
            fn flock(fd: i32, op: i32) -> i32;
        }
        const LOCK_EX: i32 = 2;
        const LOCK_NB: i32 = 4;
        // Fails immediately if another instance already holds the lock.
        if unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) } != 0 {
            return None;
        }
    }
    Some(InstanceLock { _file: file })
}

/// Releases the lock (closes the fd) on drop.
struct InstanceLock {
    _file: std::fs::File,
}

// ---- Bridge: run-loop callbacks → AppState ---------------------------------

/// Route an observed notification name to the state machine.
fn handle_notification(name: &str) {
    let action = events::map_notification(name);
    with_state(|app| match action {
        Action::ClockIn(r) => app.open_cmd(r),
        Action::Close(r) => app.close_cmd(r),
        Action::Ignore => {}
    });
}

fn tick_heartbeat() {
    with_state(|app| app.heartbeat_tick());
}
fn tick_policy() {
    with_state(|app| app.policy_tick());
}
fn tick_sync() {
    with_state(|app| app.start_sync(false));
}
fn tick_update() {
    with_state(|app| app.check_for_updates());
}
fn menu_toggle_pause() {
    with_state(|app| app.toggle_pause_cmd());
}
fn menu_sync_now() {
    with_state(|app| app.sync_now());
}
fn menu_open_timesheet() {
    with_state(|app| app.open_timesheet(false));
}
fn menu_quit() {
    with_state(|app| app.quit());
    imp::terminate_app();
}
fn menu_set_token() {
    if let Some(token) = imp::prompt_text("Paste your clocked sync token:") {
        let token = token.trim().to_string();
        if !token.is_empty() {
            with_state(|app| app.set_sync_token(token));
        }
    }
}
fn menu_toggle_start_at_login(enable: bool) -> bool {
    with_state(|app| app.set_start_at_login(enable)).unwrap_or(false)
}
fn start_at_login_state() -> bool {
    with_state(|app| app.start_at_login_enabled()).unwrap_or(false)
}

// ---- objc2 / AppKit implementation -----------------------------------------

pub(super) mod imp {
    use crate::edge::RailAction;
    use crate::icon::{render_icon_bgra, TrayState};
    use crate::macos::panel::Edge;
    use std::cell::{Cell, RefCell};
    use std::time::Instant;

    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, ProtocolObject};
    use objc2::{define_class, msg_send, sel, AnyThread, MainThreadOnly};
    use objc2_app_kit::{
        NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSBitmapImageRep,
        NSDeviceRGBColorSpace, NSEvent, NSImage, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar,
        NSStatusItem, NSWorkspace,
    };
    use objc2_foundation::{
        MainThreadMarker, NSDistributedNotificationCenter, NSNotification, NSObjectProtocol,
        NSRunLoop, NSRunLoopCommonModes, NSSize, NSString, NSTimer,
    };

    use crate::events::{DID_WAKE, SCREEN_LOCKED, SCREEN_UNLOCKED, WILL_SLEEP};

    // NSVariableStatusItemLength — a self-sizing status item.
    const VARIABLE_STATUS_ITEM_LENGTH: f64 = -1.0;
    // Long-lived objects kept alive for the process lifetime. The status item
    // vanishes if dropped; NSNotificationCenter does not retain observers, so the
    // controller must outlive registration too.
    thread_local! {
        static CONTROLLER: RefCell<Option<Retained<Controller>>> = const { RefCell::new(None) };
        static STATUS_ITEM: RefCell<Option<Retained<NSStatusItem>>> = const { RefCell::new(None) };
        /// "Working on", whose submenu `show_projects` replaces.
        static PROJECTS_ITEM: RefCell<Option<Retained<NSMenuItem>>> = const { RefCell::new(None) };
        static EDGE: RefCell<Option<Edge>> = const { RefCell::new(None) };
        static RAIL_MENU: RefCell<Option<Retained<NSMenuItem>>> = const { RefCell::new(None) };
        static ENABLE: RefCell<Option<Retained<NSMenuItem>>> = const { RefCell::new(None) };
    }

    define_class!(
        // The status-item target/observer/timer receiver. Forwards each selector
        // to the portable bridge fns in the parent module.
        #[unsafe(super(objc2_foundation::NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "ClockedController"]
        struct Controller;

        unsafe impl NSObjectProtocol for Controller {}

        unsafe impl NSMenuDelegate for Controller {
            #[unsafe(method(menuNeedsUpdate:))]
            fn needs_update(&self, _: &NSMenu) {
                settings_menu();
            }
        }
        impl Controller {
            #[unsafe(method(heartbeat:))]
            fn heartbeat(&self, _t: Option<&NSTimer>) {
                super::tick_heartbeat();
            }
            #[unsafe(method(policyTick:))]
            fn policy_tick(&self, _t: Option<&NSTimer>) {
                super::tick_policy();
            }
            #[unsafe(method(syncTick:))]
            fn sync_tick(&self, _t: Option<&NSTimer>) {
                super::tick_sync();
            }
            #[unsafe(method(updateTick:))]
            fn update_tick(&self, _t: Option<&NSTimer>) {
                super::tick_update();
            }
            #[unsafe(method(menuPause:))]
            fn menu_pause(&self, _s: Option<&AnyObject>) {
                super::menu_toggle_pause();
            }
            #[unsafe(method(menuSyncNow:))]
            fn menu_sync_now(&self, _s: Option<&AnyObject>) {
                super::menu_sync_now();
            }
            #[unsafe(method(menuTimesheet:))]
            fn menu_timesheet(&self, _s: Option<&AnyObject>) {
                super::menu_open_timesheet();
            }
            #[unsafe(method(menuWork:))]
            fn menu_work(&self, _s: Option<&AnyObject>) {
                super::with_state(|app| app.open_timesheet(true));
            }
            #[unsafe(method(menuProject:))]
            fn menu_project(&self, sender: Option<&AnyObject>) {
                // The item carries the project's id, or nothing for "No project".
                let id: Option<Retained<AnyObject>> =
                    sender.and_then(|item| unsafe { msg_send![item, representedObject] });
                let id = id.and_then(|id| id.downcast::<NSString>().ok());
                super::with_state(|app| app.rail_action(RailAction::Switch(id.map(|id| id.to_string()))));
            }
            #[unsafe(method(menuQuit:))]
            fn menu_quit(&self, _s: Option<&AnyObject>) {
                super::menu_quit();
            }
            #[unsafe(method(menuSettings:))]
            fn menu_settings(&self, _s: Option<&AnyObject>) {
                crate::macos::settings::open();
            }
            #[unsafe(method(menuSignIn:))]
            fn menu_sign_in(&self, _s: Option<&AnyObject>) {
                super::with_state(|app| app.sign_in());
            }
            #[unsafe(method(signInTick:))]
            fn sign_in_tick(&self, _t: Option<&NSTimer>) {
                super::take_sign_in_result();
            }
            #[unsafe(method(menuSetToken:))]
            fn menu_set_token(&self, _s: Option<&AnyObject>) {
                super::menu_set_token();
            }
            #[unsafe(method(menuStartAtLogin:))]
            fn menu_start_at_login(&self, sender: Option<&AnyObject>) {
                let now_on = super::start_at_login_state();
                let result = super::menu_toggle_start_at_login(!now_on);
                if let Some(item) = sender {
                    // Reflect the resulting state as a checkmark on the item.
                    let state: isize = if result { 1 } else { 0 };
                    unsafe {
                        let _: () = msg_send![item, setState: state];
                    }
                }
            }
            #[unsafe(method(edgeTick:))]
            fn edge_tick(&self, _: &NSTimer) {
                let popup = super::with_state(|app| {
                    if let Some((title, body)) = super::NOTICE.lock().ok().and_then(|mut n| n.take()) {
                        app.board.set_toast(&title, &body, Instant::now());
                    }
                    if super::TEAM_CHANGED.load(super::Ordering::Acquire)
                        && !app.syncing.load(super::Ordering::Acquire)
                    {
                        super::TEAM_CHANGED.store(false, super::Ordering::Release);
                        app.start_sync(false);
                    }
                    EDGE.with_borrow_mut(|slot| {
                        if let Some(edge) = slot {
                            edge.tick(app);
                        }
                    });
                    show_status(app);
                    app.menu.is_some()
                });
                if popup == Some(true) {
                    // Let the edge timer return before AppKit enters menu tracking.
                    unsafe {
                        let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                            0., self, sel!(openPopup:), None, false,
                        );
                        NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
                    }
                }
            }

            #[unsafe(method(openPopup:))]
            fn open_popup(&self, _: &NSTimer) {
                if let Some(action) = super::with_state(|app| app.menu.take()).flatten() {
                    popup_menu(action);
                }
            }

            #[unsafe(method(railSetting:))]
            fn setting(&self, item: &NSMenuItem) {
                super::with_state(|app| {
                    if let Err(e) = app.setting(item.tag()) {
                        crate::logln!("side rail settings: {e}");
                    }
                });
                settings_menu();
            }
            #[unsafe(method(team:))]
            fn team(&self, item: &NSMenuItem) {
                let Some(pair) = item
                    .representedObject()
                    .and_then(|v| v.downcast::<NSString>().ok())
                else {
                    return;
                };
                if let Some((expected, to)) = pair.to_string().split_once('\n') {
                    super::with_state(|app| app.select_team(expected.into(), to.into()));
                }
            }
            #[unsafe(method(onWorkspaceNote:))]
            fn on_workspace_note(&self, note: &NSNotification) {
                let name = note.name();
                super::handle_notification(&name.to_string());
            }
            #[unsafe(method(onDistributedNote:))]
            fn on_distributed_note(&self, note: &NSNotification) {
                let name = note.name();
                super::handle_notification(&name.to_string());
            }
        }
    );

    impl Controller {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(());
            unsafe { msg_send![super(this), init] }
        }
    }

    /// Build the app, wire the status item / observers / timers, run the startup
    /// sequence, then enter `NSApplication.run()` (blocks until quit).
    pub fn run_app() {
        let mtm = MainThreadMarker::new().expect("clocked must start on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        // Accessory: menu-bar app, no Dock icon / main window (also set via
        // Info.plist LSUIElement).
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

        let controller = Controller::new(mtm);

        // The menu-bar icon (drawn by `show_status`) and its menu.
        let status_bar = NSStatusBar::systemStatusBar();
        let status_item = status_bar.statusItemWithLength(VARIABLE_STATUS_ITEM_LENGTH);
        let menu = build_menu(mtm, &controller);
        status_item.setMenu(Some(&menu));

        register_observers(&controller);
        schedule_timers(&controller);

        CONTROLLER.with(|c| *c.borrow_mut() = Some(controller));
        STATUS_ITEM.with(|s| *s.borrow_mut() = Some(status_item));

        super::startup();
        super::with_state(|app| show_status(app));
        let anchor = super::with_state(|app| app.anchor()).flatten();
        EDGE.set(Some(Edge::new(mtm, anchor)));
        settings_menu();

        app.run();
    }

    /// The Clocked icon at menu-bar size, sharp on both normal and Retina screens.
    pub(crate) fn clock_image<const POINTS: usize>(state: Option<TrayState>) -> Retained<NSImage> {
        let size = NSSize::new(POINTS as f64, POINTS as f64);
        let image = NSImage::initWithSize(NSImage::alloc(), size);
        for scale in [1, 2] {
            let side = POINTS * scale;
            let Some(rep) = (unsafe {
                NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                    NSBitmapImageRep::alloc(),
                    std::ptr::null_mut(),
                    side as isize,
                    side as isize,
                    8,
                    4,
                    true,
                    false,
                    NSDeviceRGBColorSpace,
                    side as isize * 4,
                    32,
                )
            }) else {
                continue;
            };
            let data = rep.bitmapData();
            if data.is_null() {
                continue;
            }
            let out = unsafe { std::slice::from_raw_parts_mut(data, side * side * 4) };
            let bgra = render_icon_bgra(side, state);
            for (to, from) in out
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(bgra.as_chunks::<4>().0)
            {
                // AppKit wants RGBA with the colour already multiplied by alpha.
                let mul = |c: u8| (u16::from(c) * u16::from(from[3]) / 255) as u8;
                to.copy_from_slice(&[mul(from[2]), mul(from[1]), mul(from[0]), from[3]]);
            }
            rep.setSize(size);
            image.addRepresentation(&rep);
        }
        image
    }

    /// Keep the menu-bar icon and its tooltip current.
    fn show_status(app: &super::AppState) {
        thread_local! {
            static SHOWN: Cell<Option<(TrayState, Instant)>> = const { Cell::new(None) };
        }
        let state = TrayState::of(&app.core);
        let shown = SHOWN.get();
        let changed = shown.is_none_or(|(old, _)| old != state);
        if !changed && shown.is_some_and(|(_, at)| at.elapsed().as_secs() < 30) {
            return;
        }
        SHOWN.set(Some((state, Instant::now())));
        let mtm = MainThreadMarker::new().expect("the menu bar is on the main thread");
        STATUS_ITEM.with_borrow(|item| {
            let Some(button) = item.as_ref().and_then(|item| item.button(mtm)) else {
                return;
            };
            if changed {
                button.setImage(Some(&clock_image::<18>(Some(state))));
            }
            let today =
                crate::db::today_total_secs(&app.core.conn, chrono::Utc::now()).unwrap_or(0);
            let tip = NSString::from_str(&state.tip(today));
            button.setToolTip(Some(&tip));
            button.setAccessibilityLabel(Some(&tip));
        });
    }

    pub fn terminate_app() {
        let mtm = MainThreadMarker::new().expect("terminate on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.terminate(None);
    }

    fn settings_menu() {
        let Some((prefs, theme, enabled)) = super::with_state(|a| {
            (
                a.board.rail.prefs,
                a.theme.clone(),
                a.board.rail.view.is_some(),
            )
        }) else {
            return;
        };
        let Some(ctrl) = CONTROLLER.with_borrow(Clone::clone) else {
            return;
        };
        let mtm = ctrl.mtm();
        let menu = NSMenu::new(mtm);
        let add = |parent: &NSMenu, label: &str, tag: isize, checked: bool| {
            let item = add_item(parent, mtm, &ctrl, label, sel!(railSetting:));
            item.setTag(tag);
            item.setState(checked as isize);
        };
        add(&menu, "Show side rail", 2, !prefs.hidden);
        add(&menu, "Show today’s time", 3, prefs.ring);
        for (title, options, base, index) in [
            (
                "Show project name",
                ["Always", "After switching", "Never"],
                4,
                prefs.name as usize,
            ),
            (
                "Colors",
                ["Match Mac", "Light", "Dark"],
                7,
                match theme.as_str() {
                    "light" => 1,
                    "dark" => 2,
                    _ => 0,
                },
            ),
        ] {
            let sub = NSMenu::new(mtm);
            for (i, label) in options.iter().enumerate() {
                add(&sub, label, base + i as isize, i == index);
            }
            let item = NSMenuItem::new(mtm);
            item.setTitle(&NSString::from_str(title));
            item.setSubmenu(Some(&sub));
            menu.addItem(&item);
        }
        RAIL_MENU.with_borrow(|item| {
            if let Some(item) = item {
                item.setHidden(!enabled);
                item.setSubmenu(Some(&menu));
            }
        });
        ENABLE.with_borrow(|item| {
            if let Some(item) = item {
                item.setHidden(enabled);
            }
        });
    }

    fn popup_menu(action: RailAction) {
        let Some(ctrl) = CONTROLLER.with_borrow(Clone::clone) else {
            return;
        };
        let mtm = ctrl.mtm();
        let menu = if action == RailAction::PickTeam {
            let Some(Ok((active, teams))) =
                super::with_state(|app| crate::projects::teams(&app.core.conn))
            else {
                return;
            };
            let menu = NSMenu::new(mtm);
            for (id, name) in teams {
                let item = add_item(&menu, mtm, &ctrl, &name, sel!(team:));
                item.setState((active == id) as isize);
                let pair = NSString::from_str(&format!("{active}\n{id}"));
                unsafe {
                    item.setRepresentedObject(Some(&pair));
                }
            }
            menu
        } else {
            settings_menu();
            let Some(menu) = RAIL_MENU.with_borrow(|v| v.as_ref()?.submenu()) else {
                return;
            };
            menu
        };
        menu.popUpMenuPositioningItem_atLocation_inView(None, NSEvent::mouseLocation(), None);
    }

    fn build_menu(mtm: MainThreadMarker, controller: &Retained<Controller>) -> Retained<NSMenu> {
        let menu = NSMenu::new(mtm);
        add_item(
            &menu,
            mtm,
            controller,
            "Pause / Resume tracking",
            sel!(menuPause:),
        );
        add_item(
            &menu,
            mtm,
            controller,
            "Open timesheet",
            sel!(menuTimesheet:),
        );
        menu.setDelegate(Some(ProtocolObject::from_ref(&**controller)));
        let enable = add_item(
            &menu,
            mtm,
            controller,
            "Enable projects",
            sel!(railSetting:),
        );
        enable.setTag(1);
        ENABLE.set(Some(enable));
        let side = NSMenuItem::new(mtm);
        side.setTitle(&NSString::from_str("Side rail"));
        menu.addItem(&side);
        RAIL_MENU.set(Some(side));
        let projects = NSMenuItem::new(mtm);
        projects.setTitle(&NSString::from_str("Working on"));
        projects.setHidden(true);
        menu.addItem(&projects);
        PROJECTS_ITEM.with(|slot| *slot.borrow_mut() = Some(projects));
        add_item(&menu, mtm, controller, "Working for...", sel!(menuWork:));
        add_item(&menu, mtm, controller, "Sync now", sel!(menuSyncNow:));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add_item(&menu, mtm, controller, "Settings…", sel!(menuSettings:))
            .setKeyEquivalent(&NSString::from_str(","));
        add_item(&menu, mtm, controller, "Sign in…", sel!(menuSignIn:));
        add_item(
            &menu,
            mtm,
            controller,
            "Use a sync token instead…",
            sel!(menuSetToken:),
        );
        let login = add_item(
            &menu,
            mtm,
            controller,
            "Start at login",
            sel!(menuStartAtLogin:),
        );
        // Reflect the current launch-at-login state as a checkmark.
        let state: isize = if super::start_at_login_state() { 1 } else { 0 };
        unsafe {
            let _: () = msg_send![&*login, setState: state];
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add_item(&menu, mtm, controller, "Quit clocked", sel!(menuQuit:));
        menu
    }

    /// List the projects under "Working on", which is hidden while not in use.
    pub fn show_projects(view: &crate::projects::View) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let item = PROJECTS_ITEM.with(|slot| slot.borrow().clone());
        let controller = CONTROLLER.with(|slot| slot.borrow().clone());
        let (Some(item), Some(controller)) = (item, controller) else {
            return;
        };
        let menu = NSMenu::new(mtm);
        let add = |title: &str, id: Option<&str>, on: bool| {
            let entry = add_item(&menu, mtm, &controller, title, sel!(menuProject:));
            let id = id.map(NSString::from_str);
            unsafe {
                let _: () = msg_send![&*entry, setRepresentedObject: id.as_deref()];
                let _: () = msg_send![&*entry, setState: on as isize];
            }
        };
        let active = view.active.as_ref().map(|p| p.id.as_str());
        for project in &view.projects {
            add(
                &project.name,
                Some(&project.id),
                active == Some(&project.id),
            );
        }
        if !view.projects.is_empty() {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
        }
        add("No project", None, active.is_none());
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add_item(
            &menu,
            mtm,
            &controller,
            "Manage projects…",
            sel!(menuTimesheet:),
        );
        item.setSubmenu(Some(&menu));
        item.setHidden(!view.in_use());
    }

    fn add_item(
        menu: &NSMenu,
        mtm: MainThreadMarker,
        controller: &Retained<Controller>,
        title: &str,
        action: objc2::runtime::Sel,
    ) -> Retained<NSMenuItem> {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(""),
            )
        };
        let target: &AnyObject = controller;
        unsafe { item.setTarget(Some(target)) };
        menu.addItem(&item);
        item
    }

    fn register_observers(controller: &Retained<Controller>) {
        let target: &AnyObject = controller;
        // Sleep/wake arrive on NSWorkspace's own notification center.
        let ws = NSWorkspace::sharedWorkspace();
        let wc = ws.notificationCenter();
        for name in [WILL_SLEEP, DID_WAKE] {
            unsafe {
                wc.addObserver_selector_name_object(
                    target,
                    sel!(onWorkspaceNote:),
                    Some(&NSString::from_str(name)),
                    None,
                );
            }
        }
        // Lock/unlock arrive as distributed notifications.
        let dc = NSDistributedNotificationCenter::defaultCenter();
        for name in [SCREEN_LOCKED, SCREEN_UNLOCKED] {
            unsafe {
                dc.addObserver_selector_name_object(
                    target,
                    sel!(onDistributedNote:),
                    Some(&NSString::from_str(name)),
                    None,
                );
            }
        }
    }

    fn schedule_timers(controller: &Retained<Controller>) {
        let target: &AnyObject = controller;
        let timers = [
            (0.5, sel!(edgeTick:)),
            (60.0, sel!(heartbeat:)),
            (5.0, sel!(policyTick:)),
            (crate::sync::SYNC_INTERVAL.as_secs_f64(), sel!(syncTick:)),
            (21600.0, sel!(updateTick:)),
            // AppState lives on this thread, so it picks up finished sign-ins here.
            (1.0, sel!(signInTick:)),
        ];
        let run_loop = NSRunLoop::currentRunLoop();
        for (seconds, action) in timers {
            // Keep tracking policy running while a menu is open.
            unsafe {
                let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                    seconds, target, action, None, true,
                );
                run_loop.addTimer_forMode(&timer, NSRunLoopCommonModes);
                if action == sel!(edgeTick:) {
                    crate::macos::panel::set_timer(timer);
                }
            }
        }
    }

    /// Prompt for a single line of text via `osascript`; `None` on cancel/empty.
    /// Avoids wiring an NSTextField accessory view for a one-off token entry.
    pub fn prompt_text(prompt: &str) -> Option<String> {
        let script = format!(
            "display dialog \"{}\" default answer \"\" buttons {{\"Cancel\", \"Save\"}} default button \"Save\"",
            super::applescript_escape(prompt),
        );
        let out = std::process::Command::new("osascript")
            .arg("-e")
            .arg(script)
            .output()
            .ok()?;
        if !out.status.success() {
            return None; // Cancel → non-zero exit
        }
        // osascript prints e.g. "button returned:Save, text returned:TOKEN".
        // text returned is the trailing field, so take everything after it.
        let s = String::from_utf8_lossy(&out.stdout);
        let s = s.trim();
        let marker = "text returned:";
        s.find(marker).map(|i| s[i + marker.len()..].to_string())
    }
}

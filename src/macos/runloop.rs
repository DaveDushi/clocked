//! AppKit run loop for macOS: status-bar item, sleep/wake + lock/unlock
//! observers, and the heartbeat/sync/update timers, all driving the shared
//! [`super::AppState`] (whose clock decisions come from [`crate::engine`]).

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use super::AppState;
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

pub(super) use imp::{clock_image, show_menu, show_team_menu};

type SignInResult = Result<crate::signin::SignedIn, String>;

/// Outcome of the latest browser sign-in, on its way to the main thread, which
/// owns `AppState`.
static SIGN_IN_RESULT: Mutex<Option<SignInResult>> = Mutex::new(None);

/// Called on the sign-in thread.
pub(super) fn sign_in_done(result: SignInResult) {
    if let Ok(mut slot) = SIGN_IN_RESULT.lock() {
        *slot = Some(result);
    }
    dispatch2::DispatchQueue::main().exec_async(take_sign_in_result);
}

fn take_sign_in_result() {
    let result = SIGN_IN_RESULT.lock().ok().and_then(|mut slot| slot.take());
    let signed_in = result.and_then(|result| with_state(|app| app.sign_in_finished(result)));
    super::settings::refresh_account(signed_in);
    super::panel::wake(0.);
}

pub(super) fn live_hint() {
    dispatch2::DispatchQueue::main().exec_async(|| {
        with_state(|app| app.start_sync(false));
    });
}

pub(super) fn sync_done(result: crate::sync::SyncResult) {
    dispatch2::DispatchQueue::main().exec_async(move || {
        with_state(|app| {
            if result.manual {
                notify("clocked", &result.notify_body());
            }
            if app.sync.finish() {
                app.start_sync(false);
            }
            app.refresh_projects();
            super::popup::refresh(app);
            super::panel::wake(0.);
        });
    });
}

/// Entry point: acquire the single-instance lock, seed state, run the loop.
pub(super) fn run() -> Result<(), Box<dyn std::error::Error>> {
    let lock = acquire_single_instance_lock()
        .map_err(|e| format!("could not take the single-instance lock: {e}"))?;
    if let Some(_lock) = lock {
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

/// Hold an exclusive advisory lock for the lifetime of the returned guard, or
/// return `None` while another instance holds it. Mirrors the Windows named
/// mutex; released automatically on process exit.
fn acquire_single_instance_lock() -> std::io::Result<Option<InstanceLock>> {
    let path = crate::paths::data_dir()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no data dir"))?
        .join("clocked.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)?;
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
            let error = std::io::Error::last_os_error();
            return if error.kind() == std::io::ErrorKind::WouldBlock {
                Ok(None)
            } else {
                Err(error)
            };
        }
    }
    Ok(Some(InstanceLock { _file: file }))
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
    // The server can refuse the sign-in while Settings is open.
    super::settings::refresh_account(None);
}
fn tick_sync() {
    crate::sync::periodic_refresh();
    with_state(|app| {
        if app.core.periodic_sync_due() {
            app.start_sync(false);
        }
    });
}
fn tick_update() {
    with_state(|app| app.check_for_updates());
}
fn menu_toggle_pause(tag: isize) {
    with_state(|app| {
        app.toggle_shown_cmd((tag != 0).then_some(tag == 1));
    });
}
fn menu_sync_now() {
    with_state(|app| app.sync_now());
}
fn menu_open_timesheet() {
    with_state(|app| app.open_timesheet());
}
fn menu_quit() {
    with_state(|app| app.quit());
    // Removing our own job can terminate us, so clock out and sync first.
    crate::autostart::remove_stale_job();
    imp::terminate_app();
}

// ---- objc2 / AppKit implementation -----------------------------------------

mod imp {
    use crate::desktop::{COUNTDOWN_INTERVAL, POLICY_INTERVAL};
    use crate::edge::RailAction;
    use crate::icon::{render_icon_bgra, TrayState};
    use crate::macos::{panel::Edge, popup, settings};
    use std::cell::{Cell, RefCell};
    use std::time::Instant;

    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{define_class, msg_send, sel, AnyThread, MainThreadOnly};
    use objc2_app_kit::{
        NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSBitmapImageRep,
        NSDeviceRGBColorSpace, NSEvent, NSEventMask, NSImage, NSMenu, NSMenuItem, NSStatusBar,
        NSStatusBarButton, NSStatusItem, NSWorkspace,
    };
    use objc2_foundation::{
        MainThreadMarker, NSDate, NSDistributedNotificationCenter, NSNotification,
        NSObjectProtocol, NSRunLoop, NSRunLoopCommonModes, NSSize, NSString, NSTimer,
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
        static EDGE: RefCell<Option<Edge>> = const { RefCell::new(None) };
    }

    define_class!(
        // The status-item target/observer/timer receiver. Forwards each selector
        // to the portable bridge fns in the parent module.
        #[unsafe(super(objc2_foundation::NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "ClockedController"]
        struct Controller;

        unsafe impl NSObjectProtocol for Controller {}

        impl Controller {
            #[unsafe(method(heartbeat:))]
            fn heartbeat(&self, _t: Option<&NSTimer>) {
                super::tick_heartbeat();
            }
            #[unsafe(method(policyTick:))]
            fn policy_tick(&self, timer: Option<&NSTimer>) {
                super::tick_policy();
                let next = super::with_state(|app| app.core.policy_interval());
                // The timer goes back to its own interval once this stops.
                if let (Some(COUNTDOWN_INTERVAL), Some(timer)) = (next, timer) {
                    timer.setFireDate(&NSDate::dateWithTimeIntervalSinceNow(
                        COUNTDOWN_INTERVAL.as_secs_f64(),
                    ));
                }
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
            fn menu_pause(&self, item: &NSMenuItem) {
                super::menu_toggle_pause(item.tag());
            }
            #[unsafe(method(menuSyncNow:))]
            fn menu_sync_now(&self, _s: Option<&AnyObject>) {
                super::menu_sync_now();
            }
            #[unsafe(method(menuTimesheet:))]
            fn menu_timesheet(&self, _s: Option<&AnyObject>) {
                super::menu_open_timesheet();
            }
            #[unsafe(method(menuSettings:))]
            fn open_settings(&self, _: Option<&AnyObject>) {
                settings::open();
            }
            #[unsafe(method(statusClick:))]
            fn status_click(&self, button: &NSStatusBarButton) {
                let event = NSApplication::sharedApplication(self.mtm()).currentEvent();
                if event.as_deref().is_some_and(popup::is_menu_click) {
                    popup::hide();
                    show_menu(Some(button));
                } else {
                    popup::toggle(button);
                }
            }
            #[unsafe(method(appChanged:))]
            fn app_changed(&self, _: &NSNotification) {
                popup::hide();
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
            #[unsafe(method(appWillTerminate:))]
            fn app_will_terminate(&self, _: &NSNotification) {
                super::STATE.with(|state| {
                    if let Ok(mut state) = state.try_borrow_mut() {
                        if let Some(app) = state.as_mut() {
                            app.quit();
                        }
                    }
                });
            }
            #[unsafe(method(menuSignIn:))]
            fn menu_sign_in(&self, _s: Option<&AnyObject>) {
                super::with_state(|app| app.sign_in());
            }
            #[unsafe(method(edgeTick:))]
            fn edge_tick(&self, _: &NSTimer) {
                let popup = super::with_state(|app| {
                    if let Some((title, body)) = super::NOTICE.lock().ok().and_then(|mut n| n.take()) {
                        app.board.set_toast(&title, &body, Instant::now());
                    }
                    if super::TEAM_CHANGED.load(super::Ordering::Acquire)
                        && !app.sync.running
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
                    popup::tick(app);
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
            fn rail_setting(&self, _: &NSMenuItem) {
                super::with_state(|app| {
                    if let Err(e) = app.toggle_rail_hidden() {
                        crate::logln!("side rail settings: {e}");
                    }
                });
            }
            #[unsafe(method(team:))]
            fn team(&self, item: &NSMenuItem) {
                let id = item
                    .representedObject()
                    .and_then(|v| v.downcast::<NSString>().ok());
                if let Some(id) = id.filter(|_| item.state() == 0) {
                    super::with_state(|app| app.select_team(id.to_string()));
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
        if let Some(button) = status_item.button(mtm) {
            unsafe {
                button.setTarget(Some(&controller));
                button.setAction(Some(sel!(statusClick:)));
            }
            button.sendActionOn(NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown);
        }

        register_observers(&controller);
        schedule_timers(&controller);

        CONTROLLER.with(|c| *c.borrow_mut() = Some(controller));
        STATUS_ITEM.with(|s| *s.borrow_mut() = Some(status_item));

        super::startup();
        super::with_state(|app| show_status(app));
        let anchor = super::with_state(|app| app.anchor()).flatten();
        EDGE.set(Some(Edge::new(mtm, anchor)));
        app.run();
    }

    /// The Clocked icon as an image that is sharp on both normal and Retina screens.
    pub(crate) fn clock_image(points: usize, state: Option<TrayState>) -> Retained<NSImage> {
        let size = NSSize::new(points as f64, points as f64);
        let image = NSImage::initWithSize(NSImage::alloc(), size);
        for scale in [1, 2] {
            let side = points * scale;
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
        // Runs on every frame and mouse move, so it reads what `apply_effects` last
        // saw instead of the database.
        let rail = &app.board.rail;
        let state = TrayState::from_flags(rail.manual, rail.paused, rail.tracking);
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
                button.setImage(Some(&clock_image(18, Some(state))));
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

    fn popup_menu(action: RailAction) {
        if action == RailAction::PickTeam {
            show_team_menu(NSEvent::mouseLocation());
        } else {
            show_menu(None);
        }
    }

    pub(crate) fn show_team_menu(at: objc2_foundation::NSPoint) {
        let Some(controller) = CONTROLLER.with_borrow(Clone::clone) else {
            return;
        };
        if let Some(menu) = super::with_state(|app| team_menu(&controller, app)).flatten() {
            menu.popUpMenuPositioningItem_atLocation_inView(None, at, None);
        }
    }

    /// Who hours can go to, or `None` when there is no choice.
    fn team_menu(controller: &Controller, app: &super::AppState) -> Option<Retained<NSMenu>> {
        if !app.core.config.is_configured() {
            return None;
        }
        let (active, teams) = crate::projects::teams(&app.core.conn).ok()?;
        if teams.is_empty() {
            return None;
        }
        let mtm = controller.mtm();
        let menu = NSMenu::new(mtm);
        for (id, name) in teams {
            let item = add_item(&menu, mtm, controller, &name, sel!(team:));
            item.setState((active == id) as isize);
            unsafe {
                item.setRepresentedObject(Some(&NSString::from_str(&id)));
            }
        }
        Some(menu)
    }

    pub(crate) fn show_menu(button: Option<&NSStatusBarButton>) {
        let Some(controller) = CONTROLLER.with_borrow(Clone::clone) else {
            return;
        };
        let Some(menu) = super::with_state(|app| build_menu(&controller, app)) else {
            return;
        };
        let at = button
            .and_then(popup::anchor)
            .map_or_else(NSEvent::mouseLocation, |(r, _)| {
                objc2_foundation::NSPoint::new(r.min().x, r.min().y)
            });
        if let Some(b) = button {
            b.highlight(true);
        }
        menu.popUpMenuPositioningItem_atLocation_inView(None, at, None);
        if let Some(b) = button {
            b.highlight(false);
        }
    }

    fn build_menu(controller: &Controller, app: &super::AppState) -> Retained<NSMenu> {
        let mtm = controller.mtm();
        let menu = NSMenu::new(mtm);
        let add = |label, sel| add_item(&menu, mtm, controller, label, sel);
        let signed_in = crate::live::signed_in(&app.core.config);
        if !signed_in {
            add("Sign in…", sel!(menuSignIn:));
        }
        let (label, tag) = match (app.core.is_manual(), app.core.is_clocked_in()) {
            (true, true) => ("Clock out", 1),
            (true, false) => ("Clock in", -1),
            (false, true) => ("Pause", 0),
            (false, false) => ("Resume", 0),
        };
        add(label, sel!(menuPause:)).setTag(tag);
        if !app.core.config.effective_worker_url().trim().is_empty() {
            add("Open timesheet", sel!(menuTimesheet:));
        }
        add("Settings…", sel!(menuSettings:)).setKeyEquivalent(&NSString::from_str(","));
        if signed_in {
            if let Some(teams) = team_menu(controller, app) {
                let item = NSMenuItem::new(mtm);
                item.setTitle(&NSString::from_str("Working for"));
                item.setSubmenu(Some(&teams));
                menu.addItem(&item);
            }
            add("Sync now", sel!(menuSyncNow:));
        }
        if let Some(view) = &app.board.rail.view {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            let projects = NSMenuItem::new(mtm);
            projects.setTitle(&NSString::from_str("Working on"));
            projects.setSubmenu(Some(&project_menu(controller, view)));
            menu.addItem(&projects);
            let rail = add("Side rail", sel!(railSetting:));
            rail.setState((!app.board.rail.prefs.hidden) as isize);
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add("Quit clocked", sel!(menuQuit:));
        menu
    }

    fn project_menu(controller: &Controller, view: &crate::projects::View) -> Retained<NSMenu> {
        let mtm = controller.mtm();
        let menu = NSMenu::new(mtm);
        let add = |title: &str, id: Option<&str>, on: bool| {
            let entry = add_item(&menu, mtm, controller, title, sel!(menuProject:));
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
            controller,
            "Manage projects…",
            sel!(menuTimesheet:),
        );
        menu
    }

    fn add_item(
        menu: &NSMenu,
        mtm: MainThreadMarker,
        controller: &Controller,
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
        let center = objc2_foundation::NSNotificationCenter::defaultCenter();
        unsafe {
            center.addObserver_selector_name_object(
                target,
                sel!(appWillTerminate:),
                Some(objc2_app_kit::NSApplicationWillTerminateNotification),
                None,
            );
        }
        // Sleep/wake arrive on NSWorkspace's own notification center.
        let ws = NSWorkspace::sharedWorkspace();
        let wc = ws.notificationCenter();
        unsafe {
            wc.addObserver_selector_name_object(
                target,
                sel!(appChanged:),
                Some(objc2_app_kit::NSWorkspaceDidActivateApplicationNotification),
                None,
            );
        }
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
        let policy = POLICY_INTERVAL.as_secs_f64();
        let sync = crate::sync::SYNC_INTERVAL.as_secs_f64();
        // The last number is how late a timer may fire, so that macOS can group
        // wakeups. `panel::wake` runs the edge timer at 60 Hz, so it stays exact.
        let timers = [
            (0.5, sel!(edgeTick:), 0.0),
            (60.0, sel!(heartbeat:), 6.0),
            (policy, sel!(policyTick:), 0.5),
            (sync, sel!(syncTick:), 6.0),
            (21600.0, sel!(updateTick:), 600.0),
        ];
        let run_loop = NSRunLoop::currentRunLoop();
        for (seconds, action, tolerance) in timers {
            // Keep tracking policy running while a menu is open.
            unsafe {
                let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                    seconds, target, action, None, true,
                );
                timer.setTolerance(tolerance);
                run_loop.addTimer_forMode(&timer, NSRunLoopCommonModes);
                if action == sel!(edgeTick:) {
                    crate::macos::panel::set_timer(timer);
                }
            }
        }
    }
}

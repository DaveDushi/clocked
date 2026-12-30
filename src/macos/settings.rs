use super::{
    drawing::{color, rect, text},
    runloop::{self, with_state},
    AppState,
};
use crate::{
    account, clock,
    config::{ClockIn, Config},
    edge::{RingStyle, ShowName},
    palette::{AMBER, INK},
    projects,
    settings_model::*,
    working_hours::{self, WorkingHours},
};
use objc2::{define_class, msg_send, rc::Retained, sel, DefinedClass, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSString};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};

static IDENTITY_READY: AtomicBool = AtomicBool::new(false);

mod controls;
use controls::Button;

thread_local! {
    static WINDOW: RefCell<Option<Retained<Window>>> = const {RefCell::new(None)};
}

struct Form {
    tab: Cell<Tab>,
    schedule: Cell<Schedule>,
    switches: Cell<Switches>,
    projects_before: bool,
    managed: Cell<bool>,
    times: [Retained<NSTextField>; 2],
    server: Retained<NSTextField>,
    token: Retained<NSSecureTextField>,
    identity: Retained<NSTextField>,
    connected: Cell<bool>,
    signing_in: Cell<bool>,
    error: Cell<&'static str>,
}

fn time_value(input: &str) -> Result<String, &'static str> {
    let value = input.trim().to_ascii_lowercase();
    if value.is_empty() || value == "off" {
        return Ok(String::new());
    }
    let invalid = "Enter a valid time.";
    let minutes = if let Some(base) = value
        .strip_suffix("am")
        .or_else(|| value.strip_suffix("pm"))
    {
        let m = parse_hhmm(base)
            .filter(|m| (1..=12).contains(&(m / 60)))
            .ok_or(invalid)?;
        m % 720 + if value.ends_with("pm") { 720 } else { 0 }
    } else {
        parse_hhmm(&value).ok_or(invalid)?
    };
    Ok(format_hhmm(minutes))
}

/// Put the clock-in choice in `cfg`, and the personal hours where they apply.
fn set_hours(
    cfg: &mut Config,
    switches: Switches,
    managed: bool,
    times: &[String; 2],
) -> Result<(), &'static str> {
    cfg.clock_in = switches.clock_in;
    // Hidden in Manual, so kept as they were for a switch back.
    if managed || switches.clock_in == ClockIn::Manual {
        return Ok(());
    }
    cfg.work_start = time_value(&times[0])?;
    cfg.work_end = time_value(&times[1])?;
    cfg.work_days = switches.work_days();
    Ok(())
}

impl Form {
    fn new(app: &AppState, mtm: MainThreadMarker) -> Self {
        let c = &app.core.config;
        let prefs = app.board.rail.prefs;
        let projects = projects::view(&app.core.conn).is_ok_and(|v| v.enabled);
        let switches = Switches {
            clock_in: c.clock_in,
            autostart: app.start_at_login_enabled(),
            projects,
            rail: !prefs.hidden,
            rail_ring: RingStyle::ALL
                .iter()
                .position(|r| *r == prefs.ring)
                .unwrap_or_default(),
            rail_name: ShowName::ALL
                .iter()
                .position(|n| *n == prefs.name)
                .unwrap_or_default(),
            theme: match app.theme.as_str() {
                "light" => 1,
                "dark" => 2,
                _ => 0,
            },
            days: selected_days(c),
        };
        let form = Self {
            tab: Cell::new(Tab::General),
            schedule: Cell::new(Schedule::from_config(c)),
            switches: Cell::new(switches),
            projects_before: projects,
            managed: Cell::new(false),
            times: std::array::from_fn(|_| NSTextField::new(mtm)),
            server: NSTextField::new(mtm),
            token: NSSecureTextField::new(mtm),
            identity: NSTextField::labelWithString(&NSString::new(), mtm),
            connected: Cell::new(false),
            signing_in: Cell::new(false),
            error: Cell::new(""),
        };
        form.account(app, true);
        if c.is_configured() {
            let config = c.clone();
            std::thread::spawn(move || {
                account::fetch_and_cache(&config);
                IDENTITY_READY.store(true, Ordering::Release);
            });
        }
        form
    }

    fn account(&self, app: &AppState, initial: bool) {
        let c = &app.core.config;
        self.connected.set(crate::live::signed_in(c));
        self.server
            .setStringValue(&NSString::from_str(c.effective_worker_url()));
        self.token.setStringValue(&NSString::new());
        self.show_identity(app);
        let team = working_hours::cached(&app.core.conn, c);
        if !initial && team.is_none() && !self.managed.get() {
            return;
        }
        self.managed.set(team.is_some());
        let mut switches = self.switches.get();
        let mut schedule = Schedule::from_config(c);
        match team {
            Some(WorkingHours::Scheduled { start, end, days }) => {
                schedule.times = [parse_hhmm(&start), parse_hhmm(&end)];
                switches.days = std::array::from_fn(|i| days.contains(&(i as u32 + 1)));
            }
            Some(WorkingHours::Disabled) => {
                schedule.times = [None; 2];
                switches.days = [false; 7];
            }
            None => switches.days = selected_days(c),
        }
        self.switches.set(switches);
        for (i, field) in self.times.iter().enumerate() {
            field.setStringValue(&NSString::from_str(
                &schedule.label(Hit::Time(i), clock::twelve_hour()).0,
            ));
            field.setEditable(!self.managed.get());
        }
    }

    fn show_identity(&self, app: &AppState) {
        if !self.connected.get() {
            self.identity.setStringValue(&NSString::new());
            return;
        }
        let info = account::cached(&app.core.conn, &app.core.config).unwrap_or_default();
        let identity = [info.display_primary(), info.display_secondary()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        self.identity.setStringValue(&NSString::from_str(&identity));
    }

    fn endpoint(&self) -> Result<String, &'static str> {
        let s = self.server.stringValue().to_string();
        let raw = s.trim();
        if !raw.is_empty()
            && (!raw.contains("://")
                || !reqwest::Url::parse(raw).is_ok_and(|u| {
                    matches!(u.scheme(), "http" | "https")
                        && u.has_host()
                        && u.username().is_empty()
                        && u.password().is_none()
                        && u.query().is_none()
                        && u.fragment().is_none()
                })
                || raw.chars().any(char::is_whitespace))
        {
            self.tab.set(Tab::Account);
            return Err("Enter a valid server URL.");
        }
        Ok(Config {
            worker_url: raw.into(),
            ..Default::default()
        }
        .effective_worker_url()
        .into())
    }

    fn save(&self, app: &mut AppState) -> Result<(), &'static str> {
        let mut cfg = app.core.config.clone();
        cfg.worker_url = self.endpoint()?;
        let token = self.token.stringValue().to_string();
        if !token.trim().is_empty() {
            cfg.bearer_token = token.trim().into();
        }
        let switches = self.switches.get();
        let schedule = self.schedule.get();
        cfg.idle_timeout_secs = schedule.idle_secs;
        cfg.target_hours = schedule.goal_hours;
        let times = self.times.each_ref().map(|f| f.stringValue().to_string());
        set_hours(&mut cfg, switches, self.managed.get(), &times)
            .inspect_err(|_| self.tab.set(Tab::Hours))?;
        let failed = "Couldn’t save settings.";
        cfg.save().map_err(|e| {
            crate::logln!("settings save: {e}");
            failed
        })?;
        let effects = app.core.reload();
        app.apply_effects(effects);
        let prefs = app.board.rail.prefs;
        if switches.rail == prefs.hidden {
            app.setting(2).map_err(|_| failed)?;
        }
        if prefs.ring != RingStyle::ALL[switches.rail_ring] {
            app.setting(10 + switches.rail_ring as isize)
                .map_err(|_| failed)?;
        }
        if prefs.name != ShowName::ALL[switches.rail_name] {
            app.setting(4 + switches.rail_name as isize)
                .map_err(|_| failed)?;
        }
        app.setting(7 + switches.theme as isize)
            .map_err(|_| failed)?;
        if switches.projects != self.projects_before {
            projects::set_enabled(&app.core.conn, switches.projects).map_err(|_| failed)?;
        }
        app.refresh_projects();
        app.start_sync(false);
        if switches.autostart != app.start_at_login_enabled()
            && app.set_start_at_login(switches.autostart) != switches.autostart
        {
            return Err("Couldn’t update login item.");
        }
        Ok(())
    }
}

define_class!(
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "ClockedSettings"]
    #[ivars = Form]
    struct Window;
    impl Window {
        #[unsafe(method(close))]
        fn close_window(&self) {
            unsafe {
                let _: () = msg_send![super(self), close];
            }
            let app = NSApplication::sharedApplication(self.mtm());
            if app.isActive() {
                app.deactivate();
            }
            WINDOW.set(None);
        }
        #[unsafe(method(choose:))]
        fn choose(&self, sender: &Button) {
            self.act(sender.hit());
        }
        #[unsafe(method(sendEvent:))]
        fn event(&self, event: &NSEvent) {
            if event.r#type() == NSEventType::KeyDown && self.key(event) {
                return;
            }
            unsafe {
                let _: () = msg_send![super(self),sendEvent:event];
            }
        }
    }
);

impl Window {
    fn key(&self, event: &NSEvent) -> bool {
        let flags = event.modifierFlags();
        let shift = flags.contains(NSEventModifierFlags::Shift);
        let f = self.ivars();
        let code = event.keyCode();
        if flags.contains(NSEventModifierFlags::Command) {
            let chars = event
                .charactersIgnoringModifiers()
                .map(|v| v.to_string().to_lowercase())
                .unwrap_or_default();
            let action = match chars.as_str() {
                "w" => {
                    self.close();
                    return true;
                }
                "," => {
                    open();
                    return true;
                }
                "a" => sel!(selectAll:),
                "c" => sel!(copy:),
                "v" => sel!(paste:),
                "x" => sel!(cut:),
                "z" => {
                    if let Some(manager) = self.firstResponder().and_then(|r| r.undoManager()) {
                        if shift {
                            manager.redo()
                        } else {
                            manager.undo()
                        }
                    }
                    return true;
                }
                _ => return false,
            };
            return unsafe {
                NSApplication::sharedApplication(self.mtm()).sendAction_to_from(action, None, None)
            };
        }
        let editing = self
            .firstResponder()
            .is_some_and(|r| r.downcast_ref::<NSTextView>().is_some());
        match code {
            49 if !editing => {
                let Some(button) = self
                    .firstResponder()
                    .and_then(|r| r.downcast::<Button>().ok())
                else {
                    return false;
                };
                self.act(button.hit());
            }
            53 => self.close(),
            36 | 76 => self.act(Hit::Save),
            48 if flags.contains(NSEventModifierFlags::Control) => {
                self.act(Hit::Tab(f.tab.get().next(shift)))
            }
            123..=126 if !editing => {
                self.act(Hit::Tab(f.tab.get().next(matches!(code, 123 | 126))))
            }
            48 => self.move_focus(shift),
            _ => return false,
        }
        true
    }

    fn move_focus(&self, backwards: bool) {
        let f = self.ivars();
        // The shared field editor isn't in the window's key view loop.
        if let Some(field) = [&*f.server, &*f.token, &*f.times[0], &*f.times[1]]
            .into_iter()
            .find(|field| field.currentEditor().is_some())
        {
            if backwards {
                self.selectKeyViewPrecedingView(field)
            } else {
                self.selectKeyViewFollowingView(field)
            }
        } else if backwards {
            self.selectPreviousKeyView(None)
        } else {
            self.selectNextKeyView(None)
        }
    }

    fn act(&self, hit: Hit) {
        let f = self.ivars();
        self.makeFirstResponder(None);
        f.error.set("");
        match hit {
            Hit::Cancel => return self.close(),
            Hit::Save => match with_state(|app| f.save(app)) {
                Some(Ok(())) => return self.close(),
                Some(Err(message)) => f.error.set(message),
                None => f.error.set("Couldn’t save settings."),
            },
            Hit::SignIn => match f.endpoint() {
                Ok(server) => {
                    f.signing_in.set(true);
                    f.identity
                        .setStringValue(&NSString::from_str("Finish signing in in your browser."));
                    with_state(|app| app.sign_in_at(server));
                    return;
                }
                Err(e) => f.error.set(e),
            },
            Hit::Tab(tab) => f.tab.set(tab),
            Hit::Step(amount, up) => {
                let mut s = f.schedule.get();
                s.step(Hit::Stepper(amount), up);
                f.schedule.set(s);
            }
            _ => {
                let mut s = f.switches.get();
                s.toggle(hit);
                f.switches.set(s);
            }
        }
        self.layout_page(Some(hit));
    }
}

pub(super) fn refresh_account(signed_in: Option<bool>) {
    let refreshed = IDENTITY_READY.swap(false, Ordering::Acquire);
    let Some(w) = WINDOW.with_borrow(Clone::clone) else {
        return;
    };
    let f = w.ivars();
    let connected = with_state(|app| crate::live::signed_in(&app.core.config));
    if signed_in != Some(true) && connected.is_some_and(|now| now != f.connected.get()) {
        f.connected.set(!f.connected.get());
        with_state(|app| f.show_identity(app));
        w.layout_page(None);
    }
    if !refreshed && signed_in.is_none() {
        return;
    }
    if signed_in.is_some() {
        f.signing_in.set(false);
    }
    if signed_in == Some(true) {
        w.makeFirstResponder(None);
        with_state(|app| f.account(app, false));
        w.layout_page(None);
    } else if !f.signing_in.get() {
        with_state(|app| f.show_identity(app));
    }
}

pub fn open() {
    let mtm = MainThreadMarker::new().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    let window = WINDOW.with_borrow(Clone::clone).unwrap_or_else(|| {
        let form = with_state(|app| Form::new(app, mtm)).unwrap();
        let w: Retained<Window> = unsafe {
            let this = Window::alloc(mtm).set_ivars(form);
            msg_send![
                super(this),
                initWithContentRect: rect(0.,0.,420.,344.),
                styleMask: NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::FullSizeContentView,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        unsafe {
            w.setReleasedWhenClosed(false);
        }
        w.setTitle(&NSString::from_str("Settings"));
        w.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        w.setTitlebarAppearsTransparent(true);
        for kind in [
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ] {
            if let Some(button) = w.standardWindowButton(kind) {
                button.setHidden(true);
            }
        }
        w.setMovableByWindowBackground(true);
        w.center();
        w.layout_page(None);
        WINDOW.set(Some(w.clone()));
        w
    });
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    window.makeKeyAndOrderFront(None);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn time_input() {
        for (s, expected) in [
            ("12:15 am", "00:15"),
            ("12:30PM", "12:30"),
            ("6:00 PM", "18:00"),
            ("23:59", "23:59"),
            ("Off", ""),
            ("", ""),
        ] {
            assert_eq!(time_value(s).unwrap(), expected);
        }
        for s in ["24:01", "13:00 pm", "00:00 am", "noon", "12:60"] {
            assert!(time_value(s).is_err())
        }
    }

    #[test]
    fn manual_saves_the_choice_and_keeps_the_loaded_hours() {
        let loaded = Config {
            work_start: "8:30".into(),
            work_end: "16:45".into(),
            work_days: vec!["tue".into()],
            ..Default::default()
        };
        let mut switches = Switches {
            days: selected_days(&loaded),
            ..Default::default()
        };
        switches.toggle(Hit::Day(0));
        let save = |mode, managed, times: [&str; 2]| {
            let mut switches = switches;
            switches.toggle(Hit::ClockIn(mode));
            let mut cfg = loaded.clone();
            set_hours(&mut cfg, switches, managed, &times.map(String::from)).map(|()| cfg)
        };
        let manual = Config {
            clock_in: ClockIn::Manual,
            ..loaded.clone()
        };
        // A time left half typed must not block a Save that ignores it.
        for (managed, times) in [(false, ["9", "Off"]), (true, ["10:00", "18:00"])] {
            assert_eq!(save(ClockIn::Manual, managed, times), Ok(manual.clone()));
        }
        assert!(save(ClockIn::Automatic, false, ["9", "Off"]).is_err());
        let edited = save(ClockIn::Automatic, false, ["9:00 am", "Off"]).unwrap();
        assert_eq!(edited.clock_in, ClockIn::Automatic);
        assert_eq!(
            (edited.work_start, edited.work_end),
            ("09:00".into(), String::new())
        );
        assert_eq!(edited.work_days, ["Mon", "Tue"]);
        let managed = save(ClockIn::Automatic, true, ["9", "Off"]);
        assert_eq!(managed, Ok(loaded.clone()));
    }
}

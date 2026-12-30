//! Nonactivating menu-bar card. Only the open card observes outside clicks.
use super::{
    drawing::{contains, rect, text, with_font, Scene},
    panel::{dark_mode, floating_panel, prepare_button, track, Panel},
    runloop, settings, AppState,
};
use crate::{
    flyout_model::{
        format_hms, format_target, pill_style, FlyoutAction as Action, FlyoutSnapshot as Snapshot,
        FooterButton, ANCHOR_GAP, EDGE_MARGIN, HEIGHT, PAD, WIDTH,
    },
    icon::TrayState,
    palette::Palette,
};
use block2::RcBlock;
use objc2::{
    define_class, msg_send, rc::Retained, runtime::AnyObject, sel, DefinedClass, MainThreadOnly,
    Message,
};
use objc2_app_kit::*;
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSString};
use std::{
    cell::{Cell, RefCell},
    ptr::NonNull,
    time::{Duration, Instant},
};

thread_local! {
    static OPEN: RefCell<Option<Popup>> = const { RefCell::new(None) };
}

pub(super) fn is_menu_click(event: &NSEvent) -> bool {
    event.r#type() == NSEventType::RightMouseDown
        || event
            .modifierFlags()
            .contains(NSEventModifierFlags::Control)
}

/// Some status items are hosted out of process. Their local window has
/// zero height, so recover the icon's centre from the menu-bar click.
pub(super) fn anchor(button: &NSStatusBarButton) -> Option<(NSRect, NSRect)> {
    let window = button.window()?;
    let bounds = button.bounds();
    let native = window.convertRectToScreen(button.convertRect_toView(bounds, None));
    let pointer = NSEvent::mouseLocation();
    let screens = NSScreen::screens(button.mtm());
    let clicked = screens.iter().find(|s| {
        let r = s.frame();
        contains(r, pointer) && pointer.y >= r.max().y - 48.
    });
    let screen = clicked.clone().or_else(|| window.screen())?;
    let work = screen.visibleFrame();
    let top = screen.frame().max().y;
    if window.frame().size.height > 0.
        && (native.max().y - top).abs() < 48.
        && native.mid().x >= work.min().x
        && native.mid().x <= work.max().x
    {
        return Some((native, work));
    }
    let x = if clicked.is_some() {
        let offset = NSApplication::sharedApplication(button.mtm())
            .currentEvent()
            .filter(|e| e.windowNumber() == window.windowNumber())
            .map(|e| button.convertPoint_fromView(e.locationInWindow(), None))
            .filter(|&p| contains(bounds, p))
            .map_or(0., |p| p.x - bounds.mid().x);
        pointer.x - offset
    } else {
        work.max().x - WIDTH as f64 / 2. - EDGE_MARGIN as f64
    };
    let bottom = work.max().y.min(top - bounds.size.height);
    Some((
        rect(
            x - bounds.size.width / 2.,
            bottom,
            bounds.size.width,
            top - bottom,
        ),
        work,
    ))
}

fn position(icon: NSRect, work: NSRect) -> NSRect {
    let (w, h) = (WIDTH as f64, HEIGHT as f64);
    let margin = EDGE_MARGIN as f64;
    let x = (icon.mid().x - w / 2.)
        .round()
        .min(work.max().x - margin - w)
        .max(work.min().x + margin);
    let y = (icon.min().y.min(work.max().y) - ANCHOR_GAP as f64 - h).max(work.min().y);
    rect(x, y, w, h)
}

pub(super) fn toggle(button: &NSStatusBarButton) {
    if hide() {
        return;
    }
    let Some((icon, work)) = anchor(button) else {
        return;
    };
    let frame = position(icon, work);
    let panel = floating_panel(button.mtm(), frame, true);
    panel.setTitle(&NSString::from_str("clocked"));
    let Some(mut popup) = runloop::with_state(|app| {
        crate::projects::request_refresh();
        app.start_sync(false);
        Popup::new(&panel, button, icon, app)
    }) else {
        return;
    };
    panel.orderFrontRegardless();
    panel.makeKeyWindow();
    button.highlight(true);
    popup.monitor();
    OPEN.set(Some(popup));
}

pub(super) fn hide() -> bool {
    let Some(popup) = OPEN.take() else {
        return false;
    };
    for monitor in popup.monitors {
        unsafe {
            NSEvent::removeMonitor(&monitor);
        }
    }
    popup.panel.orderOut(None);
    popup.icon.highlight(false);
    true
}

fn outside(at: NSPoint) {
    let dismiss = OPEN.with_borrow(|slot| {
        slot.as_ref()
            .is_some_and(|p| !contains(p.panel.frame(), at) && !contains(p.anchor, at))
    });
    if dismiss {
        hide();
    }
}

fn local_event(e: &NSEvent) -> bool {
    if e.r#type() == NSEventType::KeyDown {
        return e.keyCode() == 53 && hide();
    }
    if let Some(window) = e.window(MainThreadMarker::new().expect("local event on main thread")) {
        let status_click = OPEN.with_borrow(|s| {
            s.as_ref()
                .and_then(|p| p.icon.window())
                .is_some_and(|w| w.windowNumber() == window.windowNumber())
        });
        if !status_click {
            outside(window.convertPointToScreen(e.locationInWindow()));
        }
    } else {
        outside(NSEvent::mouseLocation());
    }
    false
}

pub(super) fn refresh(app: &AppState) {
    OPEN.with_borrow_mut(|slot| {
        if let Some(p) = slot {
            p.update(app);
        }
    });
}

pub(super) fn tick(app: &AppState) {
    OPEN.with_borrow_mut(|slot| {
        if let Some(p) = slot {
            if !p.icon.isHighlighted() {
                p.icon.highlight(true);
            }
            if p.updated.elapsed() >= Duration::from_millis(250) {
                p.update(app);
            }
        }
    });
}

fn perform(action: Action) {
    if action.dismisses() {
        hide();
    }
    match action {
        Action::OpenSettings => settings::open(),
        Action::PickTeam => {
            let below = OPEN.with_borrow(|slot| {
                let popup = slot.as_ref()?;
                let button = popup
                    .buttons
                    .iter()
                    .find(|b| b.tag() == Action::PickTeam as isize)?;
                let (card, team) = (popup.panel.frame(), button.frame());
                Some(NSPoint::new(
                    card.min().x + team.min().x,
                    card.max().y - team.max().y - 4.,
                ))
            });
            if let Some(at) = below {
                runloop::show_team_menu(at);
            }
        }
        Action::OpenMenu => runloop::show_menu(None),
        Action::OpenTimesheet => {
            runloop::with_state(|app| app.open_timesheet());
        }
        Action::SignIn => {
            runloop::with_state(|app| app.sign_in());
        }
        Action::TogglePause | Action::SyncNow => {
            runloop::with_state(|app| {
                if action == Action::TogglePause {
                    app.toggle_pause_cmd();
                } else {
                    app.sync_now();
                }
                OPEN.with_borrow_mut(|slot| {
                    if let Some(p) = slot {
                        p.update(app)
                    }
                });
            });
        }
    }
}

struct Popup {
    panel: Retained<Panel>,
    icon: Retained<NSStatusBarButton>,
    anchor: NSRect,
    view: Retained<Card>,
    buttons: Vec<Retained<Button>>,
    monitors: Vec<Retained<AnyObject>>,
    updated: Instant,
    model: Option<(Snapshot, bool)>,
}

impl Popup {
    fn new(panel: &Panel, icon: &NSStatusBarButton, anchor: NSRect, app: &AppState) -> Self {
        let frame = rect(0., 0., WIDTH as f64, HEIGHT as f64);
        let view: Retained<Card> = unsafe {
            let this = Card::alloc(panel.mtm()).set_ivars(CardState {
                scene: RefCell::new(Scene::blank(false)),
                logo: runloop::clock_image(20, None),
            });
            msg_send![super(this),initWithFrame:frame]
        };
        panel.setContentView(Some(&view));
        let mut popup = Self {
            panel: panel.retain(),
            icon: icon.retain(),
            anchor,
            view,
            buttons: vec![],
            monitors: vec![],
            updated: Instant::now(),
            model: None,
        };
        popup.update(app);
        popup
    }

    fn monitor(&mut self) {
        let clicks =
            NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown;
        let global = RcBlock::new(|_: NonNull<NSEvent>| outside(NSEvent::mouseLocation()));
        self.monitors
            .extend(NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
                clicks, &global,
            ));
        let local = RcBlock::new(|event: NonNull<NSEvent>| {
            if local_event(unsafe { event.as_ref() }) {
                std::ptr::null_mut()
            } else {
                event.as_ptr()
            }
        });
        self.monitors.extend(unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(
                clicks | NSEventMask::KeyDown,
                &local,
            )
        });
    }

    fn update(&mut self, app: &AppState) {
        let snapshot = Snapshot::new(&app.core, app.sync.running);
        let dark = dark_mode(&self.panel, &app.theme);
        self.updated = Instant::now();
        if self
            .model
            .as_ref()
            .is_some_and(|(s, d)| s == &snapshot && *d == dark)
        {
            return;
        }
        self.render(&snapshot, dark);
        self.model = Some((snapshot, dark));
    }

    fn render(&mut self, s: &Snapshot, dark: bool) {
        let scene = card_scene(s, dark);
        self.panel
            .setAccessibilityLabel(Some(&NSString::from_str(&scene.title)));
        *self.view.ivars().scene.borrow_mut() = scene;
        self.view.setNeedsDisplay(true);

        let pad = PAD as f64;
        self.button(
            0,
            Control::Primary(s.state),
            rect(pad, 111., WIDTH as f64 - 2. * pad, 36.),
            dark,
        );
        let footer = s.footer(
            |n| n,
            |label| text(label, 12., 0).size().width.ceil() as i32,
        );
        for (i, b) in footer.iter().enumerate() {
            self.button(
                i + 1,
                Control::Footer(*b),
                rect(b.left as f64, 164., b.width as f64, 28.),
                dark,
            );
        }
        let mut shown = footer.len() + 1;
        if let Some(name) = &s.team {
            self.button(shown, Control::Team, team_frame(name, s.state), dark);
            let button = &self.buttons[shown];
            button.setTitle(&NSString::from_str(name));
            let label = format!("Working for {name}");
            button.setAccessibilityLabel(Some(&NSString::from_str(&label)));
            shown += 1;
        }
        for b in self.buttons.drain(shown..) {
            b.removeFromSuperview();
        }
    }

    fn button(&mut self, i: usize, control: Control, frame: NSRect, dark: bool) {
        if i == self.buttons.len() {
            let button: Retained<Button> = unsafe {
                let this = Button::alloc(self.view.mtm()).set_ivars(ButtonState {
                    style: Cell::new((control, dark)),
                    hover: Cell::new(false),
                });
                msg_send![super(this),initWithFrame:frame]
            };
            prepare_button(&button);
            track(&button);
            unsafe {
                button.setTarget(Some(&button));
                button.setAction(Some(sel!(invoke:)));
            }
            self.view.addSubview(&button);
            self.buttons.push(button);
        }
        let button = &self.buttons[i];
        let (action, label, enabled) = match control {
            Control::Primary(state) => (
                Action::TogglePause,
                Snapshot::primary(state, dark, false, false).0,
                true,
            ),
            Control::Team => (Action::PickTeam, "", true),
            Control::Footer(b) => (
                b.action,
                if b.action == Action::OpenMenu {
                    "More"
                } else {
                    b.label
                },
                b.enabled,
            ),
        };
        button.ivars().style.set((control, dark));
        button.setTag(action as isize);
        button.setFrame(frame);
        button.setEnabled(enabled);
        let label = NSString::from_str(label);
        button.setTitle(&label);
        button.setAccessibilityLabel(Some(&label));
        NSView::setNeedsDisplay(button, true);
    }
}

struct CardState {
    scene: RefCell<Scene>,
    logo: Retained<NSImage>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "ClockedPopupView"]
    #[ivars = CardState]
    struct Card;
    impl Card {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }
        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) {
            self.ivars().scene.borrow().draw(self.bounds());
            unsafe {
                self.ivars()
                    .logo
                    .drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                        rect(PAD as f64, 14., 20., 20.),
                        NSRect::ZERO,
                        NSCompositingOperation::SourceOver,
                        1.,
                        true,
                        None,
                    );
            }
        }
    }
);

fn pill_width(label: &str) -> f64 {
    text(label, -12., 0).size().width.ceil() + 29.
}

/// The team switcher takes the place of the app name and stops short of the pill.
fn team_frame(name: &str, state: TrayState) -> NSRect {
    let text_left = PAD as f64 + 28.;
    let pill_left = (WIDTH - PAD) as f64 - pill_width(pill_style(state, false).label);
    let right = (text_left + text(name, -13., 0).size().width.ceil() + 22.).min(pill_left - 6.);
    rect(text_left - 6., 12., right - text_left + 6., 24.)
}

fn card_scene(s: &Snapshot, dark: bool) -> Scene {
    let mut scene = Scene::blank(dark);
    let p = Palette::new(dark);
    let left = PAD as f64;
    let right = (WIDTH - PAD) as f64;
    if s.team.is_none() {
        scene.label(
            "clocked",
            rect(left + 28., 12., 110., 24.),
            -15.,
            p.text,
            false,
        );
    }
    let pill = pill_style(s.state, dark);
    let width = pill_width(pill.label);
    let x = right - width;
    scene.fill(rect(x, 13., width, 22.), 11., pill.bg);
    scene.dot(x + 12., 24., 6., pill.dot);
    scene.label(
        pill.label,
        rect(x + 19., 12., width - 19., 24.),
        -12.,
        pill.text,
        false,
    );

    let time = format_hms(s.today_secs);
    let target = if s.target_hours > 0. {
        format_target(s.target_hours)
    } else {
        String::new()
    };
    let target_font = NSFont::systemFontOfSize_weight(13., 0.3);
    let goal = with_font(&target, &target_font, p.text_dim);
    let mut size = 30.;
    let (font, value) = loop {
        let font = NSFont::monospacedDigitSystemFontOfSize_weight(size, 0.4);
        let value = with_font(&time, &font, s.counter_color(&p));
        if value.size().width + 8. + goal.size().width <= right - left || size <= 22. {
            break (font, value);
        }
        size -= 1.;
    };
    let y = (64. - value.size().height / 2.).round();
    scene.at(
        goal,
        left + value.size().width.ceil() + 8.,
        y + (font.ascender() - target_font.ascender()).round(),
    );
    scene.at(value, left, y);
    scene.label(
        &s.subtitle,
        rect(left, 84., right - left, 18.),
        13.,
        p.text_dim,
        false,
    );
    let mut title = format!("clocked, {}, {time} {target}, {}", pill.label, s.subtitle);
    if let Some((name, rgb)) = &s.project {
        let dot = left + text(&s.subtitle, 13., p.text_dim).size().width.ceil() + 14.;
        if right - dot - 8. > 24. {
            scene.dot(dot, 94., 6., *rgb);
            scene.label(
                name,
                rect(dot + 8., 84., right - dot - 8., 18.),
                13.,
                p.text_dim,
                false,
            );
        }
        title.push_str(&format!(", {name}"));
    }
    scene.title = title;
    scene.fill(rect(left, 159., right - left, 1.), 0., p.divider);
    scene
}

#[derive(Clone, Copy)]
enum Control {
    Primary(TrayState),
    Team,
    Footer(FooterButton),
}
struct ButtonState {
    style: Cell<(Control, bool)>,
    hover: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "ClockedPopupButton"]
    #[ivars = ButtonState]
    struct Button;
    impl Button {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts(&self, _: &NSEvent) -> bool {
            true
        }
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }
        #[unsafe(method(invoke:))]
        fn invoke(&self, _: &AnyObject) {
            if let Some(action) = Action::from_usize(self.tag() as usize) {
                perform(action);
            }
        }
        #[unsafe(method(resetCursorRects))]
        fn cursors(&self) {
            if self.isEnabled() {
                self.addCursorRect_cursor(self.bounds(), &NSCursor::pointingHandCursor());
            }
        }
        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _: &NSEvent) {
            self.hover(true);
        }
        #[unsafe(method(mouseMoved:))]
        fn moved(&self, _: &NSEvent) {
            self.hover(true);
        }
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _: &NSEvent) {
            self.hover(false);
        }
        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) {
            let (control, dark) = self.ivars().style.get();
            let over = self.ivars().hover.get();
            let pressed = self.isHighlighted();
            let mut scene = Scene::blank(dark);
            let r = self.bounds();
            match control {
                Control::Primary(state) => {
                    let (label, fill, ink) = Snapshot::primary(state, dark, over || pressed, pressed);
                    scene.fill(r, 8., fill);
                    let x = (r.mid().x - (18. + text(label, -13., ink).size().width) / 2.).round();
                    if matches!(state, TrayState::Tracking | TrayState::ClockedIn) {
                        for offset in [1., 6.] {
                            scene.fill(rect(x + offset, 12., 3., 12.), 0., ink);
                        }
                    } else {
                        scene.play(x, 12., ink);
                    }
                    scene.label(
                        label,
                        rect(x + 18., 0., r.size.width - x - 18., 36.),
                        -13.,
                        ink,
                        false,
                    );
                }
                Control::Team => {
                    let p = Palette::new(dark);
                    if over || pressed {
                        scene.fill(r, 6., p.hover);
                    }
                    let chevron = r.size.width - 11.;
                    scene.label(
                        &self.title().to_string(),
                        rect(6., 0., chevron - 13., 24.),
                        -13.,
                        p.text,
                        false,
                    );
                    let points = [(chevron - 3.5, 10.5), (chevron, 14.), (chevron + 3.5, 10.5)];
                    scene.line(&points, 1.5, p.text_dim);
                }
                Control::Footer(b) => {
                    let (fill, ink) = b.colors(
                        &Palette::new(dark),
                        over || pressed,
                        pressed.then_some(b.action),
                    );
                    if let Some(fill) = fill {
                        scene.fill(r, 6., fill);
                    }
                    if b.action == Action::OpenMenu {
                        for dx in [-4.5, 0., 4.5] {
                            scene.dot(r.mid().x + dx, 14., 2.6, ink);
                        }
                    } else {
                        scene.label(b.label, r, 12., ink, true);
                    }
                }
            }
            scene.draw_marks();
        }
    }
);

impl Button {
    fn hover(&self, inside: bool) {
        let hot = inside && self.isEnabled();
        if hot {
            NSCursor::pointingHandCursor().set();
        } else {
            NSCursor::arrowCursor().set();
        }
        if self.ivars().hover.replace(hot) != hot {
            NSView::setNeedsDisplay(self, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_is_centered_below_icon_on_its_screen() {
        let work = rect(-1600., -120., 1600., 1000.);
        let icon = rect(-720., 880., 34., 22.);
        let frame = position(icon, work);
        assert_eq!(frame.mid().x, icon.mid().x);
        assert_eq!(frame.max().y, icon.min().y - 10.);
        assert_eq!(frame.size.width, 304.);
        assert_eq!(frame.size.height, 196.);
    }

    #[test]
    fn team_switcher_stays_clear_of_the_status_pill() {
        for state in [TrayState::Tracking, TrayState::Paused, TrayState::Idle] {
            let pill = (WIDTH - PAD) as f64 - pill_width(pill_style(state, false).label);
            for name in ["Personal", "A team with a very long name indeed"] {
                let frame = team_frame(name, state);
                assert!(frame.size.width > 40. && frame.max().x < pill);
            }
        }
    }

    #[test]
    fn card_clears_both_edges_and_the_menu_bar() {
        let work = rect(1600., 0., 1280., 768.);
        for x in [1600., 2846.] {
            let frame = position(rect(x, 772., 34., 22.), work);
            assert!(frame.min().x >= 1612.);
            assert!(frame.max().x <= 2868.);
            assert_eq!(frame.max().y, 758.);
        }
    }
}

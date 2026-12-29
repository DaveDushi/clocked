use super::{
    drawing::{color, contains, rect, Scene},
    AppState,
};
use crate::edge::{
    self,
    rail::{self, RailHit as R},
    Board, Card, Content, Corner, Hit, RailAction,
};
use objc2::{
    define_class, msg_send,
    rc::Retained,
    runtime::{ProtocolObject, Sel},
    sel, AnyThread, DefinedClass, MainThreadOnly,
};
use objc2_app_kit::*;
use objc2_foundation::{
    MainThreadMarker, NSDate, NSObjectProtocol, NSPoint, NSRect, NSString, NSTimer,
};
use std::cell::RefCell;
use std::time::{Duration, Instant};

enum Event {
    Down(NSPoint),
    Up(NSPoint),
    Drag(NSPoint),
    Scroll(i32),
    Press(Hit),
    Key(Sel),
    Shortcut,
    Menu,
}

thread_local! {
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
    static TIMER: RefCell<Option<Retained<NSTimer>>> = const { RefCell::new(None) };
}

pub fn set_timer(timer: Retained<NSTimer>) {
    TIMER.set(Some(timer));
    wake(0.);
}

fn wake(seconds: f64) {
    TIMER.with_borrow(|slot| {
        if let Some(timer) = slot {
            timer.setFireDate(&NSDate::dateWithTimeIntervalSinceNow(seconds));
        }
    });
}

fn send(event: Event) {
    wake(0.);
    EVENTS.with_borrow_mut(|q| q.push(event));
}

fn scroll_wheel(event: &NSEvent) {
    let delta = event.scrollingDeltaY();
    if delta != 0. {
        send(Event::Scroll(if delta > 0. { -1 } else { 1 }));
    }
}

pub fn shortcut() {
    send(Event::Shortcut);
}

define_class!(
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    #[name = "ClockedPanel"]
    struct Panel;
    impl Panel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_key(&self) -> bool {
            true
        }
        #[unsafe(method(canBecomeMainWindow))]
        fn can_main(&self) -> bool {
            false
        }
    }
);

define_class!(
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "ClockedTarget"]
    #[ivars = Hit]
    struct Target;
    impl Target {
        #[unsafe(method(scrollWheel:))]
        fn scroll(&self, event: &NSEvent) {
            scroll_wheel(event);
        }
        #[unsafe(method(acceptsFirstMouse:))]
        fn first(&self, _: &NSEvent) -> bool {
            true
        }
        #[unsafe(method(needsPanelToBecomeKey))]
        fn needs_key(&self) -> bool {
            false
        }
        #[unsafe(method(mouseDown:))]
        fn down(&self, _: &NSEvent) {
            send(Event::Down(NSEvent::mouseLocation()));
        }
        #[unsafe(method(mouseUp:))]
        fn up(&self, _: &NSEvent) {
            send(Event::Up(NSEvent::mouseLocation()));
        }
        #[unsafe(method(mouseDragged:))]
        fn drag(&self, _: &NSEvent) {
            send(Event::Drag(NSEvent::mouseLocation()));
        }
        #[unsafe(method(rightMouseDown:))]
        fn menu(&self, _: &NSEvent) {
            send(Event::Menu);
        }
        #[unsafe(method(accessibilityPerformPress))]
        fn press(&self) -> bool {
            send(Event::Press(*self.ivars()));
            true
        }
        #[unsafe(method(resetCursorRects))]
        fn cursors(&self) {
            let cursor = if *self.ivars() == Hit::Rail(R::Grip) {
                NSCursor::openHandCursor()
            } else {
                NSCursor::arrowCursor()
            };
            self.addCursorRect_cursor(self.bounds(), &cursor);
        }
    }
);

type SceneCell = RefCell<Option<Scene>>;

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "ClockedEdgeView"]
    #[ivars = SceneCell]
    struct Surface;
    unsafe impl NSObjectProtocol for Surface {}
    unsafe impl NSControlTextEditingDelegate for Surface {
        #[unsafe(method(control:textView:doCommandBySelector:))]
        unsafe fn control_text_view_do_command_by_selector(
            &self,
            _: &NSControl,
            _: &NSTextView,
            key: Sel,
        ) -> bool {
            let handled = [
                sel!(moveUp:),
                sel!(moveDown:),
                sel!(insertNewline:),
                sel!(cancelOperation:),
            ]
            .contains(&key);
            if handled {
                send(Event::Key(key));
            }
            handled
        }
    }
    unsafe impl NSTextFieldDelegate for Surface {}
    impl Surface {
        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _: &NSEvent) {
            wake(0.);
        }
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _: &NSEvent) {
            wake(0.);
        }
        #[unsafe(method(mouseMoved:))]
        fn moved(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            if let Some(scene) = self.ivars().borrow().as_ref() {
                if scene.hit(p) == Some(Hit::Rail(R::Grip)) {
                    NSCursor::openHandCursor().set();
                } else if p.y < 40. {
                    NSCursor::arrowCursor().set();
                }
            }
            wake(0.);
        }
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }
        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) {
            if let Some(scene) = self.ivars().borrow().as_ref() {
                scene.draw(self.bounds());
            }
        }
        #[unsafe(method(scrollWheel:))]
        fn scroll(&self, event: &NSEvent) {
            scroll_wheel(event);
        }
        #[unsafe(method(rightMouseDown:))]
        fn menu(&self, _: &NSEvent) {
            send(Event::Menu);
        }
        #[unsafe(method(resetCursorRects))]
        fn cursors(&self) {
            self.addCursorRect_cursor(self.bounds(), &NSCursor::arrowCursor());
        }
    }
);

struct Motion {
    from: NSRect,
    started: Instant,
    duration: Duration,
}

pub struct Edge {
    panel: Retained<Panel>,
    surface: Retained<Surface>,
    field: Retained<NSTextField>,
    targets: Vec<Retained<Target>>,
    card: Option<Card>,
    content: Content,
    dark: bool,
    hover: Option<Hit>,
    press: Option<(Hit, NSPoint)>,
    drag: Option<f64>,
    repeat: Option<(bool, Instant)>,
    anchor: Option<NSPoint>,
    top: Option<f64>,
    motion: Option<Motion>,
    changed: Instant,
    last_tick: Instant,
    dwell: Option<Instant>,
    keyboard: Option<Instant>,
    editing: Option<bool>,
    query: String,
}

fn delay(ms: u32) -> Duration {
    Duration::from_millis(ms.into())
}

impl Edge {
    pub fn new(mtm: MainThreadMarker, anchor: Option<NSPoint>) -> Self {
        let frame = rect(0., 0., 38., 42.);
        let panel: Retained<Panel> = unsafe {
            let this = Panel::alloc(mtm).set_ivars(());
            msg_send![
                super(this),
                initWithContentRect: frame,
                styleMask: NSWindowStyleMask::NonactivatingPanel,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        panel.setFloatingPanel(true);
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setHidesOnDeactivate(false);
        panel.setMovable(false);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(true);
        panel.setLevel(NSFloatingWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        let surface: Retained<Surface> = unsafe {
            let this = Surface::alloc(mtm).set_ivars(RefCell::default());
            msg_send![super(this),initWithFrame:frame]
        };
        panel.setContentView(Some(&surface));
        let options = NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect
            | NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::MouseMoved;
        let tracking = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                options,
                Some(&surface),
                None,
            )
        };
        surface.addTrackingArea(&tracking);
        let field = NSTextField::new(mtm);
        field.setEditable(true);
        field.setBezeled(false);
        field.setBordered(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        field.setUsesSingleLineMode(true);
        field.setHidden(true);
        unsafe {
            field.setDelegate(Some(ProtocolObject::from_ref(&*surface)));
        }
        surface.addSubview(&field);
        let now = Instant::now();
        Self {
            panel,
            surface,
            field,
            anchor,
            targets: vec![],
            card: None,
            content: Content::default(),
            dark: false,
            hover: None,
            press: None,
            drag: None,
            repeat: None,
            top: None,
            motion: None,
            changed: now,
            last_tick: now,
            dwell: None,
            keyboard: None,
            editing: None,
            query: String::new(),
        }
    }

    fn pointer(&self, at: NSPoint) -> (bool, Option<Hit>) {
        if self.card.is_none() || !contains(self.panel.frame(), at) {
            return (false, None);
        }
        let pt = self
            .surface
            .convertPoint_fromView(self.panel.convertPointFromScreen(at), None);
        let hit = self
            .surface
            .ivars()
            .borrow()
            .as_ref()
            .and_then(|s| s.hit(pt));
        (true, hit)
    }

    fn screen(&self, point: Option<NSPoint>) -> Option<NSRect> {
        let screens = NSScreen::screens(self.panel.mtm());
        let screen = point
            .and_then(|p| screens.iter().find(|s| contains(s.frame(), p)))
            .or_else(|| screens.firstObject())?;
        Some(screen.visibleFrame())
    }

    fn position(&mut self, card: Card, open: bool) -> Option<NSRect> {
        let size = self.surface.ivars().borrow().as_ref()?.size;
        let anchor = self.anchor.filter(|_| card == Card::Rail);
        let work = self.screen(anchor)?;
        let middle = anchor.map_or(work.mid().y, |a| a.y);
        let high = work.max().y;
        let mut top = middle + size.height / 2.;
        if open {
            let low = (work.min().y + size.height + 34.).min(high);
            top = *self.top.get_or_insert(top.clamp(low, high));
        } else {
            self.top = None;
        }
        let y = (top - size.height)
            .min(high - size.height)
            .max(work.origin.y);
        let gap = if matches!(card, Card::Prompt(_) | Card::IdleWarning | Card::Toast(_)) {
            12.
        } else {
            0.
        };
        Some(rect(
            work.max().x - size.width - gap,
            y.round(),
            size.width,
            size.height,
        ))
    }

    fn buttons(&mut self, scene: &Scene) {
        self.panel.setTitle(&NSString::from_str(&scene.title));
        self.surface
            .setAccessibilityLabel(Some(&NSString::from_str(&scene.title)));
        for (i, (hit, r, label)) in scene.buttons.iter().enumerate() {
            if self.targets.get(i).is_some_and(|t| t.ivars() != hit) {
                for target in self.targets.drain(i..) {
                    target.removeFromSuperview();
                }
            }
            if i == self.targets.len() {
                let button: Retained<Target> = unsafe {
                    let this = Target::alloc(self.panel.mtm()).set_ivars(*hit);
                    msg_send![super(this),initWithFrame:*r]
                };
                button.setTransparent(true);
                button.setBordered(false);
                button.setRefusesFirstResponder(true);
                self.surface.addSubview_positioned_relativeTo(
                    &button,
                    NSWindowOrderingMode::Below,
                    Some(&self.field),
                );
                self.targets.push(button);
            }
            let b = &self.targets[i];
            b.setFrame(*r);
            b.setAccessibilityLabel(Some(&NSString::from_str(label)));
            b.setAccessibilityRole(Some(unsafe { NSAccessibilityButtonRole }));
        }
        for target in self.targets.drain(scene.buttons.len()..) {
            target.removeFromSuperview();
        }
        self.panel.invalidateCursorRectsForView(&self.surface);
    }

    fn edit(&mut self, board: &mut Board) {
        let rail = &mut board.rail;
        let frame = self.surface.ivars().borrow().as_ref().and_then(|s| s.field);
        if let Some(frame) = frame.filter(|_| rail.typing && self.card == Some(Card::Rail)) {
            self.field.setFrame(frame);
            let start = rail.typing_start;
            if self.editing == Some(start) {
                return;
            }
            self.editing = Some(start);
            self.query = if start {
                rail.start_label().unwrap_or_default()
            } else {
                String::new()
            };
            self.field.setStringValue(&NSString::from_str(&self.query));
            self.field.setFont(Some(&NSFont::systemFontOfSize(if start {
                12.
            } else {
                13.
            })));
            let label = if start {
                "Start time"
            } else if rail.view.as_ref().is_some_and(|v| v.can_create) {
                "Find or add project"
            } else {
                "Find project"
            };
            self.field
                .setAccessibilityLabel(Some(&NSString::from_str(label)));
            self.field
                .setPlaceholderString(Some(&NSString::from_str(label)));
            self.field.setHidden(false);
            self.panel.makeKeyWindow();
            self.panel.makeFirstResponder(Some(&self.field));
            unsafe {
                self.field.selectText(None);
            }
        } else if self.editing.take().is_some() {
            self.panel.makeFirstResponder(None);
            self.field.setHidden(true);
            if self.panel.isKeyWindow() {
                self.panel.resignKeyWindow();
            }
            rail.stop_typing();
            if rail.prefs.hidden && self.card != Some(Card::Rail) {
                rail.collapse();
            }
        }
    }

    fn show(&mut self, app: &mut AppState, now: Instant, hover: Option<Hit>) {
        let board = &mut app.board;
        let Some(card) = board.current() else {
            if self.card.take().is_some() {
                self.panel.orderOut(None);
                self.edit(board);
                self.motion = None;
                self.top = None;
                self.press = None;
                self.hover = None;
            }
            return;
        };
        let dark = match app.theme.as_str() {
            "dark" => true,
            "light" => false,
            _ => self
                .panel
                .effectiveAppearance()
                .name()
                .to_string()
                .contains("Dark"),
        };
        let content = board.content(card);
        let open = content.rail.as_ref().is_some_and(rail::Content::is_open);
        let changed = self.card != Some(card);
        let redraw = changed || self.content != content || self.dark != dark || self.hover != hover;
        let old = self.panel.frame();
        if redraw {
            let scene = Scene::new(card, &content, dark, hover);
            let was_open = self
                .content
                .rail
                .as_ref()
                .is_some_and(rail::Content::is_open);
            if changed || self.content != content {
                self.buttons(&scene);
                let moved = matches!(
                    (&self.content.rail, &content.rail),
                    (Some(a), Some(b)) if !a.same_rows(b)
                );
                if changed || (moved && self.repeat.is_none()) {
                    self.press = None;
                }
            }
            self.dark = dark;
            let appearance = unsafe {
                NSAppearance::appearanceNamed(if dark {
                    NSAppearanceNameDarkAqua
                } else {
                    NSAppearanceNameAqua
                })
            };
            self.field.setAppearance(appearance.as_deref());
            self.field
                .setTextColor(Some(&color(crate::palette::Palette::new(dark).text)));
            self.hover = hover;
            self.content = content;
            *self.surface.ivars().borrow_mut() = Some(scene);
            self.surface.setNeedsDisplay(true);
            let duration = if changed {
                edge::SLIDE_TIME
            } else if !was_open && open {
                edge::OPEN_TIME
            } else if was_open && !open {
                edge::CLOSE_TIME
            } else {
                edge::RESIZE_TIME
            };
            if changed {
                self.changed = now;
                self.dwell = None;
                self.repeat = None;
                self.drag = None;
            }
            let new_size = self.surface.ivars().borrow().as_ref().unwrap().size;
            if changed || (old.size != new_size && self.motion.is_none()) {
                self.motion = (!NSWorkspace::sharedWorkspace()
                    .accessibilityDisplayShouldReduceMotion()
                    && !board.rail.typing)
                    .then_some(Motion {
                        from: old,
                        started: now,
                        duration,
                    });
            }
            self.card = Some(card);
        }
        let Some(mut target) = self.position(card, open) else {
            return;
        };
        let mut opacity = 1.;
        if board.rail.typing || self.drag.is_some() {
            self.motion = None;
        }
        if let Some(motion) = &self.motion {
            let t =
                now.duration_since(motion.started).as_secs_f64() / motion.duration.as_secs_f64();
            if t >= 1. {
                self.motion = None;
            } else {
                let remaining = (1. - t).powi(3);
                if motion.duration == edge::SLIDE_TIME {
                    opacity = 1. - remaining;
                } else {
                    let from = motion.from;
                    target.origin.x += ((from.origin.x - target.origin.x) * remaining).round();
                    target.origin.y += ((from.origin.y - target.origin.y) * remaining).round();
                    target.size.width +=
                        ((from.size.width - target.size.width) * remaining).round();
                    target.size.height +=
                        ((from.size.height - target.size.height) * remaining).round();
                }
            }
        }
        if old != target {
            self.panel.setFrame_display(target, true);
        }
        if self.panel.alphaValue() != opacity {
            self.panel.setAlphaValue(opacity);
        }
        if changed {
            self.panel.orderFrontRegardless();
        }
        self.edit(board);
    }

    fn finish(&mut self, app: &mut AppState, save: bool) {
        let rail = &mut app.board.rail;
        if save && rail.typing_start {
            rail.enter_start(&self.field.stringValue().to_string());
        }
        rail.stop_typing();
        if let Some(action) = rail.start_action() {
            app.rail_action(action);
        }
    }

    fn key(&mut self, app: &mut AppState, key: Sel) {
        if !app.board.rail.typing {
            return;
        }
        if key == sel!(cancelOperation:) {
            self.finish(app, false);
            if !app.board.rail.pinned {
                app.board.rail.collapse();
            }
        } else if key == sel!(insertNewline:) {
            let rail = &app.board.rail;
            if !rail.typing_start && rail.stuck() {
                return;
            }
            let action = (!rail.typing_start).then(|| rail.enter()).flatten();
            let dismiss = !rail.typing_start && action.is_none() && !rail.pinned;
            self.finish(app, true);
            if let Some(action) = action {
                app.rail_action(action);
            }
            if dismiss {
                app.board.rail.collapse();
            }
            self.keyboard = Some(Instant::now() + delay(edge::RAIL_KEYBOARD_MS));
        } else if !app.board.rail.typing_start {
            app.board.rail.select(key == sel!(moveDown:));
        }
    }

    fn perform(&mut self, app: &mut AppState, hit: Hit) {
        match hit {
            Hit::Tab => app.board.tucked = false,
            Hit::Corner(Corner::Tuck) => app.board.tucked = true,
            Hit::Corner(Corner::Close) => app.board.toast = None,
            Hit::Answer(answer) => {
                if let Some(Card::Prompt(id)) = self.card {
                    app.answer_prompt(id, answer);
                }
            }
            Hit::Rail(R::StartEarlier | R::StartLater) => {
                app.board.rail.step_start(hit == Hit::Rail(R::StartEarlier));
                self.finish(app, false);
            }
            Hit::Rail(r @ (R::Input | R::StartTime)) => {
                self.finish(app, true);
                let rail = &mut app.board.rail;
                rail.expand();
                rail.typing = true;
                rail.typing_start = r == R::StartTime;
            }
            Hit::Rail(r) => {
                if app.board.rail.typing_start {
                    self.finish(app, true);
                }
                let action = app.board.rail.click(r);
                if !matches!(r, R::Pin | R::Header) {
                    app.board.rail.stop_typing();
                }
                if let Some(action) = action {
                    app.rail_action(action);
                }
            }
        }
    }

    fn event(&mut self, app: &mut AppState, event: Event, now: Instant) {
        match event {
            Event::Shortcut if app.board.rail.view.is_some() => {
                if app.board.rail.typing {
                    self.key(app, sel!(cancelOperation:));
                    return;
                }
                app.board.toast = None;
                let hidden = app.board.rail.prefs.hidden;
                if hidden {
                    app.board.rail.expand();
                }
                if app.board.current() == Some(Card::Rail) {
                    self.perform(app, Hit::Rail(R::Input));
                } else if hidden {
                    app.board.rail.collapse();
                }
            }
            Event::Key(key) => self.key(app, key),
            Event::Press(hit) => self.perform(app, hit),
            Event::Down(at) => {
                if self.motion.is_some()
                    || self.card != Some(Card::Rail)
                        && now.duration_since(self.changed) < edge::CLICK_GUARD
                {
                    return;
                }
                let Some(hit) = self.pointer(at).1 else {
                    return;
                };
                self.press = Some((hit, at));
                if matches!(hit, Hit::Rail(R::StartEarlier | R::StartLater)) {
                    self.finish(app, true);
                    let earlier = hit == Hit::Rail(R::StartEarlier);
                    app.board.rail.step_start(earlier);
                    self.repeat = Some((earlier, now + delay(edge::STEP_DELAY_MS)));
                }
            }
            Event::Drag(at) => {
                let Some((Hit::Rail(R::Grip), down)) = self.press else {
                    return;
                };
                if self.drag.is_none()
                    && (at.x - down.x).hypot(at.y - down.y) < edge::DRAG_START as f64
                {
                    return;
                }
                let Some(work) = self.screen(Some(at)) else {
                    return;
                };
                let frame = self.panel.frame();
                let offset = *self.drag.get_or_insert(frame.max().y - down.y);
                let top = (at.y + offset)
                    .max(work.min().y + frame.size.height)
                    .min(work.max().y);
                self.top = Some(top);
                self.anchor = Some(NSPoint::new(
                    work.max().x - 1.,
                    top - frame.size.height / 2.,
                ));
                NSCursor::closedHandCursor().set();
            }
            Event::Up(at) => {
                let press = self.press.take();
                if self.drag.take().is_some() {
                    if self.pointer(at).1 == Some(Hit::Rail(R::Grip)) {
                        NSCursor::openHandCursor().set();
                    } else {
                        NSCursor::arrowCursor().set();
                    }
                    if let Some(a) = self.anchor {
                        app.rail_action(RailAction::Moved(a.x as i32, a.y as i32));
                    }
                } else if self.repeat.take().is_some() {
                    self.finish(app, false);
                } else if let Some((hit, _)) = press {
                    if self.pointer(at).1 == Some(hit) {
                        self.perform(app, hit);
                    }
                }
            }
            Event::Scroll(rows)
                if self.card == Some(Card::Rail) && !app.board.rail.typing_start =>
            {
                app.board.rail.scroll(rows)
            }
            Event::Menu if self.card == Some(Card::Rail) => app.rail_action(RailAction::Menu),
            _ => {}
        }
    }

    pub fn tick(&mut self, app: &mut AppState) {
        let now = Instant::now();
        let elapsed = now
            .duration_since(std::mem::replace(&mut self.last_tick, now))
            .min(Duration::from_millis(1200));
        if self.card.is_none() && app.board.current().is_none() && EVENTS.with_borrow(Vec::is_empty)
        {
            return;
        }
        if self.editing == Some(false) && app.board.rail.typing {
            let query = self.field.stringValue().to_string();
            if self.query != query {
                self.query = query.clone();
                app.board.rail.set_query(query);
            }
        }
        for event in EVENTS.take() {
            self.event(app, event, now);
        }
        if self.editing.is_some() && app.board.rail.typing && !self.panel.isKeyWindow() {
            self.finish(app, true);
        }
        let (inside, hover) = self.pointer(NSEvent::mouseLocation());
        if !inside {
            app.board.age_toast(now, elapsed, self.card);
        }
        if self.card == Some(Card::Rail) {
            let rail = &mut app.board.rail;
            rail.age(elapsed, hover, inside);
            if inside {
                self.keyboard = None;
            }
            if let Some((earlier, next)) = &mut self.repeat {
                if now >= *next && self.press.map(|p| p.0) == hover {
                    rail.step_start(*earlier);
                    *next = now + delay(edge::STEP_REPEAT_MS);
                }
            }
            let close = rail.open
                && !inside
                && !rail.typing
                && !rail.pinned
                && self.press.is_none()
                && self.keyboard.is_none_or(|t| t <= now);
            let open = !rail.open && hover == Some(Hit::Rail(R::Pill));
            if (open || close) && self.motion.is_none() {
                let since = *self.dwell.get_or_insert(now);
                if now.duration_since(since)
                    >= delay(if open {
                        edge::RAIL_OPEN_MS
                    } else {
                        edge::RAIL_CLOSE_MS
                    })
                {
                    if open {
                        rail.expand();
                    } else {
                        rail.collapse();
                    }
                    self.dwell = None;
                }
            } else {
                self.dwell = None;
            }
        }
        self.show(app, now, hover);
        // The normal half-second timer suffices until the next tracking event.
        if self.motion.is_some() || self.drag.is_some() {
            wake(1. / 60.);
        } else if self.dwell.is_some() || self.repeat.is_some() || self.editing.is_some() {
            wake(0.025);
        }
    }
}

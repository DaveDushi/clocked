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
    MainThreadMarker, NSDate, NSNumber, NSObjectProtocol, NSPoint, NSRect, NSString, NSTimer,
};
use std::cell::{Cell, RefCell};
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
    #[ivars = Cell<bool>]
    struct Panel;
    impl Panel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_key(&self) -> bool {
            self.ivars().get()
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
            self.addCursorRect_cursor(self.bounds(), &cursor_for(Some(*self.ivars())));
        }
    }
);

fn cursor_for(hit: Option<Hit>) -> Retained<NSCursor> {
    match hit {
        Some(Hit::Rail(R::Grip)) => NSCursor::openHandCursor(),
        Some(Hit::Rail(R::Input)) => NSCursor::IBeamCursor(),
        Some(_) => NSCursor::pointingHandCursor(),
        None => NSCursor::arrowCursor(),
    }
}

/// macOS ignores cursor changes from an app that is not in front, and Clocked
/// never is while its rail is used. Only this private call lifts that.
fn allow_cursor_changes_in_background() {
    use std::ffi::{c_char, c_void};
    type Connection = unsafe extern "C" fn() -> i32;
    type SetProperty = unsafe extern "C" fn(i32, i32, *const c_void, *const c_void) -> i32;
    extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }
    const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
    unsafe {
        let connection = dlsym(RTLD_DEFAULT, c"_CGSDefaultConnection".as_ptr());
        let set = dlsym(RTLD_DEFAULT, c"CGSSetConnectionProperty".as_ptr());
        if connection.is_null() || set.is_null() {
            return;
        }
        let connection = std::mem::transmute::<*mut c_void, Connection>(connection)();
        let set = std::mem::transmute::<*mut c_void, SetProperty>(set);
        let key = NSString::from_str("SetsCursorInBackground");
        let yes = NSNumber::new_bool(true);
        set(
            connection,
            connection,
            Retained::as_ptr(&key).cast(),
            Retained::as_ptr(&yes).cast(),
        );
    }
}

impl Target {
    fn button(mtm: MainThreadMarker, hit: Hit, area: NSRect) -> Retained<Self> {
        let button: Retained<Self> = unsafe {
            let this = Self::alloc(mtm).set_ivars(hit);
            msg_send![super(this),initWithFrame:area]
        };
        button.setTransparent(true);
        button.setBordered(false);
        button.setRefusesFirstResponder(true);
        button.setAccessibilityRole(Some(unsafe { NSAccessibilityButtonRole }));
        button
    }
}

#[derive(Default)]
struct SurfaceState {
    scene: RefCell<Option<Scene>>,
    dragging: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "ClockedEdgeView"]
    #[ivars = SurfaceState]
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
        fn entered(&self, event: &NSEvent) {
            self.cursorUpdate(event);
            wake(0.);
        }
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _: &NSEvent) {
            if !self.ivars().dragging.get() {
                NSCursor::arrowCursor().set();
            }
            wake(0.);
        }
        #[unsafe(method(mouseMoved:))]
        fn moved(&self, event: &NSEvent) {
            self.cursorUpdate(event);
            wake(0.);
        }
        #[unsafe(method(cursorUpdate:))]
        fn update_cursor(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            if let Some(scene) = self.ivars().scene.borrow().as_ref() {
                let cursor = if self.ivars().dragging.get() {
                    NSCursor::closedHandCursor()
                } else if scene.field.is_some_and(|area| contains(area,p)) {
                    NSCursor::IBeamCursor()
                } else {
                    cursor_for(scene.hit(p))
                };
                cursor.set();
            }
        }
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }
        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) {
            if let Some(scene) = self.ivars().scene.borrow().as_ref() {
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

fn new_panel(mtm: MainThreadMarker) -> (Retained<Panel>, Retained<Surface>) {
    let frame = rect(0., 0., 38., 42.);
    let panel: Retained<Panel> = unsafe {
        let this = Panel::alloc(mtm).set_ivars(Cell::new(false));
        msg_send![
            super(this),
            initWithContentRect: frame,
            styleMask: NSWindowStyleMask::NonactivatingPanel,
            backing: NSBackingStoreType::Buffered,
            defer: false
        ]
    };
    panel.setFloatingPanel(true);
    panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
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
        let this = Surface::alloc(mtm).set_ivars(SurfaceState::default());
        msg_send![super(this),initWithFrame:frame]
    };
    // AppKit excludes CursorUpdate from ActiveAlways. Forward movement instead.
    let options = NSTrackingAreaOptions::ActiveAlways
        | NSTrackingAreaOptions::InVisibleRect
        | NSTrackingAreaOptions::MouseEnteredAndExited
        | NSTrackingAreaOptions::EnabledDuringMouseDrag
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
    panel.setContentView(Some(&surface));
    (panel, surface)
}

fn cards(board: &Board) -> (Option<Card>, Option<Card>) {
    match board.current() {
        tab @ Some(Card::Tab(_)) if board.rail.is_shown() => (Some(Card::Rail), tab),
        main => (main, None),
    }
}

fn beside(rail: NSRect, work: NSRect, size: objc2_foundation::NSSize) -> NSRect {
    let x = work.max().x - size.width;
    let above = rail.max().y + 6.;
    let below = rail.min().y - size.height - 6.;
    let (x, y) = if above + size.height <= work.max().y {
        (x, above)
    } else if below >= work.min().y {
        (x, below)
    } else {
        (rail.min().x - size.width - 6., work.max().y - size.height)
    };
    rect(x, y, size.width, size.height)
}

struct Tucked {
    panel: Retained<Panel>,
    surface: Retained<Surface>,
    dark: bool,
}

impl Tucked {
    fn new(mtm: MainThreadMarker, card: Card, dark: bool) -> Self {
        let (panel, surface) = new_panel(mtm);
        let scene = Scene::new(card, &Content::default(), dark, None);
        let (hit, area, label) = &scene.buttons[0];
        let button = Target::button(mtm, *hit, *area);
        button.setAccessibilityLabel(Some(&NSString::from_str(label)));
        panel.setTitle(&NSString::from_str(label));
        surface.addSubview(&button);
        *surface.ivars().scene.borrow_mut() = Some(scene);
        Self {
            panel,
            surface,
            dark,
        }
    }

    fn show(&mut self, rail: NSRect, work: NSRect, card: Card, dark: bool) {
        if self.dark != dark {
            self.dark = dark;
            *self.surface.ivars().scene.borrow_mut() =
                Some(Scene::new(card, &Content::default(), dark, None));
            self.surface.setNeedsDisplay(true);
        }
        let size = self.surface.ivars().scene.borrow().as_ref().unwrap().size;
        let frame = beside(rail, work, size);
        if self.panel.frame() != frame {
            self.panel.setFrame_display(frame, true);
        }
        if !self.panel.isVisible() {
            self.panel.orderFrontRegardless();
        }
    }
}

/// A press whose release never arrived ends after this long.
const LOST_RELEASE: Duration = Duration::from_millis(200);

struct Motion {
    from: NSRect,
    started: Instant,
    duration: Duration,
}

pub struct Edge {
    panel: Retained<Panel>,
    surface: Retained<Surface>,
    tucked: Option<Tucked>,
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
    had_key: bool,
    /// When the mouse button was first seen up during a press.
    lifted: Option<Instant>,
    query: String,
}

fn delay(ms: u32) -> Duration {
    Duration::from_millis(ms.into())
}

impl Edge {
    pub fn new(mtm: MainThreadMarker, anchor: Option<NSPoint>) -> Self {
        allow_cursor_changes_in_background();
        let (panel, surface) = new_panel(mtm);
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
            tucked: None,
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
            had_key: false,
            lifted: None,
            query: String::new(),
        }
    }

    fn pointer(&self, at: NSPoint) -> (bool, Option<Hit>) {
        if self
            .tucked
            .as_ref()
            .is_some_and(|tab| contains(tab.panel.frame(), at))
        {
            return (false, Some(Hit::Tab));
        }
        if self.card.is_none() || !contains(self.panel.frame(), at) {
            return (false, None);
        }
        let pt = self
            .surface
            .convertPoint_fromView(self.panel.convertPointFromScreen(at), None);
        let hit = self
            .surface
            .ivars()
            .scene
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
        let size = self.surface.ivars().scene.borrow().as_ref()?.size;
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
        // Keep a held button attached when the start field becomes a label.
        self.targets.retain(|b| {
            let keep = scene.buttons.iter().any(|(hit, ..)| hit == b.ivars());
            if !keep {
                b.removeFromSuperview();
            }
            keep
        });
        let mut above: Option<Retained<Target>> = None;
        for (hit, area, label) in scene.buttons.iter().rev() {
            let button = match self.targets.iter().find(|b| b.ivars() == hit) {
                Some(b) => b.clone(),
                None => {
                    let b = Target::button(self.panel.mtm(), *hit, *area);
                    self.surface.addSubview_positioned_relativeTo(
                        &b,
                        NSWindowOrderingMode::Below,
                        Some(match &above {
                            Some(previous) => previous,
                            None => &self.field,
                        }),
                    );
                    self.targets.push(b.clone());
                    b
                }
            };
            button.setFrame(*area);
            button.setAccessibilityLabel(Some(&NSString::from_str(label)));
            above = Some(button);
        }
        self.panel.invalidateCursorRectsForView(&self.surface);
    }

    fn edit(&mut self, board: &mut Board) {
        let rail = &mut board.rail;
        let frame = self
            .surface
            .ivars()
            .scene
            .borrow()
            .as_ref()
            .and_then(|s| s.field);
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
            self.panel.ivars().set(true);
            self.panel.makeKeyWindow();
            self.had_key = self.panel.isKeyWindow();
            self.panel.makeFirstResponder(Some(&self.field));
            unsafe {
                self.field.selectText(None);
            }
        } else if self.editing.take().is_some() {
            self.panel.ivars().set(false);
            self.had_key = false;
            self.panel.makeFirstResponder(None);
            self.field.setHidden(true);
            if self.panel.isKeyWindow() {
                self.panel.orderOut(None);
                if self.card.is_some() {
                    self.panel.orderFrontRegardless();
                }
            }
            rail.stop_typing();
            if rail.prefs.hidden && self.card != Some(Card::Rail) {
                rail.collapse();
            }
        }
    }

    fn show(&mut self, app: &mut AppState, now: Instant, hover: Option<Hit>) {
        let board = &mut app.board;
        let (main, tab) = cards(board);
        if tab.is_none() {
            if let Some(old) = self.tucked.take() {
                old.panel.orderOut(None);
            }
        }
        let Some(card) = main else {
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
            *self.surface.ivars().scene.borrow_mut() = Some(scene);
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
            }
            let new_size = self.surface.ivars().scene.borrow().as_ref().unwrap().size;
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
        if let Some(card) = tab {
            let Some(work) = self.screen(self.anchor) else {
                return;
            };
            self.tucked
                .get_or_insert_with(|| Tucked::new(self.panel.mtm(), card, dark))
                .show(target, work, card, dark);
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
                if cards(&app.board).0 == Some(Card::Rail) {
                    self.perform(app, Hit::Rail(R::Input));
                } else if hidden {
                    app.board.rail.collapse();
                }
            }
            Event::Key(key) => self.key(app, key),
            Event::Press(hit) => self.perform(app, hit),
            Event::Down(at) => {
                let Some(hit) = self.pointer(at).1 else {
                    return;
                };
                if !(hit == Hit::Tab && self.tucked.is_some())
                    && (self.motion.is_some()
                        || self.card != Some(Card::Rail)
                            && now.duration_since(self.changed) < edge::CLICK_GUARD)
                {
                    return;
                }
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
                self.surface.ivars().dragging.set(true);
                NSCursor::closedHandCursor().set();
            }
            Event::Up(at) => self.release(app, Some(at)),
            Event::Scroll(rows)
                if self.card == Some(Card::Rail) && !app.board.rail.typing_start =>
            {
                app.board.rail.scroll(rows)
            }
            Event::Menu if self.card == Some(Card::Rail) => app.rail_action(RailAction::Menu),
            _ => {}
        }
    }

    fn release(&mut self, app: &mut AppState, at: Option<NSPoint>) {
        let press = self.press.take();
        if self.drag.take().is_some() {
            self.surface.ivars().dragging.set(false);
            let at = at.unwrap_or_else(NSEvent::mouseLocation);
            cursor_for(self.pointer(at).1).set();
            if let Some(a) = self.anchor {
                app.rail_action(RailAction::Moved(a.x as i32, a.y as i32));
            }
        } else if self.repeat.take().is_some() {
            self.finish(app, false);
        } else if let (Some((hit, _)), Some(at)) = (press, at) {
            if self.pointer(at).1 == Some(hit) {
                self.perform(app, hit);
            }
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
        let holding = self.press.is_some() || self.drag.is_some() || self.repeat.is_some();
        if !holding || NSEvent::pressedMouseButtons() & 1 != 0 {
            self.lifted = None;
        }
        // The button is up before its event arrives, which a quick tap would lose.
        let lost = holding
            && NSEvent::pressedMouseButtons() & 1 == 0
            && now.duration_since(*self.lifted.get_or_insert(now)) >= LOST_RELEASE;
        if holding && (lost || self.card != cards(&app.board).0) {
            self.lifted = None;
            self.release(app, None);
        }
        if self.editing.is_some() && app.board.rail.typing {
            if self.panel.isKeyWindow() {
                self.had_key = true;
            } else if self.had_key {
                self.finish(app, true);
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{Prompt, PromptKind};
    use objc2_foundation::NSSize;

    #[test]
    fn tucked_question_coexists_with_a_visible_or_shortcut_opened_rail() {
        let mut board = Board::default();
        board.set_prompt(Some(Prompt {
            id: 4,
            kind: PromptKind::AfterHours {
                asked_at: chrono::Utc::now(),
                away: None,
            },
        }));
        board.tucked = true;
        let tab = Some(Card::Tab(4));
        assert_eq!(cards(&board), (tab, None));
        board.rail.set_view(Some(crate::projects::View {
            enabled: true,
            ..Default::default()
        }));
        assert_eq!(cards(&board), (Some(Card::Rail), tab));
        board.rail.prefs.hidden = true;
        assert_eq!(cards(&board), (tab, None));
        board.rail.expand();
        assert_eq!(cards(&board), (Some(Card::Rail), tab));
        board.tucked = false;
        assert_eq!(cards(&board), (Some(Card::Prompt(4)), None));
    }

    #[test]
    fn question_tab_clears_the_rail_at_both_screen_edges() {
        let work = rect(-1200., 40., 1200., 720.);
        let size = NSSize::new(32., 52.);
        for rail in [
            rect(-38., 40., 38., 90.),
            rect(-284., 460., 284., 300.),
            rect(-284., 40., 284., 720.),
        ] {
            let tab = beside(rail, work, size);
            assert!(tab.min().y >= work.min().y && tab.max().y <= work.max().y);
            assert!(tab.min().x >= work.min().x && tab.max().x <= work.max().x);
            assert!(
                tab.max().x < rail.min().x
                    || tab.max().y < rail.min().y
                    || tab.min().y > rail.max().y
            );
        }
    }
}

use super::*;
use objc2::Message;

fn inset(r: NSRect) -> NSRect {
    rect(
        r.origin.x + 1.,
        r.origin.y + 1.,
        r.size.width - 2.,
        r.size.height - 2.,
    )
}

fn fill(r: NSRect, radius: f64, rgb: u32) {
    color(rgb).setFill();
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, radius, radius).fill();
}

pub(super) struct Style {
    hit: Hit,
    p: Palette,
    on: bool,
}

define_class!(
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "ClockedSettingsButton"]
    #[ivars = Style]
    pub(super) struct Button;
    impl Button {
        #[unsafe(method(resetCursorRects))]
        fn cursors(&self) {
            if self.isEnabled() {
                self.addCursorRect_cursor(self.bounds(), &NSCursor::pointingHandCursor());
            }
        }
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts(&self) -> bool {
            self.isEnabled()
        }
        #[unsafe(method(canBecomeKeyView))]
        fn key_view(&self) -> bool {
            self.isEnabled()
        }
        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) {
            let Style { hit, p, on } = *self.ivars();
            let b = self.bounds();
            let w = b.size.width;
            let mut ink = p.text;
            let mut size = -13.;
            match hit {
                Hit::Autostart | Hit::Projects | Hit::Rail => {
                    fill(
                        rect(w - 38., 13., 38., 20.),
                        10.,
                        if on { AMBER } else { p.switch_off },
                    );
                    fill(
                        rect(w - if on { 17. } else { 35. }, 16., 14., 14.),
                        7.,
                        0xFFFFFF,
                    );
                    text(&self.title().to_string(), 13., p.text).drawAtPoint(NSPoint::new(0., 15.));
                    if hit == Hit::Rail {
                        text("⌃⌥P", 12., p.text_dim).drawAtPoint(NSPoint::new(62., 16.));
                    }
                }
                Hit::Tab(_) => {
                    if on {
                        fill(rect(8., 32., w - 16., 2.), 0., AMBER);
                    } else {
                        ink = p.text_dim;
                        size = 13.;
                    }
                }
                Hit::Save => {
                    fill(b, 7., AMBER);
                    ink = INK;
                }
                Hit::Cancel | Hit::SignIn => {
                    fill(b, 7., p.border);
                    fill(inset(b), 6., p.button);
                }
                Hit::Step(..) => size = 19.,
                _ if on => {
                    fill(b, 15., AMBER);
                    ink = INK;
                }
                _ => {
                    fill(b, 15., p.input_border);
                    fill(inset(b), 14., p.card);
                    ink = p.text_dim;
                    size = 13.;
                }
            }
            if !matches!(
                hit,
                Hit::Autostart | Hit::Projects | Hit::Rail
            ) {
                let title = text(&self.title().to_string(), size, ink);
                let s = title.size();
                title.drawAtPoint(NSPoint::new(
                    ((w - s.width) / 2.).round(),
                    (b.mid().y - s.height / 2.).round(),
                ));
            }
            if self.isHighlighted() {
                NSColor::colorWithWhite_alpha(0., 0.09).setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(b, 7., 7.).fill();
            }
        }
    }
);

impl Button {
    pub(super) fn hit(&self) -> Hit {
        self.ivars().hit
    }
}

struct Background {
    p: Palette,
    tab: Tab,
    connected: bool,
    logo: Retained<NSImage>,
}
define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "ClockedSettingsPage"]
    #[ivars = Background]
    struct Page;
    impl Page {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }
        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) {
            let bg = self.ivars();
            let p = bg.p;
            fill(self.bounds(), 0., p.window);
            unsafe {
                bg.logo
                    .drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                        rect(45., 15., 24., 24.),
                        NSRect::ZERO,
                        NSCompositingOperation::SourceOver,
                        1.,
                        true,
                        None,
                    );
            }
            for y in [87., 284.] {
                fill(rect(0., y, 420., 1.), 0., p.border);
            }
            for y in [138., 184., 230.] {
                if y < 230. || bg.tab == Tab::Projects {
                    fill(rect(20., y, 380., 1.), 0., p.border);
                }
            }
            let field = |x, y, w| {
                let r = rect(x, y, w, 32.);
                fill(r, 7., p.input_border);
                fill(inset(r), 6., p.input);
            };
            match bg.tab {
                Tab::General | Tab::Hours => {
                    let y = if bg.tab == Tab::Hours { 99. } else { 145. };
                    field(250., y, 150.);
                    for x in [332., 366.] {
                        fill(rect(x, y + 7., 1., 18.), 0., p.input_border);
                    }
                    if bg.tab == Tab::Hours {
                        field(142., 145., 116.);
                        field(284., 145., 116.);
                    }
                }
                Tab::Account => {
                    field(110., 145., 290.);
                    field(110., 191., 290.);
                    if bg.connected {
                        fill(rect(20., 95., 101., 22.), 11., p.connected.0);
                    }
                }
                Tab::Projects => {}
            }
        }
    }
);

struct Layout<'a> {
    window: &'a Window,
    page: Retained<Page>,
    keys: Vec<Retained<NSView>>,
    focus: Option<Hit>,
    selected: Option<Retained<Button>>,
}

impl Layout<'_> {
    fn label(&self, r: NSRect, value: &str, size: f64, ink: u32) {
        let label =
            NSTextField::labelWithAttributedString(&text(value, size, ink), self.window.mtm());
        label.setFrame(r);
        self.page.addSubview(&label);
    }
    fn row(&self, y: f64, value: &str) {
        self.label(
            rect(18., y + 15., 130., 20.),
            value,
            13.,
            self.page.ivars().p.text,
        );
    }
    fn button(&mut self, r: NSRect, hit: Hit, title: &str) {
        let f = self.window.ivars();
        let choice = f.switches.get().get(hit);
        let on = choice.unwrap_or(hit == Hit::Tab(f.tab.get()));
        let style = Style {
            hit,
            p: self.page.ivars().p,
            on,
        };
        let b: Retained<Button> = unsafe {
            let this = Button::alloc(self.window.mtm()).set_ivars(style);
            msg_send![super(this),initWithFrame:r]
        };
        b.setBordered(false);
        b.setTitle(&NSString::from_str(title));
        let name = match hit {
            Hit::Step(amount, up) => {
                let label = if amount == Amount::DailyGoal {
                    "daily goal"
                } else {
                    "idle timeout"
                };
                let value = f.schedule.get().label(Hit::Stepper(amount), false).0;
                format!(
                    "{} {label}, {value}",
                    if up { "Increase" } else { "Decrease" }
                )
            }
            Hit::Theme(_) => format!("Colors, {title}"),
            Hit::RailRing(_) => format!("Ring on rail, {title}"),
            Hit::RailName(_) => format!("Project name, {title}"),
            Hit::Tab(_) => format!("{title} tab"),
            _ => title.into(),
        };
        b.setAccessibilityLabel(Some(&NSString::from_str(&name)));
        if choice.is_some() || matches!(hit, Hit::Tab(_)) {
            b.setButtonType(NSButtonType::PushOnPushOff);
            b.setState(on as isize);
            b.setAccessibilityRole(Some(unsafe {
                match hit {
                    Hit::Tab(_) | Hit::Theme(_) | Hit::RailRing(_) | Hit::RailName(_) => {
                        NSAccessibilityRadioButtonRole
                    }
                    _ => NSAccessibilityCheckBoxRole,
                }
            }));
        }
        unsafe {
            b.setTarget(Some(self.window));
            b.setAction(Some(sel!(choose:)));
        }
        self.page.addSubview(&b);
        if matches!(hit, Hit::Day(_)) && f.managed.get() {
            b.setEnabled(false);
            return;
        }
        if self.focus == Some(hit) {
            self.selected = Some(b.clone());
        }
        self.keys.push(NSView::retain(&b));
    }

    fn field(&mut self, field: &NSTextField, r: NSRect, label: &str) {
        field.setFrame(r);
        field.setBordered(false);
        field.setBezeled(false);
        field.setDrawsBackground(false);
        field.setUsesSingleLineMode(true);
        field.setFont(Some(&NSFont::systemFontOfSize(13.)));
        field.setTextColor(Some(&color(self.page.ivars().p.text)));
        field.setAccessibilityLabel(Some(&NSString::from_str(label)));
        self.page.addSubview(field);
        if field.isEditable() {
            self.keys.push(NSView::retain(field));
        }
    }
    fn stepper(&mut self, amount: Amount, y: f64) {
        let p = self.page.ivars().p;
        let (value, off) = self
            .window
            .ivars()
            .schedule
            .get()
            .label(Hit::Stepper(amount), false);
        self.label(
            rect(258., y + 15., 74., 20.),
            &value,
            13.,
            if off { p.text_dim } else { p.text },
        );
        for (x, up, label) in [(332., false, "−"), (366., true, "+")] {
            self.button(rect(x, y + 7., 34., 32.), Hit::Step(amount, up), label);
        }
    }

    fn content(&mut self) {
        let f = self.window.ivars();
        let p = self.page.ivars().p;
        self.label(rect(77., 15., 200., 25.), "Settings", -18., p.text);
        let mut x = 10.;
        for (tab, title, width) in TABS {
            self.button(rect(x, 54., width as f64, 34.), Hit::Tab(tab), title);
            x += width as f64;
        }
        match f.tab.get() {
            Tab::General => {
                self.button(rect(20., 92., 380., 46.), Hit::Autostart, "Start at login");
                self.row(138., "Idle after");
                self.stepper(Amount::IdleTimeout, 138.);
                self.row(184., "Colors");
                for (i, title) in ["Mac", "Light", "Dark"].into_iter().enumerate() {
                    self.button(
                        rect(202. + i as f64 * 68., 192., 62., 30.),
                        Hit::Theme(i),
                        title,
                    );
                }
            }
            Tab::Hours => {
                self.row(92., "Daily goal");
                self.stepper(Amount::DailyGoal, 92.);
                self.row(138., "Work hours");
                for (i, label) in TIME_LABELS.into_iter().enumerate() {
                    self.field(
                        &f.times[i],
                        rect(150. + i as f64 * 142., 153., 100., 20.),
                        label,
                    );
                }
                self.label(rect(262., 153., 23., 20.), "to", 13., p.text);
                self.row(184., "Work days");
                if f.managed.get() {
                    self.label(
                        rect(108., 199., 272., 20.),
                        "Your team sets hours and days",
                        12.,
                        p.text_dim,
                    );
                }
                for (i, title) in DAYS.into_iter().enumerate() {
                    self.button(
                        rect(20. + i as f64 * 55., 226., 50., 30.),
                        Hit::Day(i),
                        title,
                    );
                }
            }
            Tab::Projects => {
                for (y, hit, title) in [
                    (92., Hit::Projects, "Projects"),
                    (138., Hit::Rail, "Side rail"),
                ] {
                    self.button(rect(20., y, 380., 46.), hit, title);
                }
                self.label(rect(18., 199., 106., 20.), "Ring on rail", 13., p.text);
                for (i, (x, width, title)) in [
                    (130., 56., "Hour"),
                    (192., 84., "+ Seconds"),
                    (282., 66., "+ Goal"),
                    (354., 46., "Off"),
                ]
                .into_iter()
                .enumerate()
                {
                    self.button(rect(x, 192., width, 30.), Hit::RailRing(i), title);
                }
                self.row(230., "Project name");
                for (i, (x, width, title)) in [
                    (158., 74., "Always"),
                    (238., 90., "On switch"),
                    (334., 66., "Never"),
                ]
                .into_iter()
                .enumerate()
                {
                    self.button(rect(x, 238., width, 30.), Hit::RailName(i), title);
                }
            }
            Tab::Account => {
                let connected = f.connected.get();
                self.label(
                    rect(26., 98., 200., 19.),
                    if connected {
                        "● Connected"
                    } else {
                        "Not connected"
                    },
                    -12.,
                    if connected { p.connected.1 } else { p.text_dim },
                );
                f.identity.setFrame(rect(18., 119., 260., 18.));
                f.identity.setFont(Some(&NSFont::systemFontOfSize(11.)));
                f.identity.setTextColor(Some(&color(p.text)));
                f.identity.setUsesSingleLineMode(true);
                self.page.addSubview(&f.identity);
                self.button(
                    rect(286., 99., 114., 32.),
                    Hit::SignIn,
                    if connected {
                        "Sign in again"
                    } else {
                        "Sign in"
                    },
                );
                self.row(138., "Server");
                self.field(&f.server, rect(118., 153., 274., 20.), "Server");
                self.row(184., "Sync token");
                self.field(&f.token, rect(118., 199., 274., 20.), "Sync token");
                self.label(
                    rect(108., 234., 290., 20.),
                    if connected {
                        "Leave blank to keep"
                    } else {
                        "Paste a clk_… token from the website"
                    },
                    11.,
                    p.text_dim,
                );
            }
        }
        self.label(rect(18., 307., 178., 24.), f.error.get(), -12., p.text);
        self.button(rect(200., 298., 96., 32.), Hit::Cancel, "Cancel");
        self.button(rect(304., 298., 96., 32.), Hit::Save, "Save");
    }
}

impl Window {
    pub(super) fn layout_page(&self, focus: Option<Hit>) {
        let f = self.ivars();
        let appearance = match f.switches.get().theme {
            1 => NSAppearance::appearanceNamed(unsafe { NSAppearanceNameAqua }),
            2 => NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }),
            _ => None,
        };
        self.setAppearance(appearance.as_deref());
        let dark = self
            .effectiveAppearance()
            .name()
            .to_string()
            .contains("Dark");
        let bg = Background {
            p: Palette::new(dark),
            tab: f.tab.get(),
            connected: f.connected.get(),
            logo: runloop::clock_image(24, None),
        };
        let page: Retained<Page> = unsafe {
            let this = Page::alloc(self.mtm()).set_ivars(bg);
            msg_send![super(this),initWithFrame:rect(0.,0.,420.,344.)]
        };
        let mut layout = Layout {
            window: self,
            page,
            keys: vec![],
            focus,
            selected: None,
        };
        layout.content();
        self.setContentView(Some(&layout.page));
        for (i, view) in layout.keys.iter().enumerate() {
            unsafe {
                view.setNextKeyView(Some(&layout.keys[(i + 1) % layout.keys.len()]));
            }
        }
        if let Some(b) = layout.selected {
            self.makeFirstResponder(Some(&b));
        }
    }
}

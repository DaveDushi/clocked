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
    clock_in: ClockIn,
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
            for y in separators(bg.tab, bg.clock_in) {
                fill(rect(20., *y, 380., 1.), 0., p.border);
            }
            let field = |x, y, w| {
                let r = rect(x, y, w, 32.);
                fill(r, 7., p.input_border);
                fill(inset(r), 6., p.input);
            };
            let stepper = |y| {
                field(250., y, 150.);
                for x in [332., 366.] {
                    fill(rect(x, y + 7., 1., 18.), 0., p.input_border);
                }
            };
            match bg.tab {
                Tab::General => stepper(145.),
                Tab::Hours => {
                    for (hit, r) in hours_controls(bg.clock_in) {
                        match hit {
                            Hit::Stepper(_) => stepper(r.origin.y),
                            Hit::Time(_) => field(r.origin.x, r.origin.y, r.size.width),
                            _ => {}
                        }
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

/// The tops of the 46-point rows.
const ROWS: [f64; 4] = [92., 138., 184., 230.];

/// The lines between the rows of `tab`.
fn separators(tab: Tab, clock_in: ClockIn) -> &'static [f64] {
    match (tab, clock_in) {
        // None between the Manual choice and its hint.
        (Tab::Hours, ClockIn::Manual) => &ROWS[2..3],
        (Tab::Hours | Tab::Projects, _) => &ROWS[1..],
        (Tab::General | Tab::Account, _) => &ROWS[1..3],
    }
}

/// The controls of the Hours tab in keyboard order, with the frames painted
/// around the ones that have something to fill in.
fn hours_controls(clock_in: ClockIn) -> Vec<(Hit, NSRect)> {
    let mut controls: Vec<_> = CLOCK_IN
        .into_iter()
        .zip([(240., 84.), (330., 70.)])
        .map(|((mode, _), (x, w))| (Hit::ClockIn(mode), rect(x, ROWS[0] + 8., w, 30.)))
        .collect();
    let manual = clock_in == ClockIn::Manual;
    let goal = ROWS[if manual { 2 } else { 1 }];
    controls.push((
        Hit::Stepper(Amount::DailyGoal),
        rect(250., goal + 7., 150., 32.),
    ));
    if !manual {
        for (i, x) in [142., 284.].into_iter().enumerate() {
            controls.push((Hit::Time(i), rect(x, ROWS[2] + 7., 116., 32.)));
        }
        for i in 0..DAYS.len() {
            let x = 124. + i as f64 * 40.;
            controls.push((Hit::Day(i), rect(x, ROWS[3] + 8., 36., 30.)));
        }
    }
    controls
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
    /// A row whose value a team sets.
    fn team_row(&self, y: f64, value: &str) {
        let p = self.page.ivars().p;
        self.label(rect(18., y + 6., 104., 20.), value, 13., p.text);
        self.label(rect(18., y + 24., 104., 16.), TEAM_HINT, 11., p.text_dim);
    }

    fn hours(&mut self, clock_in: ClockIn) {
        let f = self.window.ivars();
        let p = self.page.ivars().p;
        self.row(ROWS[0], "Clock in");
        if clock_in == ClockIn::Manual {
            for (line, y) in MANUAL_HINT.into_iter().zip([ROWS[1], ROWS[1] + 18.]) {
                self.label(rect(18., y, 384., 18.), line, 12., p.text_dim);
            }
        } else {
            for (y, title) in [(ROWS[2], "Work hours"), (ROWS[3], "Work days")] {
                if f.managed.get() {
                    self.team_row(y, title);
                } else {
                    self.row(y, title);
                }
            }
            self.label(rect(262., ROWS[2] + 15., 23., 20.), "to", 13., p.text);
        }
        for (hit, r) in hours_controls(clock_in) {
            match hit {
                Hit::ClockIn(mode) => {
                    let title = CLOCK_IN.iter().find(|(m, _)| *m == mode);
                    self.button(r, hit, title.map_or("", |(_, title)| title));
                }
                Hit::Stepper(amount) => {
                    let y = r.origin.y - 7.;
                    self.row(y, "Daily goal");
                    self.stepper(amount, y);
                }
                Hit::Time(i) => {
                    let text = rect(r.origin.x + 8., r.origin.y + 8., 100., 20.);
                    self.field(&f.times[i], text, TIME_LABELS[i]);
                }
                Hit::Day(i) => self.button(r, hit, DAYS[i]),
                _ => {}
            }
        }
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
            Hit::ClockIn(_) => format!("Clock in, {title}"),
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
                    Hit::Tab(_)
                    | Hit::ClockIn(_)
                    | Hit::Theme(_)
                    | Hit::RailRing(_)
                    | Hit::RailName(_) => NSAccessibilityRadioButtonRole,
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
            Tab::Hours => self.hours(f.switches.get().clock_in),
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
            clock_in: f.switches.get().clock_in,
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

#[cfg(test)]
mod tests {
    use super::*;

    const MODES: [ClockIn; 2] = [ClockIn::Automatic, ClockIn::Manual];

    fn bottom(r: NSRect) -> f64 {
        r.origin.y + r.size.height
    }

    fn right(r: NSRect) -> f64 {
        r.origin.x + r.size.width
    }

    #[test]
    fn hours_controls_fit_and_never_overlap() {
        for mode in MODES {
            let controls = hours_controls(mode);
            for (i, (hit, a)) in controls.iter().enumerate() {
                assert!(a.origin.x >= 20. && right(*a) <= 400., "{hit:?}");
                assert!(a.origin.y >= 88. && bottom(*a) <= 280., "{hit:?}");
                for (other, b) in &controls[i + 1..] {
                    let apart = right(*a) <= b.origin.x
                        || right(*b) <= a.origin.x
                        || bottom(*a) <= b.origin.y
                        || bottom(*b) <= a.origin.y;
                    assert!(apart, "{mode:?}: {hit:?} and {other:?}");
                }
                for y in separators(Tab::Hours, mode) {
                    assert!(bottom(*a) <= *y || a.origin.y > *y, "{hit:?} over {y}");
                }
            }
        }
    }

    #[test]
    fn hours_tab_goes_through_the_choice_first() {
        let hits = |mode| -> Vec<Hit> { hours_controls(mode).iter().map(|c| c.0).collect() };
        let mut expected = MODES.map(Hit::ClockIn).to_vec();
        expected.push(Hit::Stepper(Amount::DailyGoal));
        assert_eq!(hits(ClockIn::Manual), expected);
        expected.extend([Hit::Time(0), Hit::Time(1)]);
        expected.extend((0..DAYS.len()).map(Hit::Day));
        assert_eq!(hits(ClockIn::Automatic), expected);
    }

    #[test]
    fn hours_choices_are_backed_by_state() {
        for mode in MODES {
            for (hit, _) in hours_controls(mode) {
                let choice = matches!(hit, Hit::ClockIn(_) | Hit::Day(_));
                assert_eq!(Switches::default().get(hit).is_some(), choice, "{hit:?}");
            }
        }
    }
}

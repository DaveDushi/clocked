use crate::edge::{
    rail::{self, RailHit as R},
    Card, Content, Corner, Hit,
};
use crate::palette::{blend, Palette, AMBER, GREEN, INK};
use objc2::{rc::Retained, runtime::AnyObject, AnyThread};
use objc2_app_kit::*;
use objc2_foundation::{
    NSAffineTransform, NSAttributedString, NSDictionary, NSPoint, NSRect, NSSize, NSString,
};

pub fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

pub fn color(rgb: u32) -> Retained<NSColor> {
    let c = |shift: u32| ((rgb >> shift) & 255) as f64 / 255.;
    NSColor::colorWithSRGBRed_green_blue_alpha(c(16), c(8), c(0), 1.)
}

pub(super) fn text(label: &str, size: f64, ink: u32) -> Retained<NSAttributedString> {
    let font = NSFont::systemFontOfSize_weight(size.abs(), if size < 0. { 0.3 } else { 0. });
    with_font(label, &font, ink)
}

pub(super) fn with_font(label: &str, font: &NSFont, ink: u32) -> Retained<NSAttributedString> {
    unsafe {
        let attrs = NSDictionary::<NSString, AnyObject>::from_slices(
            &[NSFontAttributeName, NSForegroundColorAttributeName],
            &[font, &color(ink)],
        );
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(label),
            Some(&attrs),
        )
    }
}

enum Mark {
    Path(Retained<NSBezierPath>, u32, bool),
    Label(Retained<NSAttributedString>, NSPoint, bool),
}

pub struct Scene {
    pub size: NSSize,
    pub buttons: Vec<(Hit, NSRect, String)>,
    pub field: Option<NSRect>,
    pub title: String,
    marks: Vec<Mark>,
    p: Palette,
    hover: Option<Hit>,
}

impl Scene {
    pub(super) fn blank(dark: bool) -> Self {
        Self {
            size: NSSize::ZERO,
            buttons: vec![],
            field: None,
            title: String::new(),
            marks: vec![],
            p: Palette::new(dark),
            hover: None,
        }
    }

    pub(super) fn play(&mut self, x: f64, y: f64, ink: u32) {
        let path = NSBezierPath::bezierPath();
        path.moveToPoint(NSPoint::new(x, y));
        path.lineToPoint(NSPoint::new(x + 10., y + 6.));
        path.lineToPoint(NSPoint::new(x, y + 12.));
        path.closePath();
        self.marks.push(Mark::Path(path, ink, false));
    }

    pub(super) fn at(&mut self, value: Retained<NSAttributedString>, x: f64, y: f64) {
        self.marks
            .push(Mark::Label(value, NSPoint::new(x, y), false));
    }

    pub fn new(card: Card, content: &Content, dark: bool, hover: Option<Hit>) -> Self {
        let mut s = Self::blank(dark);
        s.title = content.title.clone();
        s.hover = hover;
        match &content.rail {
            Some(rail::Content::Open(open)) => s.open(&open.0),
            Some(rail::Content::Pill {
                minutes,
                inner,
                name,
                grey,
            }) => s.pill(*minutes, *inner, name.as_deref(), *grey),
            Some(rail::Content::Peek { name, color }) => {
                s.size = NSSize::new(320., 48.);
                s.dot(17., 24., 9., *color);
                s.title = format!("Still on {name}?");
                s.label(
                    &s.title.clone(),
                    rect(30., 0., 150., 48.),
                    -13.,
                    s.p.text,
                    false,
                );
                s.button(Hit::Rail(R::PeekYes), "Yes", rect(186., 7., 48., 34.), true);
                s.button(
                    Hit::Rail(R::PeekSwitch),
                    "Switch…",
                    rect(240., 7., 72., 34.),
                    false,
                );
            }
            None if matches!(card, Card::Tab(_)) => {
                s.size = NSSize::new(32., 52.);
                let area = rect(0., 0., 32., 52.);
                s.label("?", area, -20., s.p.accent, true);
                s.target(Hit::Tab, area, "Show question");
            }
            None => s.message(content, card == Card::IdleWarning),
        }
        s
    }

    pub fn draw(&self, bounds: NSRect) {
        let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, 11., 11.);
        color(self.p.card).setFill();
        path.fill();
        path.addClip();
        color(self.p.border).setStroke();
        path.setLineWidth(1.5);
        path.stroke();
        self.draw_marks();
    }

    pub(super) fn draw_marks(&self) {
        for mark in &self.marks {
            match mark {
                Mark::Path(path, rgb, stroke) => {
                    color(*rgb).set();
                    if *stroke {
                        path.stroke();
                    } else {
                        path.fill();
                    }
                }
                Mark::Label(label, at, false) => label.drawAtPoint(*at),
                Mark::Label(label, at, true) => {
                    NSGraphicsContext::saveGraphicsState_class();
                    let transform = NSAffineTransform::transform();
                    transform.translateXBy_yBy(at.x, at.y);
                    transform.rotateByDegrees(90.);
                    transform.concat();
                    label.drawAtPoint(NSPoint::ZERO);
                    NSGraphicsContext::restoreGraphicsState_class();
                }
            }
        }
    }

    pub fn hit(&self, at: NSPoint) -> Option<Hit> {
        self.buttons
            .iter()
            .rev()
            .find(|(_, r, _)| contains(*r, at))
            .map(|e| e.0)
    }

    fn target(&mut self, hit: Hit, area: NSRect, label: &str) {
        self.buttons.push((hit, area, label.into()));
    }

    pub(super) fn fill(&mut self, r: NSRect, radius: f64, rgb: u32) {
        self.marks.push(Mark::Path(
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, radius, radius),
            rgb,
            false,
        ));
    }

    pub(super) fn dot(&mut self, x: f64, y: f64, d: f64, rgb: u32) {
        self.fill(rect(x - d / 2., y - d / 2., d, d), d / 2., rgb);
    }

    pub(super) fn line(&mut self, points: &[(f64, f64)], width: f64, rgb: u32) {
        let path = NSBezierPath::bezierPath();
        path.moveToPoint(NSPoint::new(points[0].0, points[0].1));
        for &(x, y) in &points[1..] {
            path.lineToPoint(NSPoint::new(x, y));
        }
        path.setLineWidth(width);
        self.marks.push(Mark::Path(path, rgb, true));
    }

    pub(super) fn label(&mut self, label: &str, r: NSRect, size: f64, ink: u32, center: bool) {
        let mut value = text(label, size, ink);
        if !label.is_empty() && value.size().width > r.size.width {
            let ends: Vec<_> = label.char_indices().map(|(i, _)| i).collect();
            let count = ends.partition_point(|&i| {
                text(&format!("{}…", &label[..i]), size, ink).size().width <= r.size.width
            });
            let end = ends[count.saturating_sub(1)];
            value = text(&format!("{}…", &label[..end]), size, ink);
        }
        let x = if center {
            r.mid().x - value.size().width / 2.
        } else {
            r.origin.x
        };
        let y = r.mid().y - value.size().height / 2.;
        self.marks.push(Mark::Label(
            value,
            NSPoint::new(x.round(), y.round()),
            false,
        ));
    }

    fn button(&mut self, hit: Hit, label: &str, r: NSRect, primary: bool) {
        let p = self.p;
        let mut bg = if primary { AMBER } else { p.hover };
        if self.hover == Some(hit) {
            bg = blend(bg, p.lift, 0.1);
        }
        self.fill(r, 7., bg);
        self.label(label, r, -12.5, if primary { INK } else { p.text }, true);
        self.target(hit, r, label);
    }

    fn clock(&mut self, x: f64, y: f64, grey: bool) {
        let c = if grey { self.p.text_dim } else { AMBER };
        self.dot(x, y, 18., c);
        self.dot(x, y, 15., INK);
        self.line(&[(x, y - 6.), (x, y), (x + 3., y + 4.)], 1.5, c);
    }

    fn message(&mut self, c: &Content, idle: bool) {
        let p = self.p;
        self.clock(25., 26., false);
        let ink = if idle { p.accent } else { p.text };
        self.label(&c.title, rect(44., 10., 276., 32.), -14.5, ink, false);
        if let Some(corner) = c.corner {
            let (symbol, label) = if corner == Corner::Tuck {
                ("−", "Tuck question")
            } else {
                ("×", "Close")
            };
            let r = rect(324., 10., 28., 28.);
            if self.hover == Some(Hit::Corner(corner)) {
                self.fill(r, 6., p.hover);
            }
            self.label(symbol, r, 19., p.text_dim, true);
            self.target(Hit::Corner(corner), r, label);
        }
        let mut y = 50.;
        if !c.body.is_empty() {
            let mut line = String::new();
            for ch in c.body.chars() {
                if ch == '\n' || text(&format!("{line}{ch}"), 13., p.text_dim).size().width > 326. {
                    let split = if ch == '\n' {
                        line.len()
                    } else {
                        line.rfind(' ').unwrap_or(line.len())
                    };
                    let rest = line.split_off(split);
                    self.label(&line, rect(16., y - 7., 328., 18.), 13., p.text_dim, false);
                    y += 18.;
                    line = rest.trim_start().into();
                }
                if ch != '\n' {
                    line.push(ch);
                }
            }
            self.label(&line, rect(16., y - 7., 328., 18.), 13., p.text_dim, false);
            y += 11.;
            self.title = format!("{}. {}", c.title, c.body);
        }
        let n = c.options.len();
        if n > 0 {
            let widths: Vec<_> = c
                .options
                .iter()
                .map(|(_, s)| text(s, -12.5, INK).size().width.ceil() + 10.)
                .collect();
            let spare = 328. - widths.iter().sum::<f64>() - 8. * (n - 1) as f64;
            let mut x = 16.;
            for (i, (answer, label)) in c.options.iter().enumerate() {
                let w = if spare < 0. {
                    328.
                } else {
                    widths[i] + spare / n as f64
                };
                self.button(Hit::Answer(*answer), label, rect(x, y, w, 34.), i == 0);
                if spare < 0. {
                    y += 42.;
                } else {
                    x += w + 8.;
                }
            }
            y += if spare < 0. { -8. } else { 34. };
        }
        self.size = NSSize::new(
            360.,
            if n == 0 && c.body.is_empty() {
                52.
            } else {
                y + 16.
            },
        );
    }

    fn pill(
        &mut self,
        minutes: Option<i64>,
        inner: Option<rail::Inner>,
        name: Option<&str>,
        grey: bool,
    ) {
        let p = self.p;
        let ink = if grey { p.text_dim } else { p.text };
        let mut h = 42.;
        if let Some(name) = name {
            self.label(name, rect(0., 0., 100., 18.), -12.5, ink, false);
            if let Some(Mark::Label(value, pt, turned)) = self.marks.last_mut() {
                *turned = true;
                *pt = NSPoint::new(19. + value.size().height / 2., 40.);
                h = 48. + value.size().width.ceil();
            }
        }
        if let Some(m) = minutes {
            let hour = (m % 60) as f64 / 60.;
            let (radius, size) = if inner.is_some() {
                (13., -10.5)
            } else {
                (11., -11.5)
            };
            let mut arcs = vec![(radius, 2.5, 1., p.track), (radius, 2.5, hour, GREEN)];
            if let Some(inner) = inner {
                arcs.push((9.3, 2., 1., p.track));
                arcs.push((9.3, 2., inner.turn() as f64, inner.color()));
            }
            for (radius, line, turn, rgb) in arcs {
                if turn == 0. || (grey && rgb != p.track) {
                    continue;
                }
                let path = NSBezierPath::bezierPath();
                path.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(
                    NSPoint::new(19., 21.),
                    radius,
                    -90.,
                    -90. + 360. * turn,
                    false,
                );
                path.setLineWidth(line);
                self.marks.push(Mark::Path(path, rgb, true));
            }
            self.label(
                &(m / 60).to_string(),
                rect(8., 10., 22., 22.),
                size,
                ink,
                true,
            );
        } else {
            self.clock(19., 21., grey);
        }
        self.size = NSSize::new(38., h);
        let duration = minutes
            .map(|m| crate::desktop::format_duration(m * 60))
            .unwrap_or_default();
        self.target(
            Hit::Rail(R::Pill),
            rect(0., 0., 38., h),
            &format!("Projects, {} {duration}", name.unwrap_or("")),
        );
    }

    fn open(&mut self, o: &rail::Open) {
        let p = self.p;
        self.title = format!("{}, {}", o.title, rail::status(o));
        self.target(Hit::Rail(R::Grip), rect(5., 4., 22., 32.), "Move side rail");
        for x in [13.5, 18.5] {
            for y in [15., 20., 25.] {
                self.dot(x, y, 2.6, blend(p.text_dim, p.card, 0.35));
            }
        }
        let status = rail::status(o);
        let x = 244. - text(&status, 12., p.text_dim).size().width.ceil();
        let heading = rect(30., 0., x - 58., 40.);
        self.label(&rail::heading(o), heading, 12., p.text_dim, false);
        if o.several_scopes {
            self.target(Hit::Rail(R::Header), heading, &o.title);
        }
        self.label(&status, rect(x, 0., 245. - x, 40.), 12., p.text_dim, false);
        for (hit, r, label) in [
            (
                R::Pause,
                rect(x - 27., 7., 26., 26.),
                if o.manual {
                    if o.tracking {
                        "Clock out"
                    } else {
                        "Clock in"
                    }
                } else if o.tracking {
                    "Pause tracking"
                } else {
                    "Resume tracking"
                },
            ),
            (
                R::Pin,
                rect(249., 7., 26., 26.),
                if o.pinned { "Unpin" } else { "Pin" },
            ),
        ] {
            if self.hover == Some(Hit::Rail(hit)) {
                self.fill(r, 5., p.hover);
            }
            self.target(Hit::Rail(hit), r, label);
        }
        if o.tracking {
            for dx in [-18., -13.] {
                self.fill(rect(x + dx, 15., 3., 10.), 1., GREEN);
            }
        } else {
            self.label("▶", rect(x - 27., 7., 26., 26.), 12., p.accent, true);
        }
        let pin = if o.pinned { p.accent } else { p.text_dim };
        self.line(
            &[
                (259., 13.),
                (265., 13.),
                (264., 13.),
                (264., 18.),
                (267., 21.),
                (257., 21.),
                (260., 18.),
                (260., 13.),
            ],
            1.3,
            pin,
        );
        self.line(&[(262., 21.), (262., 26.)], 1.3, pin);
        if o.rows.is_empty() {
            self.label(o.note, rect(10., 40., 264., 36.), 12., p.text_dim, true);
        }
        for (i, row) in o.rows.iter().enumerate() {
            self.row(o, i, 40. + 36. * i as f64, Some(row));
        }
        let y = 40. + 36. * o.slots as f64;
        if o.count > o.slots {
            let unit = (y - 40.) / o.count as f64;
            self.fill(
                rect(280., 40. + unit * o.first as f64, 2., unit * o.slots as f64),
                1.,
                p.track,
            );
        }
        self.fill(rect(15., y + 4., 254., 1.), 0., p.divider);
        self.row(o, o.slots, y + 9., None);
        let r = rect(10., y + 50., 264., 34.);
        self.fill(r, 7., if o.typing { p.accent } else { p.border });
        self.fill(rect(11., y + 51., 262., 32.), 6., p.hover);
        if o.typing {
            self.field = Some(rect(19., y + 58., 246., 19.));
        } else {
            self.label(
                o.placeholder,
                rect(20., r.origin.y, 190., 34.),
                13.,
                p.text_dim,
                false,
            );
            if o.hotkey {
                self.label(
                    "⌃⌥P",
                    rect(215., r.origin.y, 54., 34.),
                    12.,
                    p.text_dim,
                    true,
                );
            }
            self.target(Hit::Rail(R::Input), r, o.placeholder);
        }
        let mut h = y + 94.;
        if let Some(strip) = &o.strip {
            let verb = if strip.hidden {
                "Hidden here:"
            } else {
                "Finished"
            };
            self.label(
                &format!("{verb} {}", strip.name),
                rect(15., h - 4., 193., 34.),
                12.,
                p.text_dim,
                false,
            );
            self.button(
                Hit::Rail(R::UndoRemove),
                "Undo",
                rect(215., h, 54., 26.),
                false,
            );
            h += 34.;
        }
        self.size = NSSize::new(284., h);
    }

    fn row(&mut self, o: &rail::Open, i: usize, y: f64, row: Option<&rail::Row>) {
        let p = self.p;
        let hit = if row.is_some() {
            R::Row(i)
        } else {
            R::NoProject
        };
        let active = row.map_or(o.no_project, |r| r.active);
        let hover = self.hover == Some(Hit::Rail(hit))
            || matches!(self.hover,Some(Hit::Rail(R::More(j)|R::Remove(j))) if i==j);
        let selected = row.is_some() && o.selected == Some(o.first + i);
        let r = rect(6., y, 272., 36.);
        let bg = if active && row.is_some() {
            p.active
        } else if hover || selected {
            p.hover
        } else {
            p.card
        };
        self.fill(r, 6., bg);
        let name = row.map_or("No project", |r| &r.name);
        let time = row.map_or("", |r| &r.time);
        let label = if active {
            format!("{name}, active, {time}")
        } else {
            format!("{name} {time}")
        };
        self.target(Hit::Rail(hit), r, &label);
        if let Some(row) = row {
            if row.id.is_none() {
                self.label(
                    &format!("＋  Create “{name}”"),
                    rect(15., y, 252., 36.),
                    13.,
                    p.text,
                    false,
                );
                return;
            }
            self.dot(20., y + 18., 9., row.color);
        } else {
            self.dot(20., y + 18., 9., p.text_dim);
            self.dot(20., y + 18., 6., bg);
        }
        let mut end = 268.;
        if let Some(start) = o.start.as_ref().filter(|_| active) {
            end = self.since(start, y);
        } else if let Some(row) = row {
            let more = if row.menu { R::Remove(i) } else { R::More(i) };
            let w = if row.menu { 104. } else { 28. };
            let button = rect(273. - w, y + 5., w, 26.);
            self.target(
                Hit::Rail(more),
                button,
                &format!("{}, {name}", if row.menu { o.remove_label } else { "More" }),
            );
            if hover || row.menu || selected {
                end = button.origin.x - 4.;
                if row.menu || self.hover == Some(Hit::Rail(more)) {
                    self.fill(button, 5., blend(bg, p.lift, 0.09));
                }
                self.label(
                    if row.menu {
                        o.remove_label
                    } else {
                        "•••"
                    },
                    button,
                    12.,
                    p.text_dim,
                    true,
                );
            } else if !time.is_empty() {
                let size = if active { -12. } else { 12. };
                let w = text(time, size, INK).size().width.ceil() + 1.;
                self.label(
                    time,
                    rect(end - w, y, w, 36.),
                    size,
                    if active { p.accent } else { p.text_dim },
                    false,
                );
                end -= w + 8.;
            }
        }
        self.label(
            name,
            rect(34., y, end - 34., 36.),
            if active { -13. } else { 13. },
            if row.is_none() { p.text_dim } else { p.text },
            false,
        );
    }

    fn since(&mut self, start: &rail::StartRow, y: f64) -> f64 {
        let p = self.p;
        let w = text(&start.label, -12., INK).size().width.ceil() + 10.;
        let x = 216. - w;
        self.label("since", rect(x - 37., y, 35., 36.), 12., p.text_dim, true);
        if start.typing {
            self.fill(rect(x - 2., y + 5., w + 4., 26.), 5., p.card);
            self.field = Some(rect(x, y + 9., w, 19.));
        } else {
            let area = rect(x, y + 4., w, 28.);
            self.label(&start.label, area, -12., p.accent, true);
            self.target(
                Hit::Rail(R::StartTime),
                area,
                &format!("Start time {}", start.label),
            );
        }
        for (x, hit, enabled, symbol, label) in [
            (221., R::StartEarlier, start.earlier, "−", "Earlier"),
            (248., R::StartLater, start.later, "+", "Later"),
        ] {
            let area = rect(x, y + 6., 24., 24.);
            let alpha = if self.hover == Some(Hit::Rail(hit)) {
                0.19
            } else {
                0.09
            };
            self.fill(area, 5., blend(p.active, p.lift, alpha));
            self.label(
                symbol,
                area,
                17.,
                if enabled { p.text } else { p.text_dim },
                true,
            );
            self.target(Hit::Rail(hit), area, label);
        }
        x - 42.
    }
}

pub fn contains(r: NSRect, p: NSPoint) -> bool {
    p.x >= r.origin.x && p.x < r.max().x && p.y >= r.origin.y && p.y < r.max().y
}

use crate::edge::rail::*;
use crate::edge::win::{Fonts, Layout, Shown};
use crate::edge::Hit;
use crate::ui::gdi::{inflate, scale, text_width, Canvas, MemoryDc};
use crate::ui::pointer::Pointer;
use crate::ui::theme::{blend, AMBER, GREEN, INK};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_VCENTER};
// Logical (96 DPI) metrics.
const PILL_W: i32 = 38;
const PILL_PAD: i32 = 8;
const RING: i32 = 26;
const PILL_ICON: i32 = 20;
const NAME_GAP: i32 = 6;
const NAME_MAX: i32 = 100;
const WIDTH: i32 = 284;
const PEEK_W: i32 = 320;
const PEEK_H: i32 = 48;
const PAD: i32 = 15;
const INSET: i32 = 6;
const HEADER_H: i32 = 40;
const ROW_H: i32 = 36;

const INPUT_H: i32 = 34;
const ICON: i32 = 26;

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

pub(in crate::edge) fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

pub fn layout(content: &Content, fonts: &Fonts, dpi: i32) -> Layout {
    let px = |v: i32| scale(v, dpi);
    let target = |hit: RailHit, rect: RECT| (Hit::Rail(hit), rect);
    match content {
        Content::Pill { name, .. } => {
            let width = px(PILL_W);
            let mut height = px(PILL_PAD) + px(RING) + px(PILL_PAD);
            let mut title = RECT::default();
            if let Some(name) = name {
                let run = MemoryDc::new().map_or(0, |dc| text_width(*dc, fonts.upright, name));
                let top = px(PILL_PAD) + px(RING) + px(NAME_GAP);
                // A pixel to spare, or the last letter turns into an ellipsis.
                title = rect(0, top, width, top + run.min(px(NAME_MAX)) + px(1));
                height = title.bottom + px(PILL_PAD) + px(2);
            }
            Layout {
                width,
                height,
                title,
                targets: vec![target(RailHit::Pill, rect(0, 0, width, height))],
                ..Default::default()
            }
        }
        Content::Peek { .. } => {
            let (width, height) = (px(PEEK_W), px(PEEK_H));
            let (top, bottom) = (px(9), height - px(9));
            let switch = rect(width - px(10) - px(70), top, width - px(10), bottom);
            let yes = rect(
                switch.left - px(6) - px(48),
                top,
                switch.left - px(6),
                bottom,
            );
            Layout {
                width,
                height,
                title: rect(px(28), 0, yes.left - px(8), height),
                targets: vec![
                    target(RailHit::PeekYes, yes),
                    target(RailHit::PeekSwitch, switch),
                ],
                ..Default::default()
            }
        }
        Content::Open(open) => layout_open(&open.0, fonts, dpi),
    }
}

/// The start time and its buttons at the end of the row `line`.
fn start_targets(line: RECT, start: &StartRow, dpi: i32) -> [(RailHit, RECT); 3] {
    let px = |v: i32| scale(v, dpi);
    let inner = inflate(line, -px(6));
    let part = |right: i32, wide: i32| RECT {
        left: right - px(wide),
        right,
        ..inner
    };
    let later = part(inner.right, 24);
    let earlier = part(later.left - px(3), 24);
    // Room for AM or PM.
    let wide = if start.label.len() > 5 { 66 } else { 48 };
    let time = part(earlier.left - px(3), wide);
    [
        (RailHit::StartTime, time),
        (RailHit::StartEarlier, earlier),
        (RailHit::StartLater, later),
    ]
}

fn layout_open(open: &Open, fonts: &Fonts, dpi: i32) -> Layout {
    let px = |v: i32| scale(v, dpi);
    let width = px(WIDTH);
    let (left, right) = (px(INSET), width - px(INSET));
    let mut targets = Vec::new();
    let mut add = |hit: RailHit, rect: RECT| targets.push((Hit::Rail(hit), rect));

    let icon_top = (px(HEADER_H) - px(ICON)) / 2;
    let pin_right = width - px(9);
    let pin = rect(
        pin_right - px(ICON),
        icon_top,
        pin_right,
        icon_top + px(ICON),
    );
    add(RailHit::Pin, pin);
    let grip = rect(px(5), px(6), px(27), px(HEADER_H) - px(6));
    add(RailHit::Grip, grip);
    let title = rect(grip.right + px(3), 0, pin.left - px(6), px(HEADER_H));
    let status = MemoryDc::new().map_or(0, |dc| text_width(*dc, fonts.small, &status(open)));
    let pause = title.right - status - px(1);
    add(
        RailHit::Pause,
        rect(pause - px(ICON), pin.top, pause, pin.bottom),
    );
    if open.several_scopes {
        let name = heading(open);
        let name = MemoryDc::new().map_or(0, |dc| text_width(*dc, fonts.small, &name));
        let end = (title.left + name + px(4)).min(pause - px(ICON));
        add(RailHit::Header, rect(title.left, pin.top, end, pin.bottom));
    }

    let label_width = |label: &str| {
        MemoryDc::new().map_or(px(60), |dc| text_width(*dc, fonts.small, label) + px(16))
    };
    let mut y = px(HEADER_H);
    let remove_w = label_width(open.remove_label);
    for (i, row) in open.rows.iter().enumerate() {
        let line = rect(left, y, right, y + px(ROW_H));
        if let (true, Some(start)) = (row.active, &open.start) {
            for (hit, rect) in start_targets(line, start, dpi) {
                add(hit, rect);
            }
        } else if row.id.is_some() {
            let inner = inflate(line, -px(5));
            let (hit, wide) = match row.menu {
                true => (RailHit::Remove(i), remove_w),
                false => (RailHit::More(i), px(28)),
            };
            let button = RECT {
                left: inner.right - wide,
                ..inner
            };
            add(hit, button);
        }
        add(RailHit::Row(i), line);
        y = line.bottom;
    }
    y = px(HEADER_H) + open.slots as i32 * px(ROW_H) + px(9);

    let line = rect(left, y, right, y + px(ROW_H));
    if let (true, Some(start)) = (open.no_project, &open.start) {
        for (hit, rect) in start_targets(line, start, dpi) {
            add(hit, rect);
        }
    }
    add(RailHit::NoProject, line);
    y += px(ROW_H);

    y += px(5);
    let input = rect(px(10), y, width - px(10), y + px(INPUT_H));
    add(RailHit::Input, input);
    // Below everything else, so that rows stay put when it comes and goes.
    y = input.bottom + px(4);
    let mut bottom = input.bottom + px(10);
    let mut body = RECT::default();
    if open.strip.is_some() {
        let end = width - px(8);
        let button = rect(
            end - label_width("Undo"),
            y + px(4),
            end,
            y + px(STRIP_H) - px(5),
        );
        targets.push((Hit::Rail(RailHit::UndoRemove), button));
        body = rect(px(PAD), y, button.left - px(4), y + px(STRIP_H));
        bottom = y + px(STRIP_H);
    }

    Layout {
        width,
        height: bottom,
        title,
        body,
        targets,
        ..Default::default()
    }
}

/// Where the native text box goes inside the painted frame `on`.
pub fn edit_rect(layout: &Layout, on: RailHit, line_height: i32, dpi: i32) -> Option<RECT> {
    let (_, frame) = layout
        .targets
        .iter()
        .find(|(hit, _)| *hit == Hit::Rail(on))?;
    let top = frame.top + (frame.bottom - frame.top - line_height) / 2;
    let pad = scale(if on == RailHit::StartTime { 6 } else { 10 }, dpi);
    Some(RECT {
        left: frame.left + pad,
        top,
        right: frame.right - pad / 2,
        bottom: top + line_height,
    })
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

pub(super) fn paint(content: &Content, shown: &Shown, pointer: &Pointer<Hit>, canvas: &mut Canvas) {
    let px = |v: i32| shown.px(v);
    let layout = &shown.layout;
    let unit = shown.dpi as f32 / 96.0;
    match content {
        Content::Pill {
            minutes,
            inner,
            name,
            grey,
        } => {
            if pointer.hover.is_some() {
                canvas.fill_rect(
                    rect(1, 1, layout.width, layout.height - 1),
                    shown.colors.hover,
                );
            }
            let centre = (
                layout.width as f32 / 2.0,
                (px(PILL_PAD) + px(PILL_PAD) + px(RING)) as f32 / 2.0,
            );
            let text = if *grey {
                shown.colors.text_dim
            } else {
                shown.colors.text
            };
            match minutes {
                Some(minutes) => rings(canvas, shown, centre, *minutes, *inner, *grey),
                None => {
                    let size = px(PILL_ICON);
                    let mut icon = crate::icon::render_icon_bgra(size as usize, None);
                    if *grey {
                        for px in icon.as_chunks_mut::<4>().0 {
                            let brightest = px[0].max(px[1]).max(px[2]);
                            px[..3].fill((brightest as u32 * 7 / 10) as u8);
                        }
                    }
                    let left = (layout.width - size) / 2;
                    let top = centre.1.round() as i32 - size / 2;
                    canvas.draw_bgra(left, top, size, &icon);
                }
            }
            if let Some(name) = name {
                canvas.upright_text(name, layout.title, shown.fonts.upright, text);
            }
        }
        Content::Peek { name, color } => {
            let middle = layout.height as f32 / 2.0;
            canvas.fill_circle(17.0 * unit, middle, 4.5 * unit, *color);
            let title = RECT {
                bottom: layout.title.bottom - px(1),
                ..layout.title
            };
            let format = DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS;
            let question = format!("Still on {name}?");
            canvas.text(
                &question,
                title,
                shown.fonts.button,
                shown.colors.text,
                format,
            );
            for (hit, area) in &layout.targets {
                let primary = *hit == Hit::Rail(RailHit::PeekYes);
                let label = if primary { "Yes" } else { "Switch…" };
                button(canvas, shown, pointer, (*hit, *area), label, primary);
            }
        }
        Content::Open(open) => paint_open(&open.0, shown, pointer, canvas),
    }
}

/// Minutes past the hour as an arc, around the number of whole hours. With `inner`,
/// another ring fits between them.
fn rings(
    canvas: &mut Canvas,
    shown: &Shown,
    (cx, cy): (f32, f32),
    minutes: i64,
    inner: Option<Inner>,
    grey: bool,
) {
    let unit = shown.dpi as f32 / 96.0;
    let mut circle = |radius: f32, line: f32, turn: f32, color: u32| {
        let (radius, line) = (radius * unit, line * unit);
        canvas.arc(cx, cy, radius, line, 1.0, shown.colors.track);
        if turn > 0.0 && !grey {
            canvas.arc(cx, cy, radius, line, turn, color);
        }
    };
    let hour = (minutes % 60) as f32 / 60.0;
    let font = match inner {
        Some(inner) => {
            circle(13.0, 2.5, hour, GREEN);
            circle(9.3, 2.0, inner.turn(), inner.color());
            shown.fonts.ring_small
        }
        None => {
            circle(11.0, 2.5, hour, GREEN);
            shown.fonts.ring
        }
    };
    let half = shown.px(RING) / 2;
    let (x, y) = (cx.round() as i32, cy.round() as i32);
    let middle = rect(x - half, y - half, x + half, y + half - shown.px(1));
    canvas.text(
        &(minutes / 60).to_string(),
        middle,
        font,
        if grey {
            shown.colors.text_dim
        } else {
            shown.colors.text
        },
        DT_CENTER | DT_VCENTER,
    );
}

fn button(
    canvas: &mut Canvas,
    shown: &Shown,
    pointer: &Pointer<Hit>,
    (hit, area): (Hit, RECT),
    label: &str,
    primary: bool,
) {
    let (fill, text) = if primary {
        (AMBER, INK)
    } else {
        (shown.colors.hover, shown.colors.text)
    };
    let fill = if pointer.hover == Some(hit) {
        blend(fill, shown.colors.lift, 0.12)
    } else {
        fill
    };
    canvas.fill_rounded(area, shown.px(6) as f32, fill);
    let centred = RECT {
        bottom: area.bottom - shown.px(1),
        ..area
    };
    let format = DT_CENTER | DT_VCENTER;
    canvas.text(label, centred, shown.fonts.small, text, format);
}

fn paint_open(open: &Open, shown: &Shown, pointer: &Pointer<Hit>, canvas: &mut Canvas) {
    let px = |v: i32| shown.px(v);
    let (layout, fonts) = (&shown.layout, &shown.fonts);
    let unit = shown.dpi as f32 / 96.0;
    let line = |area: RECT| RECT {
        bottom: area.bottom - px(1),
        ..area
    };
    let (left, right) = (
        DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
        DT_RIGHT | DT_VCENTER,
    );
    let hover = pointer.hover;

    let title = heading(open);
    let over_title = hover == Some(Hit::Rail(RailHit::Header));
    let color = if over_title {
        shown.colors.text
    } else {
        shown.colors.text_dim
    };
    let pause = Hit::Rail(RailHit::Pause);
    let pause = layout.targets.iter().find(|(hit, _)| *hit == pause);
    let title_area = RECT {
        right: pause.map_or(layout.title.right, |(_, r)| r.left - px(4)),
        ..line(layout.title)
    };
    canvas.text(&title, title_area, fonts.small, color, left);
    let status = status(open);
    canvas.text(
        &status,
        line(layout.title),
        fonts.small,
        shown.colors.text_dim,
        right,
    );

    let list = rect(
        0,
        px(HEADER_H),
        layout.width,
        px(HEADER_H) + open.slots as i32 * px(ROW_H),
    );
    if open.rows.is_empty() {
        let area = rect(
            px(PAD),
            list.top,
            layout.width - px(PAD),
            list.top + px(ROW_H),
        );
        canvas.text(
            open.note,
            line(area),
            fonts.small,
            shown.colors.text_dim,
            left,
        );
    }
    let rule = rect(px(PAD), list.bottom + px(4), layout.width - px(PAD), 0);
    canvas.fill_rect(
        RECT {
            bottom: rule.top + px(1),
            ..rule
        },
        shown.colors.border,
    );
    if open.count > open.slots {
        let track = list.bottom - list.top;
        let length = track * open.slots as i32 / open.count as i32;
        let top = list.top + track * open.first as i32 / open.count as i32;
        let thumb = rect(
            layout.width - px(4),
            top,
            layout.width - px(1),
            top + length,
        );
        canvas.fill_rounded(
            thumb,
            1.5 * unit,
            blend(shown.colors.card, shown.colors.text, 0.3),
        );
    }

    for &(target, area) in &layout.targets {
        let Hit::Rail(hit) = target else { continue };
        let over = hover == Some(target);
        match hit {
            RailHit::Row(i) => {
                let row = &open.rows[i];
                let side = if row.menu {
                    RailHit::Remove(i)
                } else {
                    RailHit::More(i)
                };
                let on_side = hover == Some(Hit::Rail(side));
                let lit = over || (row.id.is_some() && on_side);
                if row.active {
                    canvas.fill_rounded(area, 6.0 * unit, shown.colors.active);
                } else if lit || open.selected == Some(open.first + i) {
                    canvas.fill_rounded(area, 6.0 * unit, shown.colors.hover);
                }
                let middle = (area.top + area.bottom) as f32 / 2.0;
                let centre = area.left as f32 + 14.0 * unit;
                let mut text = RECT {
                    left: area.left + px(28),
                    right: area.right - px(10),
                    ..line(area)
                };
                if row.id.is_none() {
                    let plus = rect(area.left, area.top, area.left + px(28), text.bottom);
                    canvas.text(
                        "+",
                        plus,
                        fonts.title,
                        shown.colors.accent,
                        DT_CENTER | DT_VCENTER,
                    );
                    let label = format!("Create “{}”", row.name);
                    canvas.text(&label, text, fonts.body, shown.colors.text, left);
                    continue;
                }
                canvas.fill_circle(centre, middle, 4.5 * unit, row.color);
                let aside = Hit::Rail(side);
                let aside = layout.targets.iter().find(|(hit, _)| *hit == aside);
                if let (true, Some((_, button))) = (lit || row.menu, aside) {
                    if on_side || row.menu {
                        let light = if on_side { 0.16 } else { 0.08 };
                        canvas.fill_rounded(
                            *button,
                            5.0 * unit,
                            blend(shown.colors.hover, shown.colors.lift, light),
                        );
                    }
                    if row.menu {
                        let format = DT_CENTER | DT_VCENTER;
                        canvas.text(
                            open.remove_label,
                            line(*button),
                            fonts.small,
                            shown.colors.text,
                            format,
                        );
                    } else {
                        let cx = (button.left + button.right) as f32 / 2.0;
                        let color = if on_side {
                            shown.colors.text
                        } else {
                            shown.colors.text_dim
                        };
                        for step in [-1.0, 0.0, 1.0] {
                            canvas.fill_circle(cx + step * 5.0 * unit, middle, 1.4 * unit, color);
                        }
                    }
                    text.right = button.left - px(4);
                } else if let (true, Some(_)) = (row.active, &open.start) {
                    text.right = since(shown, canvas) - px(6);
                } else if !row.time.is_empty() {
                    let (font, color) = if row.active {
                        (fonts.ring, shown.colors.accent)
                    } else {
                        (fonts.small, shown.colors.text_dim)
                    };
                    canvas.text(&row.time, text, font, color, right);
                    let width = MemoryDc::new().map_or(0, |dc| text_width(*dc, font, &row.time));
                    text.right -= width + px(8);
                }
                let font = if row.active { fonts.button } else { fonts.body };
                canvas.text(&row.name, text, font, shown.colors.text, left);
            }
            RailHit::NoProject => {
                if over {
                    canvas.fill_rounded(area, 6.0 * unit, shown.colors.hover);
                }
                let middle = (area.top + area.bottom) as f32 / 2.0;
                let centre = area.left as f32 + 14.0 * unit;
                let inner = if over {
                    shown.colors.hover
                } else {
                    shown.colors.card
                };
                canvas.fill_circle(centre, middle, 4.5 * unit, shown.colors.text_dim);
                canvas.fill_circle(centre, middle, 3.0 * unit, inner);
                let mut text = RECT {
                    left: area.left + px(28),
                    right: area.right - px(10),
                    ..line(area)
                };
                if open.no_project && open.start.is_some() {
                    text.right = since(shown, canvas) - px(6);
                }
                let (font, color) = if open.no_project {
                    (fonts.button, shown.colors.text)
                } else {
                    (fonts.body, shown.colors.text_dim)
                };
                canvas.text("No project", text, font, color, left);
            }
            RailHit::Pin => {
                if over {
                    canvas.fill_rounded(area, 6.0 * unit, shown.colors.hover);
                }
                let color = match (open.pinned, over) {
                    (true, _) => shown.colors.accent,
                    (false, true) => shown.colors.text,
                    (false, false) => shown.colors.text_dim,
                };
                let centre = (area.left + area.right) as f32 / 2.0;
                pushpin(canvas, centre, area.top as f32 + 5.5 * unit, unit, color);
            }
            RailHit::Grip => {
                let held = pointer.pressed == Some(target);
                let light = if over || held { 0.75 } else { 0.35 };
                let color = blend(shown.colors.card, shown.colors.text, light);
                let cx = (area.left + area.right) as f32 / 2.0;
                let cy = (area.top + area.bottom) as f32 / 2.0;
                for x in [-2.25, 2.25] {
                    for y in [-4.5, 0.0, 4.5] {
                        canvas.fill_circle(cx + x * unit, cy + y * unit, 1.3 * unit, color);
                    }
                }
            }
            RailHit::Pause => {
                if over {
                    canvas.fill_rounded(area, 6.0 * unit, shown.colors.hover);
                }
                let color = match (open.tracking, over) {
                    (true, _) => GREEN,
                    (false, true) => shown.colors.text,
                    (false, false) => shown.colors.text_dim,
                };
                let (cx, cy) = ((area.left + area.right) / 2, (area.top + area.bottom) / 2);
                if open.tracking {
                    for left in [cx - px(4), cx + px(1)] {
                        let bar = rect(left, cy - px(5), left + px(3), cy + px(5));
                        canvas.fill_rounded(bar, unit, color);
                    }
                } else {
                    canvas.fill_play(rect(cx - px(3), cy - px(5), cx + px(6), cy + px(5)), color);
                }
            }
            RailHit::UndoRemove => {
                let color = if over {
                    shown.colors.text
                } else {
                    shown.colors.accent
                };
                canvas.text(
                    "Undo",
                    line(area),
                    fonts.small,
                    color,
                    DT_CENTER | DT_VCENTER,
                );
            }
            RailHit::Input => {
                let border = if open.typing || over {
                    shown.colors.accent
                } else {
                    shown.colors.border
                };
                canvas.framed(area, 6.0 * unit, px(1), border, shown.colors.hover);
                if !open.typing {
                    let text = RECT {
                        left: area.left + px(10),
                        ..line(area)
                    };
                    canvas.text(
                        open.placeholder,
                        text,
                        fonts.body,
                        shown.colors.text_dim,
                        left,
                    );
                    if open.hotkey {
                        let text = RECT {
                            right: area.right - px(10),
                            ..text
                        };
                        let dim = blend(shown.colors.hover, shown.colors.text_dim, 0.7);
                        canvas.text("Ctrl+Alt+P", text, fonts.small, dim, right);
                    }
                }
            }
            _ => {}
        }
    }
    // On top of the row they are in, which is painted after its buttons.
    for &(target, area) in &layout.targets {
        let Hit::Rail(hit) = target else { continue };
        let over = hover == Some(target);
        match (hit, &open.start) {
            (RailHit::StartTime, Some(start)) => {
                if start.typing {
                    canvas.framed(
                        area,
                        5.0 * unit,
                        px(1),
                        shown.colors.accent,
                        shown.colors.hover,
                    );
                    continue;
                }
                if over {
                    canvas.fill_rounded(
                        area,
                        5.0 * unit,
                        blend(shown.colors.active, shown.colors.lift, 0.12),
                    );
                }
                let format = DT_CENTER | DT_VCENTER;
                canvas.text(
                    &start.label,
                    line(area),
                    fonts.ring,
                    shown.colors.accent,
                    format,
                );
            }
            (RailHit::StartEarlier | RailHit::StartLater, Some(start)) => {
                let plus = hit == RailHit::StartLater;
                let works = if plus { start.later } else { start.earlier };
                let fill = blend(
                    shown.colors.active,
                    shown.colors.lift,
                    if over && works { 0.2 } else { 0.1 },
                );
                let fill = if works {
                    fill
                } else {
                    blend(shown.colors.active, fill, 0.4)
                };
                let color = if works {
                    shown.colors.text
                } else {
                    blend(fill, shown.colors.text, 0.35)
                };
                canvas.fill_rounded(area, 5.0 * unit, fill);
                let (cx, cy) = (
                    (area.left + area.right) as f32 / 2.0,
                    (area.top + area.bottom) as f32 / 2.0,
                );
                let (reach, half) = (4.0 * unit, 0.7 * unit);
                canvas.fill_shape(area, color, |x, y| {
                    let (dx, dy) = ((x - cx).abs(), (y - cy).abs());
                    let flat = (dx - reach).max(0.0).hypot(dy);
                    let upright = (dy - reach).max(0.0).hypot(dx);
                    (if plus { flat.min(upright) } else { flat }) - half
                });
            }
            _ => {}
        }
    }
    let label = match &open.strip {
        Some(Strip { name, hidden: true }) => format!("Hidden here: {name}"),
        Some(Strip { name, .. }) => format!("Finished {name}"),
        None => return,
    };
    canvas.text(
        &label,
        line(layout.body),
        fonts.small,
        shown.colors.text_dim,
        left,
    );
}

/// Write "since" before the start time. Returns where it begins.
fn since(shown: &Shown, canvas: &mut Canvas) -> i32 {
    let time = Hit::Rail(RailHit::StartTime);
    let Some((_, time)) = shown.layout.targets.iter().find(|(hit, _)| *hit == time) else {
        return shown.layout.width;
    };
    let font = shown.fonts.small;
    let right = time.left - shown.px(1);
    let width = MemoryDc::new().map_or(0, |dc| text_width(*dc, font, "since"));
    let area = rect(
        right - width - 1,
        time.top,
        right,
        time.bottom - shown.px(1),
    );
    canvas.text(
        "since",
        area,
        font,
        shown.colors.text_dim,
        DT_RIGHT | DT_VCENTER,
    );
    area.left
}

/// An upright pushpin whose head starts at `top`.
fn pushpin(canvas: &mut Canvas, cx: f32, top: f32, unit: f32, color: u32) {
    let bounds = rect(
        (cx - 7.0 * unit) as i32,
        top as i32 - 1,
        (cx + 7.0 * unit) as i32 + 1,
        (top + 16.0 * unit) as i32 + 1,
    );
    let points = [
        [(-2.7, 0.8), (2.7, 0.8)],
        [(-1.8, 0.8), (-1.8, 5.2)],
        [(1.8, 0.8), (1.8, 5.2)],
        [(-1.8, 5.2), (-4.2, 8.4)],
        [(1.8, 5.2), (4.2, 8.4)],
        [(-4.2, 8.4), (4.2, 8.4)],
        [(0.0, 8.4), (0.0, 13.2)],
    ];
    canvas.fill_shape(bounds, color, |x, y| {
        let (x, y) = ((x - cx) / unit, (y - top) / unit);
        let nearest = points.iter().map(|[(ax, ay), (bx, by)]| {
            let (dx, dy) = (bx - ax, by - ay);
            let along = ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy);
            let along = along.clamp(0.0, 1.0);
            (x - ax - along * dx).hypot(y - ay - along * dy)
        });
        (nearest.fold(f32::MAX, f32::min) - 0.65) * unit
    });
}

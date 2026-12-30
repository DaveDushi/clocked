//! GDI drawing: fonts, text measurement and an anti-aliased off-screen canvas.

use core::ffi::c_void;

use windows::Win32::Foundation::{POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontIndirectW, DeleteDC, DeleteObject,
    DrawTextW, GdiFlush, GetTextExtentPoint32W, GetTextMetricsW, SelectObject, SetBkMode,
    SetTextColor, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY,
    DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CALCRECT, DT_EDITCONTROL, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FONT_QUALITY, HBITMAP, HDC, HFONT,
    HGDIOBJ, LOGFONTW, SRCCOPY, TEXTMETRICW, TRANSPARENT,
};

use super::theme::{blend, colorref};

pub fn scale(logical: i32, dpi: i32) -> i32 {
    (logical * dpi + 48) / 96
}

pub fn create_font(face: &str, size: i32, weight: i32, dpi: i32) -> HFONT {
    font_with(face, size, weight, dpi, CLEARTYPE_QUALITY)
}

/// For [`Canvas::upright_text`]: ClearType's colour fringes only work unrotated.
pub fn create_grey_font(face: &str, size: i32, weight: i32, dpi: i32) -> HFONT {
    font_with(face, size, weight, dpi, ANTIALIASED_QUALITY)
}

fn font_with(face: &str, size: i32, weight: i32, dpi: i32, quality: FONT_QUALITY) -> HFONT {
    let mut lf = LOGFONTW {
        lfHeight: -scale(size, dpi),
        lfWeight: weight,
        lfQuality: quality,
        ..Default::default()
    };
    for (dst, src) in lf.lfFaceName.iter_mut().zip(face.encode_utf16()) {
        *dst = src;
    }
    unsafe { CreateFontIndirectW(&lf) }
}

pub fn delete_fonts(fonts: &[HFONT]) {
    for font in fonts {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
    }
}

/// A memory DC that is freed on drop.
pub struct MemoryDc(HDC);

impl MemoryDc {
    pub fn new() -> Option<Self> {
        let dc = unsafe { CreateCompatibleDC(None) };
        (!dc.is_invalid()).then_some(Self(dc))
    }
}

impl std::ops::Deref for MemoryDc {
    type Target = HDC;

    fn deref(&self) -> &HDC {
        &self.0
    }
}

impl Drop for MemoryDc {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

pub fn text_width(dc: HDC, font: HFONT, text: &str) -> i32 {
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut size = SIZE::default();
    unsafe {
        let old = SelectObject(dc, HGDIOBJ(font.0));
        let _ = GetTextExtentPoint32W(dc, &wide, &mut size);
        SelectObject(dc, old);
    }
    size.cx
}

fn text_metrics(dc: HDC, font: HFONT) -> TEXTMETRICW {
    let mut metrics = TEXTMETRICW::default();
    unsafe {
        let old = SelectObject(dc, HGDIOBJ(font.0));
        let _ = GetTextMetricsW(dc, &mut metrics);
        SelectObject(dc, old);
    }
    metrics
}

pub fn font_ascent(dc: HDC, font: HFONT) -> i32 {
    text_metrics(dc, font).tmAscent
}

pub fn line_height(font: HFONT) -> i32 {
    MemoryDc::new().map_or(0, |dc| text_metrics(*dc, font).tmHeight)
}

/// Breaks between words, or inside a word too long for a line.
const WRAPPED: DRAW_TEXT_FORMAT =
    DRAW_TEXT_FORMAT(DT_LEFT.0 | DT_WORDBREAK.0 | DT_EDITCONTROL.0 | DT_NOPREFIX.0);

/// Height of `text` wrapped to `width`, as [`Canvas::wrapped_text`] draws it.
pub fn wrapped_text_height(dc: HDC, font: HFONT, text: &str, width: i32) -> i32 {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() {
        return 0;
    }
    let mut rect = RECT {
        right: width,
        ..Default::default()
    };
    unsafe {
        let old = SelectObject(dc, HGDIOBJ(font.0));
        DrawTextW(dc, &mut wide, &mut rect, WRAPPED | DT_CALCRECT);
        SelectObject(dc, old);
    }
    rect.bottom - rect.top
}

pub fn contains(r: RECT, pt: POINT) -> bool {
    (r.left..r.right).contains(&pt.x) && (r.top..r.bottom).contains(&pt.y)
}

/// Grow `rect` by `by` on every side (shrink it when negative).
pub fn inflate(rect: RECT, by: i32) -> RECT {
    RECT {
        left: rect.left - by,
        top: rect.top - by,
        right: rect.right + by,
        bottom: rect.bottom + by,
    }
}

/// Signed distance from a point to a rounded rectangle's edge.
fn rounded_distance(rect: RECT, radius: f32) -> impl Fn(f32, f32) -> f32 {
    let half_w = (rect.right - rect.left) as f32 / 2.0;
    let half_h = (rect.bottom - rect.top) as f32 / 2.0;
    let (cx, cy) = (rect.left as f32 + half_w, rect.top as f32 + half_h);
    let radius = radius.min(half_w).min(half_h);
    move |x, y| {
        let dx = (x - cx).abs() - (half_w - radius);
        let dy = (y - cy).abs() - (half_h - radius);
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
    }
}

/// Like palette::blend for fractional overlays, written so that the compiler can
/// do several pixels at once. `alpha` must be above 0 and below 1.
fn overlay_row(below: &mut [u32], above: &[u32], alpha: f32) {
    debug_assert!(alpha > 0.0 && alpha < 1.0);
    for (px, over) in below.iter_mut().zip(above) {
        let channel = |shift: u32| {
            let a = ((*px >> shift) & 0xff) as f32;
            let b = ((*over >> shift) & 0xff) as f32;
            // Doubling is exact. Keep the half bit for rounding up, even at the
            // f32 just below 0.5 where adding 0.5 would round to 1.0.
            let doubled = (a + (b - a) * alpha) * 2.0;
            // SAFETY: a and b are 0..=255 and alpha is between 0 and 1, so the
            // value is finite and within 0..=510. The checked cast `as i32`
            // keeps the loop from being vectorised.
            let doubled = unsafe { doubled.to_int_unchecked::<i32>() };
            (((doubled + 1) >> 1) as u32) << shift
        };
        *px = channel(16) | channel(8) | channel(0);
    }
}

/// Off-screen 32-bit top-down surface. GDI draws the text; shapes are written
/// straight to the pixels because GDI's own shapes are not anti-aliased.
pub struct Canvas {
    pub dc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

impl Canvas {
    pub fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() || bits.is_null() {
                let _ = DeleteDC(dc);
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                return None;
            }
            let old_bitmap = SelectObject(dc, HGDIOBJ(bitmap.0));
            SetBkMode(dc, TRANSPARENT);
            Some(Self {
                dc,
                bitmap,
                old_bitmap,
                bits: bits as *mut u32,
                width,
                height,
            })
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        unsafe {
            // GDI batches drawing; finish it before touching the memory.
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize)
        }
    }

    #[cfg(test)]
    pub fn snapshot(&mut self) -> Vec<u32> {
        self.pixels().to_vec()
    }

    pub fn clear(&mut self, color: u32) {
        self.pixels().fill(color);
    }

    pub fn fill_rect(&mut self, rect: RECT, color: u32) {
        let (width, height) = (self.width, self.height);
        let (left, right) = (rect.left.clamp(0, width), rect.right.clamp(0, width));
        let pixels = self.pixels();
        for y in rect.top.max(0)..rect.bottom.min(height) {
            let row = (y * width) as usize;
            if left < right {
                pixels[row + left as usize..row + right as usize].fill(color);
            }
        }
    }

    /// Fill the shape where `distance` (signed, in pixels) is negative,
    /// anti-aliasing its edge.
    pub fn fill_shape(&mut self, bounds: RECT, color: u32, distance: impl Fn(f32, f32) -> f32) {
        let (width, height) = (self.width, self.height);
        let pixels = self.pixels();
        for y in bounds.top.max(0)..bounds.bottom.min(height) {
            for x in bounds.left.max(0)..bounds.right.min(width) {
                let coverage = (0.5 - distance(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    let px = &mut pixels[(y * width + x) as usize];
                    *px = blend(*px, color, coverage);
                }
            }
        }
    }

    pub fn fill_rounded(&mut self, rect: RECT, radius: f32, color: u32) {
        let distance = rounded_distance(rect, radius);
        let r = radius.ceil() as i32;
        if rect.right - rect.left < 2 * r || rect.bottom - rect.top < 2 * r {
            return self.fill_shape(rect, color, distance);
        }
        // Only the corners need anti-aliasing; a card has a lot of plain middle.
        let (left, right) = (rect.left + r, rect.right - r);
        self.fill_rect(
            RECT {
                top: rect.top + r,
                bottom: rect.bottom - r,
                ..rect
            },
            color,
        );
        for (top, bottom) in [(rect.top, rect.top + r), (rect.bottom - r, rect.bottom)] {
            let band = |left, right| RECT {
                left,
                top,
                right,
                bottom,
            };
            self.fill_rect(band(left, right), color);
            self.fill_shape(band(rect.left, left), color, &distance);
            self.fill_shape(band(right, rect.right), color, &distance);
        }
    }

    /// A filled rounded rectangle with a border of `line` pixels inside its edge.
    pub fn framed(&mut self, rect: RECT, radius: f32, line: i32, border: u32, fill: u32) {
        self.fill_rounded(rect, radius, border);
        self.fill_rounded(inflate(rect, -line), radius - line as f32, fill);
    }

    /// Outline of `line` pixels just inside the edge of `rect`.
    pub fn stroke_rounded(&mut self, rect: RECT, radius: f32, line: f32, color: u32) {
        let distance = rounded_distance(rect, radius);
        self.fill_shape(rect, color, |x, y| {
            (distance(x, y) + line / 2.0).abs() - line / 2.0
        });
    }

    /// A line with round ends.
    pub fn fill_line(&mut self, from: (f32, f32), to: (f32, f32), thickness: f32, color: u32) {
        let radius = thickness / 2.0;
        let bounds = RECT {
            left: (from.0.min(to.0) - radius).floor() as i32 - 1,
            top: (from.1.min(to.1) - radius).floor() as i32 - 1,
            right: (from.0.max(to.0) + radius).ceil() as i32 + 1,
            bottom: (from.1.max(to.1) + radius).ceil() as i32 + 1,
        };
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length_sq = (dx * dx + dy * dy).max(f32::EPSILON);
        self.fill_shape(bounds, color, |x, y| {
            let (px, py) = (x - from.0, y - from.1);
            let t = ((px * dx + py * dy) / length_sq).clamp(0.0, 1.0);
            (px - dx * t).hypot(py - dy * t) - radius
        });
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: u32) {
        let bounds = RECT {
            left: (cx - radius).floor() as i32 - 1,
            top: (cy - radius).floor() as i32 - 1,
            right: (cx + radius).ceil() as i32 + 1,
            bottom: (cy + radius).ceil() as i32 + 1,
        };
        self.fill_shape(bounds, color, |x, y| (x - cx).hypot(y - cy) - radius);
    }

    /// Part of a ring, `turn` of it in 0..=1, clockwise from the top.
    #[allow(clippy::too_many_arguments)]
    pub fn arc(&mut self, cx: f32, cy: f32, radius: f32, line: f32, turn: f32, color: u32) {
        let bounds = RECT {
            left: (cx - radius - line).floor() as i32,
            top: (cy - radius - line).floor() as i32,
            right: (cx + radius + line).ceil() as i32,
            bottom: (cy + radius + line).ceil() as i32,
        };
        let full = std::f32::consts::TAU;
        let end = turn.clamp(0.0, 1.0) * full;
        self.fill_shape(bounds, color, |x, y| {
            let (dx, dy) = (x - cx, y - cy);
            let ring = (dx.hypot(dy) - radius).abs() - line / 2.0;
            if end >= full {
                return ring;
            }
            let angle = dx.atan2(-dy).rem_euclid(full);
            let past_end = if angle < end {
                -angle.min(end - angle)
            } else {
                (angle - end).min(full - angle)
            };
            ring.max(past_end * radius)
        });
    }

    /// Text turned a quarter clockwise, reading down from the top of `rect` and
    /// centred across it. Use a [`create_grey_font`] font.
    pub fn upright_text(&mut self, text: &str, rect: RECT, font: HFONT, color: u32) {
        let (across, down) = (rect.right - rect.left, rect.bottom - rect.top);
        let Some(mut flat) = Canvas::new(down, across) else {
            return;
        };
        flat.clear(0);
        let all = RECT {
            right: down,
            bottom: across,
            ..Default::default()
        };
        flat.text(
            text,
            all,
            font,
            0xFFFFFF,
            DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
        );
        let (width, height) = (self.width, self.height);
        let source = flat.pixels();
        let pixels = self.pixels();
        for y in 0..down {
            for x in 0..across {
                let ink = source[((across - 1 - x) * down + y) as usize] & 0xFF;
                let (tx, ty) = (rect.left + x, rect.top + y);
                if ink > 0 && (0..width).contains(&tx) && (0..height).contains(&ty) {
                    let px = &mut pixels[(ty * width + tx) as usize];
                    *px = blend(*px, color, ink as f32 / 255.0);
                }
            }
        }
    }

    /// Blend `other` over this one with `alpha`, their top right corners together.
    pub fn overlay(&mut self, other: &mut Canvas, alpha: f32) {
        if alpha.is_nan() || alpha <= 0.0 {
            return;
        }
        let (width, from) = (self.width as usize, other.width as usize);
        let shared = width.min(from);
        let rows = self.height.min(other.height) as usize;
        let source = other.pixels();
        let pixels = self.pixels();
        for y in 0..rows {
            let below = &mut pixels[(y + 1) * width - shared..(y + 1) * width];
            let above = &source[(y + 1) * from - shared..(y + 1) * from];
            if alpha >= 1.0 {
                below.copy_from_slice(above);
            } else {
                overlay_row(below, above, alpha);
            }
        }
    }

    /// Right-pointing triangle filling `rect`.
    pub fn fill_play(&mut self, rect: RECT, color: u32) {
        let (left, right) = (rect.left as f32, rect.right as f32);
        let half_h = (rect.bottom - rect.top) as f32 / 2.0;
        let cy = rect.top as f32 + half_h;
        let run = right - left;
        let edge = run.hypot(half_h);
        self.fill_shape(rect, color, |x, y| {
            let slanted = ((x - left) * half_h + (y - cy).abs() * run - run * half_h) / edge;
            slanted.max(left - x)
        });
    }

    /// Alpha-blend a square, straight-alpha BGRA image.
    pub fn draw_bgra(&mut self, left: i32, top: i32, size: i32, image: &[u8]) {
        let (width, height) = (self.width, self.height);
        let pixels = self.pixels();
        for (i, src) in image.as_chunks::<4>().0.iter().enumerate() {
            let x = left + i as i32 % size;
            let y = top + i as i32 / size;
            if (0..width).contains(&x) && (0..height).contains(&y) {
                let color = (src[2] as u32) << 16 | (src[1] as u32) << 8 | src[0] as u32;
                let px = &mut pixels[(y * width + x) as usize];
                *px = blend(*px, color, src[3] as f32 / 255.0);
            }
        }
    }

    pub fn text(&self, text: &str, rect: RECT, font: HFONT, color: u32, format: DRAW_TEXT_FORMAT) {
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        if wide.is_empty() {
            return;
        }
        let mut rect = rect;
        unsafe {
            let old = SelectObject(self.dc, HGDIOBJ(font.0));
            SetTextColor(self.dc, colorref(color));
            DrawTextW(
                self.dc,
                &mut wide,
                &mut rect,
                format | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(self.dc, old);
        }
    }

    /// Draw `text` over as many lines as it needs, from the top of `rect`.
    pub fn wrapped_text(&self, text: &str, rect: RECT, font: HFONT, color: u32) {
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        if wide.is_empty() {
            return;
        }
        let mut rect = rect;
        unsafe {
            let old = SelectObject(self.dc, HGDIOBJ(font.0));
            SetTextColor(self.dc, colorref(color));
            DrawTextW(self.dc, &mut wide, &mut rect, WRAPPED);
            SelectObject(self.dc, old);
        }
    }

    /// Copy the whole canvas onto `target` with its top-left corner at (x, y).
    pub fn copy_to(&self, target: HDC, x: i32, y: i32) {
        unsafe {
            let _ = BitBlt(
                target,
                x,
                y,
                self.width,
                self.height,
                Some(self.dc),
                0,
                0,
                SRCCOPY,
            );
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old_bitmap);
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_preserves_the_endpoints_and_rounds_half_up() {
        let mut target = Canvas::new(4, 4).unwrap();
        let mut source = Canvas::new(4, 4).unwrap();
        target.clear(0x112233);
        source.clear(0xaabbcc);
        target.overlay(&mut source, 0.0);
        assert_eq!(target.pixels(), &[0x112233; 16]);
        target.overlay(&mut source, 0.5);
        assert_eq!(target.pixels(), &[0x5e6f80; 16]);
        target.overlay(&mut source, 1.0);
        assert_eq!(target.pixels(), source.pixels());
    }

    #[test]
    fn fractional_overlay_matches_the_original_blend_for_every_channel_pair() {
        for alpha in [
            f32::EPSILON,
            0.001,
            0.07,
            0.125,
            0.25,
            1.0 / 3.0,
            0.5_f32.next_down(),
            0.5,
            0.5_f32.next_up(),
            0.73,
            0.85,
            0.999,
            1.0_f32.next_down(),
        ] {
            for a in 0..=255 {
                for b in 0..=255 {
                    let under = 0xff000000 | (b << 16) | (a << 8) | a;
                    let over = (a << 16) | ((255 - b) << 8) | b;
                    let mut row = [under];
                    overlay_row(&mut row, &[over], alpha);
                    assert_eq!(row[0], blend(under, over, alpha), "{a} to {b} at {alpha}");
                }
            }
        }
    }

    #[test]
    fn wrapped_height_grows_with_the_text_and_breaks_long_words() {
        let dc = MemoryDc::new().unwrap();
        let font = create_font("Segoe UI", 13, 400, 96);
        let line = line_height(font);
        let height = |text: &str| wrapped_text_height(*dc, font, text, 200);
        assert_eq!(height(""), 0);
        assert_eq!(height("Short"), line);
        assert!(height("Several words that cannot possibly fit on a single line here") >= 2 * line);
        assert!(height(&"x".repeat(100)) >= 2 * line);
        delete_fonts(&[font]);
    }
}

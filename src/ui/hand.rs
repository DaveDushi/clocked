//! The open and closed hand shown over something that can be dragged. Windows
//! has no such cursors of its own.

use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
use windows::Win32::UI::WindowsAndMessaging::{DestroyCursor, HCURSOR, SM_CXCURSOR};

/// The drawing below is on a square of this size.
const SIDE: f32 = 32.0;
const OUTLINE: f32 = 1.1;

/// A line with round ends: from, to, and half its thickness.
type Finger = ((f32, f32), (f32, f32), f32);

const OPEN: [Finger; 5] = [
    ((10.2, 18.0), (10.2, 9.6), 1.5),
    ((14.1, 18.0), (14.1, 7.4), 1.5),
    ((18.0, 18.0), (18.0, 7.9), 1.5),
    ((21.9, 18.0), (21.9, 10.4), 1.5),
    ((10.5, 21.5), (6.6, 16.6), 1.6),
];
const CLOSED: [Finger; 5] = [
    ((10.2, 17.0), (10.2, 14.4), 1.5),
    ((14.1, 17.0), (14.1, 13.4), 1.5),
    ((18.0, 17.0), (18.0, 13.6), 1.5),
    ((21.9, 17.0), (21.9, 14.6), 1.5),
    ((10.5, 21.0), (8.2, 18.6), 1.6),
];
/// Left, top, right, bottom and corner radius of the palm.
const PALM: (f32, f32, f32, f32, f32) = (8.7, 17.0, 23.4, 26.0, 4.2);

/// Distance from the hand's edge in units of the drawing, negative inside.
fn distance(fingers: &[Finger], x: f32, y: f32) -> f32 {
    let (left, top, right, bottom, radius) = PALM;
    let dx = (x - (left + right) / 2.0).abs() - ((right - left) / 2.0 - radius);
    let dy = (y - (top + bottom) / 2.0).abs() - ((bottom - top) / 2.0 - radius);
    let palm = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
    let finger = |&((ax, ay), (bx, by), half): &Finger| {
        let (dx, dy) = (bx - ax, by - ay);
        let along = ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy);
        let along = along.clamp(0.0, 1.0);
        (x - ax - along * dx).hypot(y - ay - along * dy) - half
    };
    fingers.iter().map(finger).fold(palm, f32::min)
}

/// White with a dark outline, as BGRA.
fn draw(closed: bool, size: usize) -> Vec<u8> {
    let fingers = if closed { &CLOSED } else { &OPEN };
    let unit = size as f32 / SIDE;
    let mut image = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let at = |v: usize| (v as f32 + 0.5) / unit;
            let edge = distance(fingers, at(x), at(y)) * unit;
            let cover = |edge: f32| (0.5 - edge).clamp(0.0, 1.0);
            let shade = 20.0 + 235.0 * cover(edge);
            let alpha = 255.0 * cover(edge - OUTLINE * unit);
            image.extend([shade as u8, shade as u8, shade as u8, alpha as u8]);
        }
    }
    image
}

/// Both cursors for one DPI.
pub struct Hands {
    pub dpi: i32,
    open: Option<HCURSOR>,
    closed: Option<HCURSOR>,
}

impl Hands {
    pub fn new(dpi: i32) -> Self {
        let size = unsafe { GetSystemMetricsForDpi(SM_CXCURSOR, dpi as u32) }.clamp(16, 256);
        let cursor = |closed| {
            let image = draw(closed, size as usize);
            let middle = size as u32 / 2;
            crate::tray::icon_from_bgra(&image, size as u32, Some((middle, middle)))
                .map(|icon| HCURSOR(icon.0))
        };
        Self {
            dpi,
            open: cursor(false),
            closed: cursor(true),
        }
    }

    pub fn get(&self, closed: bool) -> Option<HCURSOR> {
        if closed {
            self.closed
        } else {
            self.open
        }
    }
}

impl Drop for Hands {
    fn drop(&mut self) {
        for cursor in [self.open, self.closed].into_iter().flatten() {
            unsafe {
                let _ = DestroyCursor(cursor);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hands_fit_and_become_cursors() {
        for size in [32, 48, 64] {
            for closed in [false, true] {
                let image = draw(closed, size);
                let alpha = |x: usize, y: usize| image[(y * size + x) * 4 + 3];
                let last = size - 1;
                assert!((0..size).all(|i| {
                    alpha(i, 0) == 0
                        && alpha(i, last) == 0
                        && alpha(0, i) == 0
                        && alpha(last, i) == 0
                }));
                assert_eq!(alpha(size / 2, size * 5 / 8), 255);
            }
        }
        let hands = Hands::new(96);
        assert!(hands.get(false).is_some() && hands.get(true).is_some());
    }
}

//! The Clocked icon with its tracking state, for the Windows tray and the Mac
//! menu bar.

use crate::desktop::{format_duration, DesktopState};

/// Visual state reflected in the system-tray icon and flyout header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayState {
    Tracking,
    Paused,
    Idle,
}

impl TrayState {
    pub fn of(core: &DesktopState) -> Self {
        if core.is_paused() {
            Self::Paused
        } else if core.is_clocked_in() {
            Self::Tracking
        } else {
            Self::Idle
        }
    }

    /// The text shown when the pointer rests on the icon.
    pub fn tip(self, today_secs: i64) -> String {
        let state = match self {
            Self::Tracking => "tracking",
            Self::Paused => "paused",
            Self::Idle => "idle",
        };
        format!("clocked · {state} · {}", format_duration(today_secs))
    }
}

/// Render a supersampled 32-bit BGRA clock icon at `size x size` pixels.
///
/// When `state` is `None`, renders the clean unbadged Clocked icon (used for
/// the flyout header logo). When `Some`, adds the matching visual state
/// styling and corner status badge.
pub fn render_icon_bgra(size: usize, state: Option<TrayState>) -> Vec<u8> {
    let mut out = vec![0u8; size * size * 4];
    if size == 0 {
        return out;
    }

    let (face, rim, hand_min, hand_hr, base_alpha) = match state {
        None | Some(TrayState::Tracking) => (
            [10.0f32, 11.0, 16.0],
            [245.0, 166.0, 60.0],
            [241.0, 180.0, 107.0],
            [245.0, 166.0, 60.0],
            1.0f32,
        ),
        Some(TrayState::Paused) => (
            [31.0, 34.0, 42.0],
            [148.0, 153.0, 168.0],
            [164.0, 170.0, 184.0],
            [148.0, 153.0, 168.0],
            1.0,
        ),
        Some(TrayState::Idle) => (
            [38.0, 41.0, 51.0],
            [123.0, 129.0, 145.0],
            [148.0, 153.0, 168.0],
            [148.0, 153.0, 168.0],
            0.78,
        ),
    };

    const SUB: usize = 4;
    let inv_size = 32.0 / (size as f32);
    let inv_samples = 1.0 / ((SUB * SUB) as f32);

    for py in 0..size {
        for px in 0..size {
            let mut pr = 0.0f32;
            let mut pg = 0.0f32;
            let mut pb = 0.0f32;
            let mut pa = 0.0f32;

            for sy in 0..SUB {
                let y = (py as f32 + (sy as f32 + 0.5) / SUB as f32) * inv_size;
                for sx in 0..SUB {
                    let x = (px as f32 + (sx as f32 + 0.5) / SUB as f32) * inv_size;

                    let mut col = [0.0f32; 3];
                    let mut a = 0.0f32;

                    // Clock face + rim (32x32 viewBox centered at 16,16).
                    let dx = x - 16.0;
                    let dy = y - 16.0;
                    let dist = (dx * dx + dy * dy).sqrt();
                    if dist <= 14.5 {
                        a = base_alpha;
                        if dist >= 11.9 {
                            col = rim;
                        } else {
                            col = face;
                            // Minute hand: (16,16) -> (16, 7.5), radius 1.05
                            if seg_dist(x, y, 16.0, 16.0, 16.0, 7.5) <= 1.05 {
                                col = hand_min;
                            }
                            // Hour hand: (16,16) -> (20.2, 21.8), radius 1.2
                            if seg_dist(x, y, 16.0, 16.0, 20.2, 21.8) <= 1.20 {
                                col = hand_hr;
                            }
                            // Center hub
                            if dist <= 1.75 {
                                col = hand_min;
                            }
                        }
                    }

                    // Corner status badge (drawn crisp at full alpha over the clock).
                    match state {
                        Some(TrayState::Tracking) => {
                            let bd = ((x - 24.5).powi(2) + (y - 24.5).powi(2)).sqrt();
                            if bd <= 7.2 {
                                a = 1.0;
                                col = if bd <= 5.3 {
                                    [34.0, 197.0, 94.0] // #22c55e
                                } else {
                                    [10.0, 11.0, 16.0] // crisp dark halo
                                };
                            }
                        }
                        Some(TrayState::Paused) => {
                            let bd = ((x - 24.0).powi(2) + (y - 24.0).powi(2)).sqrt();
                            if bd <= 7.8 {
                                a = 1.0;
                                if bd <= 6.3 {
                                    let in_left =
                                        (21.2..=23.3).contains(&x) && (20.6..=27.4).contains(&y);
                                    let in_right =
                                        (24.7..=26.8).contains(&x) && (20.6..=27.4).contains(&y);
                                    col = if in_left || in_right {
                                        [17.0, 18.0, 22.0]
                                    } else {
                                        [245.0, 166.0, 60.0] // #f5a63c
                                    };
                                } else {
                                    col = [24.0, 26.0, 32.0];
                                }
                            }
                        }
                        Some(TrayState::Idle) | None => {}
                    }

                    pr += col[0] * a;
                    pg += col[1] * a;
                    pb += col[2] * a;
                    pa += a;
                }
            }

            let alpha = pa * inv_samples;
            let idx = (py * size + px) * 4;
            if alpha > 0.001 {
                let r = (pr / pa).clamp(0.0, 255.0).round() as u8;
                let g = (pg / pa).clamp(0.0, 255.0).round() as u8;
                let b = (pb / pa).clamp(0.0, 255.0).round() as u8;
                let a = (alpha * 255.0).clamp(0.0, 255.0).round() as u8;
                out[idx] = b;
                out[idx + 1] = g;
                out[idx + 2] = r;
                out[idx + 3] = a;
            }
        }
    }

    out
}

fn seg_dist(px: f32, py: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len_sq = dx * dx + dy * dy;
    if len_sq == 0.0 {
        return ((px - x1).powi(2) + (py - y1).powi(2)).sqrt();
    }
    let t = (((px - x1) * dx + (py - y1) * dy) / len_sq).clamp(0.0, 1.0);
    let proj_x = x1 + t * dx;
    let proj_y = y1 + t * dy;
    ((px - proj_x).powi(2) + (py - proj_y).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_distinct_bgra_icons_for_each_state() {
        let tracking = render_icon_bgra(24, Some(TrayState::Tracking));
        let paused = render_icon_bgra(24, Some(TrayState::Paused));
        let idle = render_icon_bgra(24, Some(TrayState::Idle));
        let plain = render_icon_bgra(24, None);

        assert_eq!(tracking.len(), 24 * 24 * 4);
        assert_ne!(tracking, paused);
        assert_ne!(tracking, idle);
        assert_ne!(paused, idle);
        assert_ne!(tracking, plain);

        // Tracking badge at bottom-right should include green pixels (#22c55e).
        let has_green = tracking
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[3] > 200 && px[1] > 170 && px[2] < 80 && px[0] < 120);
        assert!(has_green, "tracking icon should contain green status dot");

        // Paused badge should include amber pixels in bottom-right quadrant.
        let mut paused_amber = false;
        for y in 14..24 {
            for x in 14..24 {
                let i = (y * 24 + x) * 4;
                if paused[i + 3] > 200 && paused[i + 2] > 200 && paused[i + 1] > 130 {
                    paused_amber = true;
                }
            }
        }
        assert!(paused_amber, "paused icon should contain amber pause badge");
    }
}

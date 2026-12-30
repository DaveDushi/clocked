//! The Clocked icon with its tracking state, for the Windows tray and the Mac
//! menu bar.

use crate::desktop::{format_duration, DesktopState};

/// Visual state reflected in the system-tray icon and flyout header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayState {
    ClockedIn,
    ClockedOut,
    Tracking,
    Paused,
    Idle,
}

impl TrayState {
    pub fn of(core: &DesktopState) -> Self {
        Self::from_flags(core.is_manual(), core.is_paused(), core.is_clocked_in())
    }

    pub fn from_flags(manual: bool, paused: bool, clocked_in: bool) -> Self {
        match (manual, paused, clocked_in) {
            (true, _, true) => Self::ClockedIn,
            (true, _, false) => Self::ClockedOut,
            (false, true, _) => Self::Paused,
            (false, false, true) => Self::Tracking,
            (false, false, false) => Self::Idle,
        }
    }

    /// The text shown when the pointer rests on the icon.
    pub fn tip(self, today_secs: i64) -> String {
        let state = match self {
            Self::ClockedIn => "Clocked in",
            Self::ClockedOut => "Clocked out",
            Self::Tracking => "tracking",
            Self::Paused => "paused",
            Self::Idle => "idle",
        };
        format!("clocked · {state} · {}", format_duration(today_secs))
    }
}

/// Render a supersampled 32-bit BGRA clock icon at `size x size` pixels.
///
/// It is in colour while tracking and as the logo (`None`), and grey otherwise.
pub fn render_icon_bgra(size: usize, state: Option<TrayState>) -> Vec<u8> {
    let mut out = vec![0u8; size * size * 4];
    if size == 0 {
        return out;
    }

    let (face, rim, hand_min, hand_hr) = match state {
        None | Some(TrayState::Tracking | TrayState::ClockedIn) => (
            [10.0f32, 11.0, 16.0],
            [245.0, 166.0, 60.0],
            [241.0, 180.0, 107.0],
            [245.0, 166.0, 60.0],
        ),
        Some(TrayState::Paused | TrayState::Idle | TrayState::ClockedOut) => (
            [31.0, 34.0, 42.0],
            [148.0, 153.0, 168.0],
            [164.0, 170.0, 184.0],
            [148.0, 153.0, 168.0],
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
                        a = 1.0;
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
    fn state_follows_the_flags() {
        for (manual, paused, clocked_in, state) in [
            (false, false, true, TrayState::Tracking),
            (false, false, false, TrayState::Idle),
            (false, true, true, TrayState::Paused),
            (false, true, false, TrayState::Paused),
            (true, false, true, TrayState::ClockedIn),
            (true, false, false, TrayState::ClockedOut),
        ] {
            assert_eq!(TrayState::from_flags(manual, paused, clocked_in), state);
        }
    }

    #[test]
    fn icon_is_coloured_only_while_tracking() {
        let tracking = render_icon_bgra(24, Some(TrayState::Tracking));
        let paused = render_icon_bgra(24, Some(TrayState::Paused));
        let idle = render_icon_bgra(24, Some(TrayState::Idle));

        assert_eq!(tracking.len(), 24 * 24 * 4);
        assert_eq!(tracking, render_icon_bgra(24, None));
        assert_eq!(paused, idle);
        let vivid = |icon: &[u8]| {
            icon.as_chunks::<4>()
                .0
                .iter()
                .any(|px| px[3] > 200 && px[2].abs_diff(px[0]) > 100)
        };
        assert!(vivid(&tracking));
        assert!(!vivid(&paused));
    }
}

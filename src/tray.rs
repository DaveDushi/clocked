//! System-tray icon (Shell_NotifyIcon) hosted on the app's hidden window,
//! with state-aware badged icons (Tracking / Paused / Idle).

use core::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconGetRect, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP,
    NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, GetSystemMetrics, LoadIconW, LoadImageW, HICON, ICONINFO,
    IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, SM_CXSMICON, SM_CYSMICON,
};

pub const TRAY_UID: u32 = 1;

/// Icon resource id embedded by `build.rs` (see `set_icon_with_id(.., "1")`).
const ICON_RES_ID: u16 = 1;

/// Visual state reflected in the system-tray icon and flyout header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayState {
    Tracking,
    Paused,
    Idle,
}

/// Cached `HICON` handles for each tracking state. Destroyed cleanly on drop.
pub struct TrayIcons {
    tracking: HICON,
    paused: HICON,
    idle: HICON,
    owned: bool,
}

impl TrayIcons {
    /// Render crisp DPI-matched state icons, falling back to the embedded
    /// resource icon if GDI icon creation fails.
    pub fn new() -> Self {
        let size = unsafe {
            let cx = GetSystemMetrics(SM_CXSMICON);
            let cy = GetSystemMetrics(SM_CYSMICON);
            cx.max(cy).clamp(16, 64) as usize
        };
        if let (Some(tracking), Some(paused), Some(idle)) = (
            create_hicon(size, Some(TrayState::Tracking)),
            create_hicon(size, Some(TrayState::Paused)),
            create_hicon(size, Some(TrayState::Idle)),
        ) {
            return Self {
                tracking,
                paused,
                idle,
                owned: true,
            };
        }
        let fallback = load_app_icon();
        Self {
            tracking: fallback,
            paused: fallback,
            idle: fallback,
            owned: false,
        }
    }

    pub fn for_state(&self, state: TrayState) -> HICON {
        match state {
            TrayState::Tracking => self.tracking,
            TrayState::Paused => self.paused,
            TrayState::Idle => self.idle,
        }
    }
}

impl Drop for TrayIcons {
    fn drop(&mut self) {
        if self.owned {
            unsafe {
                let _ = DestroyIcon(self.tracking);
                let _ = DestroyIcon(self.paused);
                let _ = DestroyIcon(self.idle);
            }
        }
    }
}

/// Load the embedded app icon at the tray's small-icon size, falling back to
/// the stock application icon if the resource can't be loaded.
fn load_app_icon() -> HICON {
    unsafe {
        if let Ok(module) = GetModuleHandleW(None) {
            let cx = GetSystemMetrics(SM_CXSMICON);
            let cy = GetSystemMetrics(SM_CYSMICON);
            if let Ok(handle) = LoadImageW(
                Some(HINSTANCE(module.0)),
                PCWSTR(ICON_RES_ID as usize as *const u16),
                IMAGE_ICON,
                cx,
                cy,
                LR_DEFAULTCOLOR,
            ) {
                if !handle.is_invalid() {
                    return HICON(handle.0);
                }
            }
        }
        LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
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

fn create_hicon(size: usize, state: Option<TrayState>) -> Option<HICON> {
    icon_from_bgra(&render_icon_bgra(size, state), size as u32, None)
}

/// Make an icon of a square image, or a cursor that points with `hotspot`.
pub fn icon_from_bgra(bgra: &[u8], size: u32, hotspot: Option<(u32, u32)>) -> Option<HICON> {
    assert_eq!(bgra.len(), (size * size * 4) as usize);
    let (x, y) = hotspot.unwrap_or_default();
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32), // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let mut bits: *mut c_void = std::ptr::null_mut();
        let hbm_color = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if hbm_color.is_invalid() || bits.is_null() {
            return None;
        }
        std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits as *mut u8, bgra.len());

        let hbm_mask = CreateBitmap(size as i32, size as i32, 1, 1, None);
        if hbm_mask.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(hbm_color.0));
            return None;
        }

        let info = ICONINFO {
            fIcon: hotspot.is_none().into(),
            xHotspot: x,
            yHotspot: y,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(HGDIOBJ(hbm_color.0));
        let _ = DeleteObject(HGDIOBJ(hbm_mask.0));
        icon.filter(|h| !h.is_invalid())
    }
}

/// Build the notify-icon data. `callback_msg` is the message the shell will
/// send to our window on mouse events over the icon.
pub fn build(hwnd: HWND, callback_msg: u32, initial_icon: HICON) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: callback_msg,
        hIcon: initial_icon,
        ..Default::default()
    };
    set_tip(&mut nid, "clocked");
    nid
}

/// Query the screen rectangle of our system-tray icon (used to anchor the flyout).
pub fn icon_rect(hwnd: HWND) -> Option<RECT> {
    let id = NOTIFYICONIDENTIFIER {
        cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        ..Default::default()
    };
    unsafe { Shell_NotifyIconGetRect(&id).ok() }
}

/// Set the hover tooltip (max 127 UTF-16 code units).
pub fn set_tip(nid: &mut NOTIFYICONDATAW, text: &str) {
    let mut buf: Vec<u16> = text.encode_utf16().take(127).collect();
    buf.push(0);
    nid.szTip = [0u16; 128];
    nid.szTip[..buf.len()].copy_from_slice(&buf);
}

/// Copy `text` into a fixed-size UTF-16 field, truncating and null-terminating.
fn fill(dst: &mut [u16], text: &str) {
    let cap = dst.len().saturating_sub(1);
    let mut buf: Vec<u16> = text.encode_utf16().take(cap).collect();
    buf.push(0);
    dst[..buf.len()].copy_from_slice(&buf);
}

/// Show a one-shot balloon notification without disturbing the persistent icon
/// state (works on a temporary copy of the notify-icon data).
pub fn notify(nid: &NOTIFYICONDATAW, title: &str, msg: &str) {
    let mut n = *nid;
    n.uFlags |= NIF_INFO;
    n.dwInfoFlags = NIIF_INFO;
    fill(&mut n.szInfoTitle, title);
    fill(&mut n.szInfo, msg);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &n);
    }
}

pub fn add(nid: &NOTIFYICONDATAW) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, nid);
    }
}

pub fn modify(nid: &NOTIFYICONDATAW) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, nid);
    }
}

pub fn remove(nid: &NOTIFYICONDATAW) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, nid);
    }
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

//! System-tray icon (Shell_NotifyIcon) hosted on the app's hidden window,
//! with state-aware badged icons (Tracking / Paused / Idle).

use core::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, MonitorFromPoint, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HGDIOBJ, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconGetRect, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP,
    NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, LoadIconW, LoadImageW, HICON, ICONINFO, IDI_APPLICATION,
    IMAGE_ICON, LR_DEFAULTCOLOR, SM_CXSMICON, SM_CYSMICON,
};

use crate::icon::{render_icon_bgra, TrayState};
use crate::ui::window::monitor_dpi;

pub const TRAY_UID: u32 = 1;

/// Icon resource id embedded by `build.rs` (see `set_icon_with_id(.., "1")`).
const ICON_RES_ID: u16 = 1;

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
        let (cx, cy) = unsafe {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let dpi = monitor_dpi(monitor).unwrap_or(96) as u32;
            (
                GetSystemMetricsForDpi(SM_CXSMICON, dpi),
                GetSystemMetricsForDpi(SM_CYSMICON, dpi),
            )
        };
        let size = cx.max(cy).clamp(16, 64) as usize;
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
        let fallback = load_app_icon(cx, cy);
        Self {
            tracking: fallback,
            paused: fallback,
            idle: fallback,
            owned: false,
        }
    }

    pub fn for_state(&self, state: TrayState) -> HICON {
        match state {
            TrayState::Tracking | TrayState::ClockedIn => self.tracking,
            TrayState::Paused => self.paused,
            TrayState::Idle | TrayState::ClockedOut => self.idle,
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
fn load_app_icon(cx: i32, cy: i32) -> HICON {
    unsafe {
        if let Ok(module) = GetModuleHandleW(None) {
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

pub fn modify(nid: &NOTIFYICONDATAW) -> bool {
    unsafe { Shell_NotifyIconW(NIM_MODIFY, nid).as_bool() }
}

pub fn remove(nid: &NOTIFYICONDATAW) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, nid);
    }
}

//! Window plumbing: DPI awareness, monitors, DWM attributes and animation.

use core::ffi::c_void;
use std::time::{Duration, Instant};

use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, InvalidateRect, HMONITOR, MONITORINFO};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SPI_GETSCREENREADER,
    SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

/// Makes the current thread per-monitor DPI aware until dropped. The process has
/// no DPI manifest, so windows created outside this scope are bitmap-stretched.
/// The main loop holds a scope from before it creates the hidden tray window.
pub struct DpiScope(DPI_AWARENESS_CONTEXT);

impl DpiScope {
    pub fn enter() -> Self {
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for DpiScope {
    fn drop(&mut self) {
        // Null means the switch failed, so there is nothing to restore.
        if !self.0 .0.is_null() {
            unsafe {
                SetThreadDpiAwarenessContext(self.0);
            }
        }
    }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

pub fn work_area(monitor: HMONITOR) -> Option<RECT> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then_some(info.rcWork)
}

/// Effective DPI of `monitor`, or `None` when Windows does not report one.
pub fn monitor_dpi(monitor: HMONITOR) -> Option<i32> {
    let (mut dpi, mut dpi_y) = (0u32, 0u32);
    unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y) }.ok()?;
    (dpi != 0).then_some(dpi as i32)
}

/// Set a DWM attribute. Returns false on Windows versions that lack it.
pub fn set_dwm_attribute<T>(hwnd: HWND, attr: DWMWINDOWATTRIBUTE, value: T) -> bool {
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attr,
            &value as *const T as *const c_void,
            std::mem::size_of::<T>() as u32,
        )
        .is_ok()
    }
}

fn system_flag(action: SYSTEM_PARAMETERS_INFO_ACTION, default: bool) -> bool {
    let mut on = BOOL::from(default);
    unsafe {
        let _ = SystemParametersInfoW(
            action,
            0,
            Some(&mut on as *mut BOOL as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    on.as_bool()
}

pub fn animations_enabled() -> bool {
    system_flag(SPI_GETCLIENTAREAANIMATION, true)
}

pub fn screen_reader_active() -> bool {
    system_flag(SPI_GETSCREENREADER, false)
}

/// Progress along the CSS curve `cubic-bezier(x1, 0, x2, 1)` at time `t` in 0..=1.
pub fn ease(t: f32, x1: f32, x2: f32) -> f32 {
    if t <= 0.0 || t >= 1.0 {
        return t.clamp(0.0, 1.0);
    }
    let x = |s: f32| {
        let r = 1.0 - s;
        3.0 * r * r * s * x1 + 3.0 * r * s * s * x2 + s * s * s
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..16 {
        let middle = (low + high) / 2.0;
        if x(middle) < t {
            low = middle;
        } else {
            high = middle;
        }
    }
    let s = (low + high) / 2.0;
    s * s * (3.0 - 2.0 * s)
}

/// Eased progress in 0..=1 of an animation that began at `start`.
pub fn progress(start: Instant, length: Duration) -> f32 {
    let t = (start.elapsed().as_secs_f32() / length.as_secs_f32()).min(1.0);
    1.0 - (1.0 - t).powi(3)
}

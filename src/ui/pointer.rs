//! Hover and press tracking for painted controls.

use windows::Win32::Foundation::{HWND, LPARAM, POINT};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// Client coordinates carried by a mouse message.
pub fn point_from(lp: LPARAM) -> POINT {
    POINT {
        x: (lp.0 & 0xFFFF) as i16 as i32,
        y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
    }
}

/// Live cursor position in screen coordinates.
pub fn cursor_pos() -> POINT {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    pt
}

/// Live cursor position in client coordinates.
pub fn client_cursor_pos(hwnd: HWND) -> POINT {
    let mut pt = cursor_pos();
    unsafe {
        let _ = ScreenToClient(hwnd, &mut pt);
    }
    pt
}

/// Ask for one `WM_MOUSELEAVE` when the pointer leaves the window.
pub fn track_leave(hwnd: HWND) {
    let mut event = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    unsafe {
        let _ = TrackMouseEvent(&mut event);
    }
}

/// Which control the pointer is over and which one is held down.
#[derive(Debug, Clone, Copy)]
pub struct Pointer<T> {
    pub hover: Option<T>,
    pub pressed: Option<T>,
    inside: bool,
}

impl<T> Default for Pointer<T> {
    fn default() -> Self {
        Self {
            hover: None,
            pressed: None,
            inside: false,
        }
    }
}

impl<T: Copy + PartialEq> Pointer<T> {
    pub fn is_inside(&self) -> bool {
        self.inside
    }

    /// Returns whether to repaint and whether the pointer has just entered.
    pub fn moved(&mut self, hit: Option<T>) -> (bool, bool) {
        let changed = std::mem::replace(&mut self.hover, hit) != hit;
        let entered = !std::mem::replace(&mut self.inside, true);
        (changed, entered)
    }

    pub fn left(&mut self) {
        self.inside = false;
        self.hover = None;
    }

    /// End a press at `hit`. `None` when nothing was pressed, otherwise the
    /// control that was clicked, if the pointer was still on it.
    pub fn released(&mut self, hit: Option<T>) -> Option<Option<T>> {
        let pressed = self.pressed.take()?;
        Some((hit == Some(pressed)).then_some(pressed))
    }

    /// Forget controls that no longer respond.
    pub fn retain(&mut self, enabled: impl Fn(&T) -> bool) {
        self.hover = self.hover.filter(&enabled);
        self.pressed = self.pressed.filter(&enabled);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_needs_the_press_and_the_release_on_the_same_control() {
        let mut pointer = Pointer::default();
        assert_eq!(pointer.moved(Some(1)), (true, true));
        assert_eq!(pointer.moved(Some(1)), (false, false));
        assert_eq!(pointer.released(Some(1)), None);
        pointer.pressed = Some(1);
        assert_eq!(pointer.released(Some(1)), Some(Some(1)));
        pointer.pressed = Some(1);
        assert_eq!(pointer.released(Some(2)), Some(None));
        pointer.pressed = Some(1);
        pointer.retain(|hit| *hit != 1);
        assert_eq!((pointer.hover, pointer.pressed), (None, None));
        pointer.left();
        assert!(!pointer.is_inside());
    }
}

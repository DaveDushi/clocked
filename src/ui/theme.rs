//! Colours shared by the painted windows. Colours are 0xRRGGBB, which is also
//! the native pixel layout of [`super::gdi::Canvas`].

use windows::Win32::Foundation::COLORREF;

pub const AMBER: u32 = 0xF5A63C;
pub const GREEN: u32 = 0x22C55E;
/// Text on amber.
pub const INK: u32 = 0x111216;

pub fn colorref(rgb: u32) -> COLORREF {
    COLORREF((rgb & 0xFF) << 16 | (rgb & 0xFF00) | (rgb >> 16) & 0xFF)
}

/// Parse `#rrggbb`.
pub fn parse_hex(color: &str) -> Option<u32> {
    let digits = color.strip_prefix('#').filter(|d| d.len() == 6)?;
    u32::from_str_radix(digits, 16).ok()
}

/// Mix `over` onto `under` with `alpha` in 0..=1.
pub fn blend(under: u32, over: u32, alpha: f32) -> u32 {
    let channel = |shift: u32| {
        let a = ((under >> shift) & 0xFF) as f32;
        let b = ((over >> shift) & 0xFF) as f32;
        ((a + (b - a) * alpha).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

pub fn is_dark_theme() -> bool {
    let light = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize")
        .and_then(|key| {
            key.get_value::<u32, _>("SystemUsesLightTheme")
                .or_else(|_| key.get_value::<u32, _>("AppsUseLightTheme"))
        })
        .unwrap_or(1);
    light == 0
}

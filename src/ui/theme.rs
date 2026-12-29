//! Colours shared by the painted windows. Colours are 0xRRGGBB, which is also
//! the native pixel layout of [`super::gdi::Canvas`].

use std::sync::atomic::{AtomicU8, Ordering};

use rusqlite::Connection;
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

const META_THEME: &str = "theme";
/// The choice in use, as an index into [`Theme::ALL`].
static CHOICE: AtomicU8 = AtomicU8::new(0);

/// Which colours the painted windows use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Theme {
    /// The same as the taskbar.
    #[default]
    Windows,
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [Self; 3] = [Self::Windows, Self::Light, Self::Dark];

    fn key(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn load(conn: &Connection) -> rusqlite::Result<Self> {
        let key = crate::db::meta_get(conn, META_THEME)?.unwrap_or_default();
        let known = Self::ALL.into_iter().find(|theme| theme.key() == key);
        Ok(known.unwrap_or_default())
    }

    pub fn save(self, conn: &Connection) -> rusqlite::Result<()> {
        crate::db::meta_set(conn, META_THEME, self.key())
    }

    /// Use this from now on. Windows that are open have to be told to look again.
    pub fn apply(self) {
        CHOICE.store(self as u8, Ordering::Relaxed);
    }
}

/// Colours of the tray popup and of the cards and rail at the screen edge.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub card: u32,
    pub border: u32,
    pub text: u32,
    pub text_dim: u32,
    pub divider: u32,
    /// Behind what the pointer is on, and plain buttons.
    pub hover: u32,
    /// Amber that can be read on `card`.
    pub accent: u32,
    /// Behind the project being worked on.
    pub active: u32,
    /// The part of the hour ring still to come.
    pub track: u32,
    /// Blended over a fill to make it stand out.
    pub lift: u32,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                card: 0x1E2028,
                border: 0x313440,
                text: 0xF3F4F6,
                text_dim: 0x9BA1B0,
                divider: 0x2E313D,
                hover: 0x2B2E3A,
                accent: AMBER,
                active: 0x382D1F,
                track: 0x454957,
                lift: 0xFFFFFF,
            }
        } else {
            Self {
                card: 0xFCFBF9,
                border: 0xE4E2DC,
                text: 0x18181B,
                text_dim: 0x646873,
                divider: 0xE8E6E0,
                hover: 0xEFECE6,
                accent: 0xB4690E,
                active: 0xFDF0DB,
                track: 0xDEDAD1,
                lift: 0x000000,
            }
        }
    }
}

pub fn is_dark_theme() -> bool {
    match Theme::ALL.get(CHOICE.load(Ordering::Relaxed) as usize) {
        Some(Theme::Light) => return false,
        Some(Theme::Dark) => return true,
        _ => {}
    }
    let light = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize")
        .and_then(|key| {
            key.get_value::<u32, _>("SystemUsesLightTheme")
                .or_else(|_| key.get_value::<u32, _>("AppsUseLightTheme"))
        })
        .unwrap_or(1);
    light == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_is_remembered() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        assert_eq!(Theme::load(&conn).unwrap(), Theme::Windows);
        for theme in Theme::ALL {
            theme.save(&conn).unwrap();
            assert_eq!(Theme::load(&conn).unwrap(), theme);
        }
    }
}

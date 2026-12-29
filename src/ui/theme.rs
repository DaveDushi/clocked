//! Colours shared by the painted windows. Colours are 0xRRGGBB, which is also
//! the native pixel layout of [`super::gdi::Canvas`].

use std::sync::atomic::{AtomicU8, Ordering};

use rusqlite::Connection;
use windows::core::{w, PCSTR};
use windows::Win32::Foundation::COLORREF;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

pub use crate::palette::*;

pub fn colorref(rgb: u32) -> COLORREF {
    COLORREF((rgb & 0xFF) << 16 | (rgb & 0xFF00) | (rgb >> 16) & 0xFF)
}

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

/// Draw popup menus in the same colours. Windows has no documented way to ask for
/// dark menus; these unnamed `uxtheme.dll` exports are what its own apps use.
pub fn apply_to_menus() {
    const SET_PREFERRED_APP_MODE: usize = 135;
    const FLUSH_MENU_THEMES: usize = 136;
    const FORCE_DARK: i32 = 2;
    const FORCE_LIGHT: i32 = 3;
    unsafe {
        let Ok(uxtheme) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
        else {
            return;
        };
        let export = |ordinal: usize| GetProcAddress(uxtheme, PCSTR(ordinal as *const u8));
        let (Some(set), Some(flush)) = (export(SET_PREFERRED_APP_MODE), export(FLUSH_MENU_THEMES))
        else {
            return;
        };
        let set: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set);
        let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
        set(if is_dark_theme() {
            FORCE_DARK
        } else {
            FORCE_LIGHT
        });
        flush();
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

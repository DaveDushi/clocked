//! How the rail looks on this computer, kept in the local database.

use rusqlite::Connection;

use crate::db::{meta_get, meta_set};

const HIDDEN: &str = "rail_hidden";
const RING: &str = "rail_ring";
const NAME: &str = "rail_name";

/// When the closed rail shows the project's name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ShowName {
    #[default]
    Always,
    /// For a moment after a switch.
    Switching,
    Never,
}

impl ShowName {
    pub const ALL: [Self; 3] = [Self::Always, Self::Switching, Self::Never];

    fn key(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::Switching => "switching",
            Self::Never => "never",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RailPrefs {
    /// Only shown while opened with the shortcut.
    pub hidden: bool,
    /// The closed rail shows today's time as a ring, else the clocked icon.
    pub ring: bool,
    pub name: ShowName,
}

impl Default for RailPrefs {
    fn default() -> Self {
        Self {
            hidden: false,
            ring: true,
            name: ShowName::default(),
        }
    }
}

impl RailPrefs {
    pub fn load(conn: &Connection) -> rusqlite::Result<Self> {
        let name = meta_get(conn, NAME)?.unwrap_or_default();
        let known = ShowName::ALL.into_iter().find(|n| n.key() == name);
        Ok(Self {
            hidden: meta_get(conn, HIDDEN)?.as_deref() == Some("1"),
            ring: meta_get(conn, RING)?.as_deref() != Some("0"),
            name: known.unwrap_or_default(),
        })
    }

    pub fn save(self, conn: &Connection) -> rusqlite::Result<()> {
        meta_set(conn, HIDDEN, if self.hidden { "1" } else { "0" })?;
        meta_set(conn, RING, if self.ring { "1" } else { "0" })?;
        meta_set(conn, NAME, self.name.key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_remembered() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        assert_eq!(RailPrefs::load(&conn).unwrap(), RailPrefs::default());
        for name in ShowName::ALL {
            let prefs = RailPrefs {
                hidden: true,
                ring: false,
                name,
            };
            prefs.save(&conn).unwrap();
            assert_eq!(RailPrefs::load(&conn).unwrap(), prefs);
        }
    }
}

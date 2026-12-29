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

/// What the closed rail shows around today's hours. All but `Off` have a ring for
/// the current hour.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RingStyle {
    #[default]
    Hour,
    /// With a second ring that goes round once a minute.
    Seconds,
    /// With a second ring for the daily goal.
    Goal,
    /// The clocked icon instead.
    Off,
}

impl RingStyle {
    pub const ALL: [Self; 4] = [Self::Hour, Self::Seconds, Self::Goal, Self::Off];

    /// Before there was a choice, `1` and `0` meant on and off.
    fn key(self) -> &'static str {
        match self {
            Self::Hour => "1",
            Self::Seconds => "seconds",
            Self::Goal => "goal",
            Self::Off => "0",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RailPrefs {
    /// Only shown while opened with the shortcut.
    pub hidden: bool,
    pub ring: RingStyle,
    pub name: ShowName,
}

impl RailPrefs {
    pub fn load(conn: &Connection) -> rusqlite::Result<Self> {
        let name = meta_get(conn, NAME)?.unwrap_or_default();
        let known = ShowName::ALL.into_iter().find(|n| n.key() == name);
        let ring = meta_get(conn, RING)?.unwrap_or_default();
        let ring = RingStyle::ALL.into_iter().find(|r| r.key() == ring);
        Ok(Self {
            hidden: meta_get(conn, HIDDEN)?.as_deref() == Some("1"),
            ring: ring.unwrap_or_default(),
            name: known.unwrap_or_default(),
        })
    }

    pub fn save(self, conn: &Connection) -> rusqlite::Result<()> {
        meta_set(conn, HIDDEN, if self.hidden { "1" } else { "0" })?;
        meta_set(conn, RING, self.ring.key())?;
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
            for ring in RingStyle::ALL {
                let prefs = RailPrefs {
                    hidden: true,
                    ring,
                    name,
                };
                prefs.save(&conn).unwrap();
                assert_eq!(RailPrefs::load(&conn).unwrap(), prefs);
            }
        }
    }
}

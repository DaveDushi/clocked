use super::{RailAction, RailPrefs, Start, Strip};
use crate::projects::{self, Choice, Removed, Switched};
use rusqlite::Connection;

pub const META_RAIL_POSITION: &str = "rail_position";
pub const META_RAIL_PINNED: &str = "rail_pinned";

#[derive(Default)]
pub struct Actions {
    last_switch: Option<Switched>,
    last_removed: Option<Removed>,
}

pub enum Change {
    Saved,
    Denied,
    Projects {
        // No change, clear the offer, or show a new offer.
        start: Option<Option<Start>>,
        strip: Option<Strip>,
    },
}

impl Actions {
    pub fn apply(&mut self, conn: &Connection, action: RailAction) -> rusqlite::Result<Change> {
        let now = chrono::Utc::now();
        let mut start = None;
        let strip = match action {
            RailAction::PickTeam | RailAction::Menu | RailAction::TogglePause => {
                return Ok(Change::Saved)
            }
            RailAction::Pinned(pinned) => {
                if pinned {
                    let prefs = RailPrefs {
                        hidden: false,
                        ..RailPrefs::load(conn)?
                    };
                    prefs.save(conn)?;
                }
                crate::db::meta_set(conn, META_RAIL_PINNED, if pinned { "1" } else { "0" })?;
                return Ok(Change::Saved);
            }
            RailAction::Moved(x, y) => {
                crate::db::meta_set(conn, META_RAIL_POSITION, &format!("{x},{y}"))?;
                return Ok(Change::Saved);
            }
            RailAction::Switch(project) => {
                let Some(switched) = projects::switch(conn, project.as_deref(), now)? else {
                    return Ok(Change::Saved);
                };
                start = Some(Some(self.offer_start(switched)));
                None
            }
            RailAction::Choose(name) => match projects::choose(conn, &name, now)? {
                Choice::Switched(switched) => {
                    start = Some(Some(self.offer_start(switched)));
                    None
                }
                Choice::AlreadyActive => return Ok(Change::Saved),
                Choice::NotAllowed | Choice::InvalidName => {
                    return Ok(Change::Denied);
                }
            },
            RailAction::Remove(id) => {
                let Some(removed) = projects::remove(conn, &id, now)? else {
                    return Ok(Change::Saved);
                };
                let strip = Strip {
                    name: removed.project.name.clone(),
                    hidden: removed.hidden,
                };
                self.last_removed = Some(removed);
                Some(strip)
            }
            RailAction::Since(minutes) => {
                if let Some(switched) = &self.last_switch {
                    projects::set_since(conn, switched, Some(minutes))?;
                }
                None
            }
            RailAction::UndoSwitch => {
                if let Some(switched) = self.last_switch.take() {
                    projects::set_since(conn, &switched, None)?;
                }
                start = Some(None);
                None
            }
            RailAction::UndoRemove => {
                if let Some(removed) = self.last_removed.take() {
                    projects::undo_remove(conn, &removed)?;
                }
                None
            }
        };
        Ok(Change::Projects { start, strip })
    }
    /// Let the rail correct when `switched` began.
    fn offer_start(&mut self, switched: Switched) -> Start {
        let start = Start::new(switched.project(), switched.previous(), switched.at());
        self.last_switch = Some(switched);
        start
    }
}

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
                let switched = projects::switch(conn, project.as_deref(), now)?;
                start = Some(self.offer_start(switched));
                None
            }
            RailAction::Choose(name) => match projects::choose(conn, &name, now)? {
                Choice::Switched(switched) => {
                    start = Some(self.offer_start(Some(switched)));
                    None
                }
                Choice::AlreadyActive => {
                    start = Some(self.offer_start(None));
                    None
                }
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
    fn offer_start(&mut self, switched: Option<Switched>) -> Option<Start> {
        self.last_switch = switched;
        let switched = self.last_switch.as_ref()?;
        Some(Start::new(
            switched.project(),
            switched.previous(),
            switched.at(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_syncs_and_clears_the_previous_offer() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let mut actions = Actions::default();
        let choose = || RailAction::Choose("A".into());
        assert!(matches!(
            actions.apply(&conn, choose()).unwrap(),
            Change::Projects {
                start: Some(Some(_)),
                ..
            }
        ));
        let id = projects::view(&conn).unwrap().active.unwrap().id;
        for pick in [choose(), RailAction::Switch(Some(id))] {
            assert!(matches!(
                actions.apply(&conn, pick).unwrap(),
                Change::Projects {
                    start: Some(None),
                    strip: None
                }
            ));
            assert!(actions.last_switch.is_none());
        }
    }
}

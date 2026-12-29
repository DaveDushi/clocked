//! State and timing shared by the two native edge windows.
pub(crate) mod actions;
mod prefs;
pub(crate) mod rail;
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;

use chrono::{DateTime, Utc};
pub use prefs::{RailPrefs, RingStyle, ShowName};
use rail::{Rail, RailHit};
pub use rail::{RailAction, Start, Strip};
use std::time::{Duration, Instant};

use crate::desktop::{Prompt, PromptAnswer, PromptKind};

/// The pointer rests on the pill this long before it opens, so passing by does not.
pub(crate) const RAIL_OPEN_MS: u32 = 150;
pub(crate) const RAIL_CLOSE_MS: u32 = 350;
/// Time to correct a switch made with the keyboard before the rail closes.
pub(crate) const RAIL_KEYBOARD_MS: u32 = 4_000;
/// Holding a button of the start time repeats it, after a pause.
pub(crate) const STEP_DELAY_MS: u32 = 450;
pub(crate) const STEP_REPEAT_MS: u32 = 110;
/// A press that moves further than this drags the rail.
pub(crate) const DRAG_START: i32 = 4;

pub(crate) const SLIDE_TIME: Duration = Duration::from_millis(180);
pub(crate) const OPEN_TIME: Duration = Duration::from_millis(420);
pub(crate) const CLOSE_TIME: Duration = Duration::from_millis(290);
/// The rail growing or shrinking a little, for a name or the strip.
pub(crate) const RESIZE_TIME: Duration = Duration::from_millis(200);
/// A card that has just slid in ignores clicks meant for whatever was there.
pub(crate) const CLICK_GUARD: Duration = Duration::from_millis(400);
pub(crate) const TOAST_TIME: Duration = Duration::from_secs(6);
/// A message that could not be shown for this long is no longer news.
pub(crate) const TOAST_MAX_WAIT: Duration = Duration::from_secs(60);
pub(crate) const TOAST_MAX_CHARS: usize = 240;

// ---------------------------------------------------------------------------
// What to show
// ---------------------------------------------------------------------------

/// Identifies what is on screen. A different card slides in; the same one is
/// only redrawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Card {
    Prompt(u64),
    IdleWarning,
    Toast(u64),
    /// The `?` tab of a prompt that was tucked away.
    Tab(u64),
    Rail,
}

#[derive(Debug)]
pub(crate) struct Toast {
    pub(crate) id: u64,
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) queued: Instant,
    /// Time left on screen; it only runs while the message can be read.
    pub(crate) left: Duration,
}

#[derive(Debug, Default)]
pub(crate) struct Board {
    pub(crate) prompt: Option<Prompt>,
    pub(crate) tucked: bool,
    pub(crate) idle_deadline: Option<DateTime<Utc>>,
    /// Only the newest message matters, so there is no queue.
    pub(crate) toast: Option<Toast>,
    next_toast_id: u64,
    pub(crate) rail: Rail,
}

impl Board {
    pub(crate) fn set_prompt(&mut self, prompt: Option<Prompt>) {
        if self.prompt != prompt {
            self.tucked = false;
            self.prompt = prompt;
        }
    }

    pub(crate) fn set_toast(&mut self, title: &str, body: &str, now: Instant) {
        self.toast = Some(Toast {
            id: self.next_toast_id,
            title: title.to_string(),
            body: body.chars().take(TOAST_MAX_CHARS).collect(),
            queued: now,
            left: TOAST_TIME,
        });
        self.next_toast_id += 1;
    }

    pub(crate) fn current(&self) -> Option<Card> {
        let after_hours = |p: &Prompt| matches!(p.kind, PromptKind::AfterHours { .. });
        let open = self.prompt.filter(|_| !self.tucked);
        if let Some(prompt) = open.filter(after_hours) {
            return Some(Card::Prompt(prompt.id));
        }
        if self.idle_deadline.is_some() {
            return Some(Card::IdleWarning);
        }
        if let Some(prompt) = open {
            return Some(Card::Prompt(prompt.id));
        }
        // A message can wait; what is being typed must not end up in another app.
        if let Some(toast) = self.toast.as_ref().filter(|_| !self.rail.typing) {
            return Some(Card::Toast(toast.id));
        }
        let tab = self.prompt.map(|prompt| Card::Tab(prompt.id));
        tab.or(self.rail.is_shown().then_some(Card::Rail))
    }

    /// Age the message by `elapsed` if it is the one being read.
    pub(crate) fn age_toast(&mut self, now: Instant, elapsed: Duration, reading: Option<Card>) {
        let Some(toast) = &mut self.toast else {
            return;
        };
        let expired = if reading == Some(Card::Toast(toast.id)) {
            toast.left = toast.left.saturating_sub(elapsed);
            toast.left.is_zero()
        } else {
            toast.left == TOAST_TIME && now.duration_since(toast.queued) >= TOAST_MAX_WAIT
        };
        if expired {
            self.toast = None;
        }
    }

    pub(crate) fn content(&self, card: Card) -> Content {
        match (card, &self.prompt, &self.toast) {
            (Card::Prompt(_), Some(prompt), _) => {
                let text = prompt.text();
                Content {
                    title: text.title,
                    body: String::new(),
                    options: text.options,
                    corner: Some(Corner::Tuck),
                    rail: None,
                }
            }
            (Card::Toast(_), _, Some(toast)) => Content {
                title: toast.title.clone(),
                body: toast.body.clone(),
                options: Vec::new(),
                corner: Some(Corner::Close),
                rail: None,
            },
            (Card::IdleWarning, ..) => Content {
                title: match self.idle_deadline {
                    Some(deadline) => format!("Clocking out in {}", countdown(deadline)),
                    None => String::new(),
                },
                body: String::new(),
                options: Vec::new(),
                corner: None,
                rail: None,
            },
            (Card::Rail, ..) => Content {
                rail: self.rail.content(),
                ..Default::default()
            },
            _ => Content::default(),
        }
    }
}

/// Time until `deadline` as `1:05`.
fn countdown(deadline: DateTime<Utc>) -> String {
    let millis = (deadline - Utc::now()).num_milliseconds().max(0);
    let secs = (millis + 999) / 1000;
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// The button in a card's top right corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Corner {
    Tuck,
    Close,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Content {
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) options: Vec<(PromptAnswer, String)>,
    pub(crate) corner: Option<Corner>,
    pub(crate) rail: Option<rail::Content>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hit {
    Answer(PromptAnswer),
    Corner(Corner),
    Tab,
    Rail(RailHit),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::Gap;
    use crate::projects::View;

    pub(super) fn gap() -> Gap {
        let end = Utc::now();
        Gap {
            start: end - chrono::Duration::minutes(23),
            end,
        }
    }

    pub(super) fn reclaim(id: u64) -> Prompt {
        Prompt {
            id,
            kind: PromptKind::Reclaim { gap: gap() },
        }
    }

    pub(super) fn after_hours(id: u64, away: Option<Gap>) -> Prompt {
        Prompt {
            id,
            kind: PromptKind::AfterHours {
                asked_at: Utc::now(),
                away,
            },
        }
    }

    pub(super) fn in_two_minutes() -> DateTime<Utc> {
        Utc::now() + chrono::Duration::minutes(2)
    }

    #[test]
    fn cards_follow_their_priority() {
        let mut board = Board::default();
        assert_eq!(board.current(), None);
        board.set_toast("Synced", "", Instant::now());
        assert_eq!(board.current(), Some(Card::Toast(0)));
        board.set_prompt(Some(reclaim(1)));
        assert_eq!(board.current(), Some(Card::Prompt(1)));
        board.idle_deadline = Some(in_two_minutes());
        assert_eq!(board.current(), Some(Card::IdleWarning));
        board.set_prompt(Some(after_hours(2, None)));
        assert_eq!(board.current(), Some(Card::Prompt(2)));
    }

    #[test]
    fn the_rail_gives_way_to_everything_else() {
        let mut board = Board::default();
        assert_eq!(board.current(), None);
        board.rail.view = Some(View::default());
        assert_eq!(board.current(), Some(Card::Rail));
        board.set_prompt(Some(reclaim(1)));
        assert_eq!(board.current(), Some(Card::Prompt(1)));
        board.tucked = true;
        assert_eq!(board.current(), Some(Card::Tab(1)));
        board.set_prompt(None);
        board.idle_deadline = Some(in_two_minutes());
        assert_eq!(board.current(), Some(Card::IdleWarning));
        board.idle_deadline = None;
        board.set_toast("Synced", "", Instant::now());
        assert_eq!(board.current(), Some(Card::Toast(0)));

        // Half a project name must not go to whatever has the keyboard next.
        board.rail.typing = true;
        assert_eq!(board.current(), Some(Card::Rail));
        board.set_prompt(Some(after_hours(2, None)));
        assert_eq!(board.current(), Some(Card::Prompt(2)));
    }

    #[test]
    fn a_tucked_prompt_waits_as_a_tab_behind_everything_else() {
        let mut board = Board::default();
        board.set_prompt(Some(after_hours(1, None)));
        board.tucked = true;
        assert_eq!(board.current(), Some(Card::Tab(1)));
        board.set_toast("Synced", "", Instant::now());
        assert_eq!(board.current(), Some(Card::Toast(0)));
        board.toast = None;
        board.idle_deadline = Some(in_two_minutes());
        assert_eq!(board.current(), Some(Card::IdleWarning));
        board.idle_deadline = None;
        assert_eq!(board.current(), Some(Card::Tab(1)));
        // Being told about the same prompt again does not pop it back out.
        board.set_prompt(board.prompt);
        assert_eq!(board.current(), Some(Card::Tab(1)));
        board.set_prompt(Some(reclaim(2)));
        assert_eq!(board.current(), Some(Card::Prompt(2)));
        board.set_prompt(None);
        assert_eq!(board.current(), None);
    }

    #[test]
    fn messages_expire_once_read_or_when_stale() {
        let start = Instant::now();
        let second = Duration::from_secs(1);
        let mut board = Board::default();
        board.set_toast("Synced", "", start);
        for _ in 0..5 {
            board.age_toast(start, second, board.current());
        }
        assert!(board.toast.is_some());
        board.age_toast(start, second, board.current());
        assert!(board.toast.is_none());

        // Behind another card or full screen, the reading time does not run.
        board.set_toast("Synced", "", start);
        board.age_toast(start + 59 * second, second, None);
        assert!(board.toast.is_some());
        board.age_toast(start + 60 * second, second, None);
        assert!(board.toast.is_none());
    }

    #[test]
    fn countdown_rounds_up_and_stops_at_zero() {
        let left = countdown(Utc::now() + chrono::Duration::milliseconds(64_500));
        assert_eq!(left, "1:05");
        assert_eq!(countdown(Utc::now() - chrono::Duration::seconds(3)), "0:00");
    }
}

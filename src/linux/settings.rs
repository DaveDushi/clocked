//! Native GTK settings panel for the Linux tray app.

use super::gtk;
use crate::config::{ClockIn, Config};
use std::ffi::c_void;

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

pub(super) struct Update {
    pub config: Config,
    pub autostart: bool,
    pub projects: bool,
}

/// What the clock-in choice changes in the dialog.
struct ModeWidgets {
    /// They do nothing in Manual.
    automatic: Vec<gtk::Widget>,
    manual_hint: gtk::Widget,
}

impl ModeWidgets {
    fn show(&self, manual: bool) {
        for widget in &self.automatic {
            gtk::set_sensitive(*widget, !manual);
        }
        gtk::set_visible(self.manual_hint, manual);
    }
}

/// `data` is the `ModeWidgets`, which outlives the dialog.
unsafe extern "C" fn on_manual_toggled(button: gtk::Widget, data: *mut c_void) {
    let widgets = unsafe { &*data.cast::<ModeWidgets>() };
    widgets.show(gtk::checked(button));
}

/// `edited` holds what the dialog shows.
fn edited_config(current: &Config, manual: bool, edited: Config) -> Config {
    if !manual {
        return Config {
            clock_in: ClockIn::Automatic,
            ..edited
        };
    }
    // Greyed out in Manual, so kept as they were for a switch back.
    Config {
        clock_in: ClockIn::Manual,
        work_start: current.work_start.clone(),
        work_end: current.work_end.clone(),
        work_days: current.work_days.clone(),
        ..edited
    }
}

/// Show the Linux equivalent of the Windows General settings page.
///
/// Signing in happens from the tray menu. The token field under Advanced is
/// deliberately empty: an empty value keeps the secret already stored in the
/// desktop keyring, while a new value replaces it.
pub(super) fn show(current: &Config, autostart: bool, projects: bool) -> Option<Update> {
    let dialog = gtk::dialog("clocked settings", 560, 600);
    let area = gtk::dialog_content(dialog, 20);
    let page = gtk::box_layout(false, 14);
    gtk::pack(area, page, true);

    let intro =
        gtk::wrapping_label("Configure tracking here. Changes apply when you save. Team-assigned working hours override personal hours after sync; your personal hours are kept for when the assignment ends.");
    gtk::pack(page, intro, false);

    let form = gtk::grid(8, 12);
    gtk::pack(page, form, false);

    let account = if current.is_configured() {
        "This computer is connected to your account."
    } else {
        "Not signed in. Choose Sign in from the clocked tray menu to sync."
    };
    gtk::grid_attach(form, gtk::label(account), 0, 0, 2);

    gtk::grid_attach(form, gtk::label("Idle timeout (minutes; 0 = off)"), 0, 2, 1);
    gtk::grid_attach(form, gtk::label("Daily goal (hours; 0 = hide)"), 1, 2, 1);
    let idle = gtk::spin(0.0, 1440.0, 1.0, (current.idle_timeout_secs / 60) as f64, 0);
    let target = gtk::spin(0.0, 24.0, 0.25, current.target_hours, 2);
    gtk::grid_attach(form, idle, 0, 3, 1);
    gtk::grid_attach(form, target, 1, 3, 1);

    let mode_row = gtk::box_layout(true, 10);
    gtk::pack(mode_row, gtk::label("Clock in"), false);
    let was_manual = current.clock_in == ClockIn::Manual;
    let automatic = gtk::radio("Automatic", None, !was_manual);
    let manual = gtk::radio("Manual", Some(automatic), was_manual);
    gtk::pack(mode_row, automatic, false);
    gtk::pack(mode_row, manual, false);
    gtk::grid_attach(form, mode_row, 0, 4, 2);
    let manual_hint = gtk::wrapping_label("Nothing is tracked until you click Clock in. Locking, sleep and inactivity still stop the clock.");
    gtk::skip_show_all(manual_hint);
    gtk::grid_attach(form, manual_hint, 0, 5, 2);

    let start_label = gtk::label("Personal work start (HH:MM)");
    let end_label = gtk::label("Personal work end (HH:MM)");
    gtk::grid_attach(form, start_label, 0, 6, 1);
    gtk::grid_attach(form, end_label, 1, 6, 1);
    let work_start = gtk::entry(&current.work_start, "09:00", false);
    let work_end = gtk::entry(&current.work_end, "17:00", false);
    gtk::grid_attach(form, work_start, 0, 7, 1);
    gtk::grid_attach(form, work_end, 1, 7, 1);

    let days_label = gtk::label("Work days (none disables the after-hours prompt)");
    gtk::grid_attach(form, days_label, 0, 8, 2);
    let day_row = gtk::box_layout(true, 10);
    let days: Vec<_> = DAYS
        .iter()
        .map(|day| {
            let active = current
                .work_days
                .iter()
                .any(|configured| configured.eq_ignore_ascii_case(day));
            let button = gtk::checkbox(day, active);
            gtk::pack(day_row, button, false);
            button
        })
        .collect();
    gtk::grid_attach(form, day_row, 0, 9, 2);

    let mode_widgets = ModeWidgets {
        automatic: vec![
            start_label,
            end_label,
            work_start,
            work_end,
            days_label,
            day_row,
        ],
        manual_hint,
    };
    mode_widgets.show(was_manual);
    gtk::on_toggled(
        manual,
        on_manual_toggled,
        std::ptr::from_ref(&mode_widgets).cast_mut().cast(),
    );

    let start_at_login = gtk::checkbox("Start clocked automatically at login", autostart);
    gtk::grid_attach(form, start_at_login, 0, 10, 2);
    let enable_projects = gtk::checkbox("Enable projects", projects);
    gtk::grid_attach(form, enable_projects, 0, 11, 2);

    let advanced = gtk::grid(8, 12);
    gtk::grid_attach(advanced, gtk::label("Worker URL"), 0, 0, 1);
    let worker_url = gtk::entry(
        current.effective_worker_url(),
        crate::config::DEFAULT_WORKER_URL,
        false,
    );
    gtk::grid_attach(advanced, worker_url, 0, 1, 1);
    gtk::grid_attach(
        advanced,
        gtk::label("Sync token (only if you can't sign in)"),
        0,
        2,
        1,
    );
    let token = gtk::entry("", "Leave blank to keep the saved clk_… token", true);
    gtk::grid_attach(advanced, token, 0, 3, 1);
    gtk::pack(page, gtk::expander("Advanced settings", advanced), false);

    gtk::dialog_button(dialog, "Cancel", gtk::RESPONSE_CANCEL);
    gtk::dialog_button(dialog, "Save", gtk::RESPONSE_ACCEPT);
    gtk::dialog_default(dialog, gtk::RESPONSE_ACCEPT);

    let response = gtk::dialog_run_modal(dialog);
    let update = if response == gtk::RESPONSE_ACCEPT {
        let token_field = gtk::entry_text(token).trim().to_string();
        let edited = Config {
            worker_url: gtk::entry_text(worker_url).trim().to_string(),
            // A browser sign-in may have replaced the token while this was open.
            bearer_token: if token_field.is_empty() {
                Config::load().bearer_token
            } else {
                token_field
            },
            idle_timeout_secs: gtk::spin_value(idle).round() as u64 * 60,
            target_hours: gtk::spin_value(target),
            work_start: gtk::entry_text(work_start).trim().to_string(),
            work_end: gtk::entry_text(work_end).trim().to_string(),
            work_days: days
                .iter()
                .zip(DAYS)
                .filter(|(button, _)| gtk::checked(**button))
                .map(|(_, day)| day.to_string())
                .collect(),
            clock_in: current.clock_in,
        };
        Some(Update {
            config: edited_config(current, gtk::checked(manual), edited),
            autostart: gtk::checked(start_at_login),
            projects: gtk::checked(enable_projects),
        })
    } else {
        None
    };
    gtk::destroy(dialog);
    update
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_saves_the_choice_and_keeps_the_loaded_hours() {
        let loaded = Config {
            work_start: "8:30".into(),
            work_end: "16:45".into(),
            work_days: vec!["tue".into(), "Sun".into()],
            ..Default::default()
        };
        let edited = Config {
            worker_url: "https://x.example".into(),
            bearer_token: "clk_new".into(),
            idle_timeout_secs: 300,
            target_hours: 6.5,
            work_start: String::new(),
            work_end: "18:00".into(),
            work_days: vec!["Mon".into()],
            clock_in: loaded.clock_in,
        };

        let manual = edited_config(&loaded, true, edited.clone());
        let expected = Config {
            clock_in: ClockIn::Manual,
            work_start: "8:30".into(),
            work_end: "16:45".into(),
            work_days: vec!["tue".into(), "Sun".into()],
            ..edited.clone()
        };
        assert_eq!(manual, expected);

        // Back to Automatic from a saved Manual.
        let automatic = edited_config(&manual, false, edited.clone());
        assert_eq!(automatic, edited);
        let still_manual = Config {
            clock_in: ClockIn::Manual,
            ..edited.clone()
        };
        assert_eq!(edited_config(&manual, false, still_manual), edited);
    }
}

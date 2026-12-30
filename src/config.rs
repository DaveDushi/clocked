//! User configuration: `%APPDATA%\clocked\config.toml`.
//! Holds the Cloudflare Worker sync endpoint and bearer token.

use chrono::{DateTime, Local, NaiveTime, Weekday};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const DEFAULT_WORKER_URL: &str = "https://clocked.easytomanage.com";

/// Whether opening the computer clocks in by itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ClockIn {
    #[default]
    Automatic,
    /// Nothing is tracked until the person clocks in.
    Manual,
}

impl ClockIn {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::Manual => "manual",
        }
    }
}

// Unknown modes from newer builds should still load as automatic.
fn lenient_clock_in<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<ClockIn, D::Error> {
    let value = toml::Value::deserialize(deserializer)?;
    let manual = value
        .as_str()
        .is_some_and(|mode| mode.trim().eq_ignore_ascii_case("manual"));
    Ok(if manual {
        ClockIn::Manual
    } else {
        ClockIn::Automatic
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub worker_url: String,
    #[serde(default)]
    pub bearer_token: String,
    /// Auto clock-out after this many seconds without keyboard/mouse input.
    /// `0` disables idle detection. Defaults to 15 minutes.
    #[serde(default = "default_idle_timeout_secs")]
    pub idle_timeout_secs: u64,
    /// Daily goal in hours, shown in the tray tooltip/menu. `0` hides the goal.
    #[serde(default = "default_target_hours")]
    pub target_hours: f64,
    /// Local start of the working day as `"HH:MM"`. Blank disables the
    /// after-hours "are you working?" prompt.
    #[serde(default = "default_work_start")]
    pub work_start: String,
    /// Local end of the working day as `"HH:MM"`. Blank disables the prompt.
    #[serde(default = "default_work_end")]
    pub work_end: String,
    /// Working weekdays (names or 1=Mon..7=Sun). Days outside this set count as
    /// after-hours.
    #[serde(default = "default_work_days")]
    pub work_days: Vec<String>,
    /// `automatic` clocks in when the computer opens; `manual` waits to be told.
    #[serde(default, deserialize_with = "lenient_clock_in")]
    pub clock_in: ClockIn,
}

fn default_idle_timeout_secs() -> u64 {
    900
}

fn default_target_hours() -> f64 {
    8.0
}

fn default_work_start() -> String {
    "09:00".to_string()
}

fn default_work_end() -> String {
    "17:00".to_string()
}

fn default_work_days() -> Vec<String> {
    ["Mon", "Tue", "Wed", "Thu", "Fri"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

impl Default for Config {
    fn default() -> Self {
        Config {
            worker_url: DEFAULT_WORKER_URL.to_string(),
            bearer_token: String::new(),
            idle_timeout_secs: default_idle_timeout_secs(),
            target_hours: default_target_hours(),
            work_start: default_work_start(),
            work_end: default_work_end(),
            work_days: default_work_days(),
            clock_in: ClockIn::default(),
        }
    }
}

fn parse_weekday(s: &str) -> Option<Weekday> {
    match s.trim().to_ascii_lowercase().as_str() {
        "mon" | "monday" | "1" => Some(Weekday::Mon),
        "tue" | "tues" | "tuesday" | "2" => Some(Weekday::Tue),
        "wed" | "weds" | "wednesday" | "3" => Some(Weekday::Wed),
        "thu" | "thur" | "thurs" | "thursday" | "4" => Some(Weekday::Thu),
        "fri" | "friday" | "5" => Some(Weekday::Fri),
        "sat" | "saturday" | "6" => Some(Weekday::Sat),
        "sun" | "sunday" | "7" => Some(Weekday::Sun),
        _ => None,
    }
}

/// Escape a value for a TOML basic (double-quoted) string.
fn escape_toml(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn from_toml_lenient(text: &str) -> Config {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match toml::from_str::<Config>(text) {
        Ok(config) => return config,
        Err(e) => {
            // The formatted error can include a legacy plaintext token.
            if let Some(span) = e.span() {
                logln!("config TOML error at byte {}", span.start);
            } else {
                logln!("config TOML error");
            }
        }
    }
    let Ok(mut kept) = toml::from_str::<toml::Table>(text) else {
        return Config::default();
    };
    kept.retain(|key, value| {
        let single = toml::Table::from_iter([(key.to_owned(), value.clone())]);
        let valid = single.try_into::<Config>().is_ok();
        if !valid {
            logln!("config ignoring invalid key {key:?}");
        }
        valid
    });
    kept.try_into().unwrap_or_default()
}

fn load_file(path: &std::path::Path) -> Config {
    match std::fs::read_to_string(path) {
        Ok(text) => from_toml_lenient(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let cfg = Config::default();
            let _ = std::fs::write(path, cfg.to_toml());
            cfg
        }
        Err(e) => {
            logln!("config unreadable: {e}");
            Config::default()
        }
    }
}

/// Replace the file in one step, so that a crash cannot leave half of it. Where that
/// is not possible, write to it directly.
fn write_file(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    // Renaming would put a plain file where the link was.
    if !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink()) {
        let tmp = path.with_extension("toml.tmp");
        if std::fs::write(&tmp, text)
            .and_then(|()| std::fs::rename(&tmp, path))
            .is_ok()
        {
            return Ok(());
        }
        let _ = std::fs::remove_file(&tmp);
    }
    std::fs::write(path, text)
}

impl Config {
    /// Load config, writing a commented default on first run if none exists.
    /// The bearer token is loaded from the platform credential store, with a
    /// one-time migration from legacy plaintext `bearer_token` in config.toml.
    pub fn load() -> Config {
        let Some(path) = crate::paths::config_file() else {
            return Config::default();
        };
        let mut cfg = load_file(&path);

        let stored_token = crate::secret::load_token();
        if !stored_token.is_empty() {
            cfg.bearer_token = stored_token;
        } else if !cfg.bearer_token.trim().is_empty() {
            // Migrate legacy plaintext token out of config.toml.
            if crate::secret::save_token(&cfg.bearer_token).is_ok() {
                let _ = cfg.save(); // rewrites toml without the secret
            }
        }
        cfg
    }

    /// Render the config as a commented `config.toml` (the on-disk format the
    /// Settings page writes; still hand-editable). Bearer token is NOT written
    /// here — it is stored in the platform credential store.
    pub fn to_toml(&self) -> String {
        let days = self
            .work_days
            .iter()
            .map(|d| format!("\"{}\"", escape_toml(d)))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "# clocked configuration\n\
             # Managed by the tray Settings page, but safe to edit by hand.\n\
             # Worker URL defaults to https://clocked.easytomanage.com and is usually hidden in Advanced settings.\n\
             # The bearer token is stored separately in the OS credential store, not in this file.\n\
             \n\
             worker_url   = \"{worker_url}\"\n\
             \n\
             # Auto clock-out after this many idle seconds (no keyboard/mouse). 0 disables.\n\
             idle_timeout_secs = {idle}\n\
             \n\
             # Daily goal in hours, shown in the tray. 0 hides it. Fractions allowed.\n\
             target_hours = {target}\n\
             \n\
             # Working hours. Opening the computer outside these prompts \"Are you working?\".\n\
             # Blank work_start/work_end (or no work_days) disables the prompt. Overnight OK.\n\
             work_start = \"{work_start}\"\n\
             work_end   = \"{work_end}\"\n\
             work_days  = [{days}]\n\
             \n\
             # \"automatic\" clocks in when you open the computer. \"manual\" waits until you\n\
             # click Clock in; locking, sleep and inactivity still stop the clock.\n\
             clock_in = \"{clock_in}\"\n",
            worker_url = escape_toml(&self.worker_url),
            idle = self.idle_timeout_secs,
            target = self.target_hours,
            work_start = escape_toml(&self.work_start),
            work_end = escape_toml(&self.work_end),
            days = days,
            clock_in = self.clock_in.as_str(),
        )
    }

    /// Write non-secret config to `config.toml` and the bearer token to the OS
    /// credential store.
    pub fn save(&self) -> std::io::Result<()> {
        self.save_file()?;
        crate::secret::save_token(&self.bearer_token)
    }

    pub fn save_file(&self) -> std::io::Result<()> {
        let path = crate::paths::config_file()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no data dir"))?;
        write_file(&path, &self.to_toml())
    }

    /// True once both the endpoint and token are set.
    pub fn is_configured(&self) -> bool {
        !self.effective_worker_url().is_empty() && !self.bearer_token.trim().is_empty()
    }

    /// Scope cached data to the same server and sign-in without storing the token.
    pub(crate) fn account_key(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(self.effective_worker_url().trim_end_matches('/'));
        hash.update([0]);
        hash.update(self.bearer_token.as_bytes());
        format!("{:x}", hash.finalize())
    }

    /// Sync endpoint to use. Empty configs and the old local-dev default fall
    /// back to the hosted clocked domain; advanced settings can still override
    /// this with another non-local URL.
    pub fn effective_worker_url(&self) -> &str {
        let url = self.worker_url.trim();
        if url.is_empty() || is_local_dev_url(url) {
            DEFAULT_WORKER_URL
        } else {
            url
        }
    }

    /// The working days, Monday first. Unknown names are ignored.
    pub fn selected_days(&self) -> [bool; 7] {
        let mut days = [false; 7];
        for day in self.work_days.iter().filter_map(|d| parse_weekday(d)) {
            days[day.num_days_from_monday() as usize] = true;
        }
        days
    }

    /// Whether `now` falls inside the configured working hours.
    /// `None` = the feature is disabled (blank/invalid times or no work days).
    /// Handles overnight windows where `work_start > work_end` (e.g. 22:00–06:00).
    pub fn within_working_hours(&self, now: DateTime<Local>) -> Option<bool> {
        let start = NaiveTime::parse_from_str(self.work_start.trim(), "%H:%M").ok()?;
        let end = NaiveTime::parse_from_str(self.work_end.trim(), "%H:%M").ok()?;
        let days: Vec<u32> = self
            .work_days
            .iter()
            .filter_map(|d| parse_weekday(d))
            .map(|day| day.number_from_monday())
            .collect();
        if days.is_empty() {
            return None;
        }
        Some(crate::working_hours::contains_window(
            start, end, &days, now,
        ))
    }
}

fn is_local_dev_url(url: &str) -> bool {
    matches!(
        url.trim_end_matches('/'),
        "http://localhost:8787" | "http://127.0.0.1:8787" | "http://[::1]:8787"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn only_a_missing_file_is_replaced_with_defaults() {
        let path = crate::paths::data_dir().unwrap().join("first-run.toml");
        assert_eq!(load_file(&path), Config::default());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            Config::default().to_toml()
        );

        let invalid_utf8 = [0xff, 0xfe, 0x61, 0x00];
        std::fs::write(&path, invalid_utf8).unwrap();
        assert_eq!(load_file(&path), Config::default());
        assert_eq!(std::fs::read(&path).unwrap(), invalid_utf8);
    }

    #[test]
    fn saving_works_with_and_without_a_temporary_file() {
        let path = crate::paths::data_dir().unwrap().join("written.toml");
        let tmp = path.with_extension("toml.tmp");
        write_file(&path, "first").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        assert!(!tmp.exists());

        std::fs::create_dir(&tmp).unwrap();
        write_file(&path, "second").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "second");
        std::fs::remove_dir(&tmp).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn saving_through_a_link_keeps_the_link() {
        let dir = crate::paths::data_dir().unwrap();
        let (link, target) = (dir.join("linked.toml"), dir.join("dotfile.toml"));
        std::fs::write(&target, "before").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        write_file(&link, "after").unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "after");
    }

    #[test]
    fn invalid_timeout_preserves_manual_mode_and_worker_url() {
        let config = from_toml_lenient(
            "clock_in = 'manual'\nworker_url = 'https://x.example'\nidle_timeout_secs = '15m'",
        );
        assert_eq!(
            config,
            Config {
                clock_in: ClockIn::Manual,
                worker_url: "https://x.example".into(),
                ..Config::default()
            }
        );
    }

    #[test]
    fn invalid_toml_uses_defaults() {
        assert_eq!(from_toml_lenient("broken ["), Config::default());
    }

    #[test]
    fn utf8_bom_is_ignored() {
        let config = from_toml_lenient("\u{feff}clock_in = 'manual'");
        assert_eq!(config.clock_in, ClockIn::Manual);
        assert!(config.worker_url.is_empty());
    }

    #[test]
    fn lenient_load_round_trips_a_valid_file() {
        let text = Config {
            clock_in: ClockIn::Manual,
            target_hours: 7.5,
            idle_timeout_secs: 600,
            ..Config::default()
        }
        .to_toml();
        assert_eq!(from_toml_lenient(&text).to_toml(), text);
    }

    #[test]
    fn selected_days_understands_every_accepted_name() {
        let config = Config {
            work_days: ["Monday", "tues", "3", "SUN", "nope"]
                .map(String::from)
                .into(),
            ..Config::default()
        };
        assert_eq!(
            config.selected_days(),
            [true, true, true, false, false, false, true]
        );
    }

    // 2024-01-01 is a Monday; 2024-01-06 a Saturday.
    fn local(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
    }

    #[test]
    fn working_hours_default_window() {
        let c = Config::default(); // 09:00–17:00, Mon–Fri
        assert_eq!(c.within_working_hours(local(2024, 1, 1, 10, 0)), Some(true));
        assert_eq!(
            c.within_working_hours(local(2024, 1, 1, 8, 59)),
            Some(false)
        );
        assert_eq!(
            c.within_working_hours(local(2024, 1, 1, 17, 0)),
            Some(false)
        ); // end exclusive
        assert_eq!(
            c.within_working_hours(local(2024, 1, 1, 20, 0)),
            Some(false)
        );
        assert_eq!(
            c.within_working_hours(local(2024, 1, 6, 10, 0)),
            Some(false)
        ); // Saturday
    }

    #[test]
    fn working_hours_disabled_when_blank_or_no_days() {
        let c = Config {
            work_start: String::new(),
            ..Config::default()
        };
        assert_eq!(c.within_working_hours(local(2024, 1, 1, 10, 0)), None);

        let c = Config {
            work_days: vec![],
            ..Config::default()
        };
        assert_eq!(c.within_working_hours(local(2024, 1, 1, 10, 0)), None);
    }

    #[test]
    fn working_hours_overnight_window_wraps() {
        let c = Config {
            work_start: "22:00".to_string(),
            work_end: "06:00".to_string(),
            ..Config::default()
        };
        assert_eq!(c.within_working_hours(local(2024, 1, 1, 23, 0)), Some(true));
        assert_eq!(c.within_working_hours(local(2024, 1, 1, 5, 0)), Some(false));
        assert_eq!(c.within_working_hours(local(2024, 1, 6, 5, 0)), Some(true));
        assert_eq!(c.within_working_hours(local(2024, 1, 6, 6, 0)), Some(false));
        assert_eq!(
            c.within_working_hours(local(2024, 1, 1, 12, 0)),
            Some(false)
        );
    }

    #[test]
    fn to_toml_round_trips_non_secret_fields() {
        let c = Config {
            worker_url: "https://ex.workers.dev".to_string(),
            bearer_token: "s3cr3t".to_string(), // not written to toml
            idle_timeout_secs: 600,
            target_hours: 7.5,
            work_start: "08:30".to_string(),
            work_end: "16:30".to_string(),
            work_days: vec!["Mon".into(), "Wed".into(), "Fri".into()],
            clock_in: ClockIn::Manual,
        };
        let reloaded: Config = toml::from_str(&c.to_toml()).unwrap();
        assert_eq!(reloaded.clock_in, ClockIn::Manual);
        assert_eq!(reloaded.worker_url, c.worker_url);
        assert_eq!(reloaded.idle_timeout_secs, c.idle_timeout_secs);
        assert_eq!(reloaded.target_hours, c.target_hours);
        assert_eq!(reloaded.work_start, c.work_start);
        assert_eq!(reloaded.work_end, c.work_end);
        assert_eq!(reloaded.work_days, c.work_days);
        assert!(reloaded.bearer_token.is_empty());
        assert!(!c.to_toml().contains("s3cr3t"));
        assert!(!c.to_toml().contains("bearer_token"));
    }

    #[test]
    fn config_files_with_removed_project_settings_still_load() {
        let c: Config = toml::from_str(
            "worker_url = \"https://x.example\"\n\
             idle_timeout_secs = 600\n\
             work_start = \"08:30\"\n\
             track_projects = true\n\
             store_titles = true\n\
             activity_retention_days = 30\n",
        )
        .unwrap();
        assert_eq!(c.worker_url, "https://x.example");
        assert_eq!(c.idle_timeout_secs, 600);
        assert_eq!(c.work_start, "08:30");
        let saved = c.to_toml();
        for removed in ["track_projects", "store_titles", "activity_retention_days"] {
            assert!(!saved.contains(removed), "{removed}");
        }
    }

    #[test]
    fn clock_in_defaults_to_automatic_and_never_fails_the_file() {
        let load = |line: &str| -> Config {
            toml::from_str(&format!("worker_url = \"https://x.example\"\n{line}\n")).unwrap()
        };
        assert_eq!(load("").clock_in, ClockIn::Automatic);
        assert_eq!(
            load("clock_in = \"automatic\"").clock_in,
            ClockIn::Automatic
        );
        for manual in ["manual", "Manual", " MANUAL "] {
            let c = load(&format!("clock_in = \"{manual}\""));
            assert_eq!(c.clock_in, ClockIn::Manual, "{manual}");
        }
        // A typo or a value from a newer build keeps the rest of the file.
        for unknown in ["\"hybrid\"", "\"\"", "3", "true", "[\"manual\"]"] {
            let c = load(&format!("clock_in = {unknown}"));
            assert_eq!(c.clock_in, ClockIn::Automatic, "{unknown}");
            assert_eq!(c.worker_url, "https://x.example", "{unknown}");
        }
        assert!(Config::default()
            .to_toml()
            .contains("clock_in = \"automatic\""));
    }

    #[test]
    fn default_worker_url_is_hosted_domain() {
        assert_eq!(Config::default().worker_url, DEFAULT_WORKER_URL);
        assert_eq!(Config::default().effective_worker_url(), DEFAULT_WORKER_URL);
    }

    #[test]
    fn old_local_dev_url_falls_back_to_hosted_domain() {
        let c = Config {
            worker_url: "http://localhost:8787/".to_string(),
            bearer_token: "token".to_string(),
            ..Config::default()
        };

        assert_eq!(c.effective_worker_url(), DEFAULT_WORKER_URL);
        assert!(c.is_configured());
    }
}

//! Times of day as the user's computer writes them: `14:43` or `2:43 PM`.

use chrono::{DateTime, Local, Timelike};

/// Whether the system clock shows AM and PM.
pub fn twelve_hour() -> bool {
    #[cfg(windows)]
    {
        let format = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey("Control Panel\\International")
            .and_then(|key| key.get_value::<String, _>("sShortTime"));
        format.is_ok_and(|format| is_twelve_hour(&format))
    }
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSDateFormatter, NSLocale, NSString};
        NSDateFormatter::dateFormatFromTemplate_options_locale(
            &NSString::from_str("j"),
            0,
            Some(&NSLocale::currentLocale()),
        )
        .is_some_and(|f| f.to_string().contains(['h', 'K']))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    false
}

/// Read a Windows time format such as `h:mm tt`. A capital `H` counts to 24; a
/// small one may also be the French separator in `HH'h'mm`.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_twelve_hour(format: &str) -> bool {
    format.contains('h') && !format.contains('H')
}

/// The hour on a twelve-hour clock.
pub fn hour_of_12(hour: u32) -> u32 {
    (hour + 11) % 12 + 1
}

/// `minutes` are since midnight.
pub fn format(minutes: u32, twelve: bool) -> String {
    let (hour, minute) = (minutes / 60 % 24, minutes % 60);
    if twelve {
        let half = if hour < 12 { "AM" } else { "PM" };
        format!("{}:{minute:02} {half}", hour_of_12(hour))
    } else {
        format!("{hour:02}:{minute:02}")
    }
}

pub fn minutes(at: DateTime<Local>) -> u32 {
    at.hour() * 60 + at.minute()
}

pub fn time(at: DateTime<Local>) -> String {
    format(minutes(at), twelve_hour())
}

/// `1:27 to 1:50 PM`, naming the half of the day once if it is the same.
pub fn range(from: DateTime<Local>, to: DateTime<Local>) -> String {
    range_of(minutes(from), minutes(to), twelve_hour())
}

fn range_of(from: u32, to: u32, twelve: bool) -> String {
    let (mut start, end) = (format(from, twelve), format(to, twelve));
    if twelve && from <= to && from / 720 == to / 720 {
        start.truncate(start.len() - 3);
    }
    format!("{start} to {end}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_time_format() {
        for (format, twelve) in [
            ("h:mm tt", true),
            ("hh:mm tt", true),
            ("HH:mm", false),
            ("H:mm", false),
            ("HH'h'mm", false),
            ("", false),
        ] {
            assert_eq!(is_twelve_hour(format), twelve, "{format}");
        }
    }

    #[test]
    fn times_and_ranges() {
        let shown = |minutes| (format(minutes, false), format(minutes, true));
        assert_eq!(shown(5), ("00:05".into(), "12:05 AM".into()));
        assert_eq!(shown(12 * 60), ("12:00".into(), "12:00 PM".into()));
        assert_eq!(shown(14 * 60 + 43), ("14:43".into(), "2:43 PM".into()));

        assert_eq!(range_of(807, 830, false), "13:27 to 13:50");
        assert_eq!(range_of(807, 830, true), "1:27 to 1:50 PM");
        assert_eq!(range_of(700, 740, true), "11:40 AM to 12:20 PM");
        assert_eq!(range_of(1430, 10, true), "11:50 PM to 12:10 AM");
        // Nearly a day.
        assert_eq!(range_of(600, 540, true), "10:00 AM to 9:00 AM");
    }
}

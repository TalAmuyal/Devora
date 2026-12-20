//! How Devora shows values to the user, the same in every UI.

/// Devora's shorthand for a duration: whole seconds, in its two largest units, the second not padded ("45s", "3m 5s",
/// "1h 4m", "2d 3h"); a smaller unit is dropped, not rounded, so a running timer never shows a time it hasn't reached.
pub fn duration(seconds: u64) -> String {
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    match seconds {
        s if s < MINUTE => format!("{s}s"),
        s if s < HOUR => format!("{}m {}s", s / MINUTE, s % MINUTE),
        s if s < DAY => format!("{}h {}m", s / HOUR, s % HOUR / MINUTE),
        s => format!("{}d {}h", s / DAY, s % DAY / HOUR),
    }
}

/// A name as it reads inside a sentence ("New work agent"): lowercased when it is only capitalized, its first letter
/// upper case and the rest lower ("Work"), since that is a word's capital, not the name's; any other name is kept as
/// it is ("private", "OSS", "MyCo"), since its case is the user's own.
pub fn in_sentence(name: &str) -> String {
    let mut chars = name.chars();
    let capitalized =
        chars.next().is_some_and(char::is_uppercase) && !chars.any(char::is_uppercase);
    if capitalized {
        name.to_lowercase()
    } else {
        name.to_owned()
    }
}

/// The day something last happened, as Devora names it from `today` (both "2026-12-18"): "Today", "Yesterday", "Dec 18",
/// and "Dec 18, 2025" in another year; the date as given when either isn't one.
pub fn day(day: &str, today: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (Some(that), Some(now)) = (
        devora_state::day_number(day),
        devora_state::day_number(today),
    ) else {
        return day.to_string();
    };
    match now - that {
        0 => return "Today".to_string(),
        1 => return "Yesterday".to_string(),
        _ => {}
    }
    let parts: Vec<&str> = day.split('-').collect();
    let month = parts[1].parse::<usize>().expect("a valid day's month");
    let date = parts[2].parse::<u32>().expect("a valid day's date");
    let shown = format!("{} {date}", MONTHS[month - 1]);
    if today.get(..4) == day.get(..4) {
        shown
    } else {
        format!("{shown}, {}", parts[0])
    }
}

#[cfg(test)]
mod tests {
    use super::{day, duration, in_sentence};

    #[test]
    fn a_name_loses_only_a_capital_that_starts_it() {
        for (name, shown) in [
            ("Work", "work"),
            ("Work stuff", "work stuff"),
            ("private", "private"),
            ("OSS", "OSS"),
            ("MyCo", "MyCo"),
            ("Work Stuff", "Work Stuff"),
            ("Ärzte", "ärzte"),
            ("2024 Work", "2024 Work"),
            ("", ""),
        ] {
            assert_eq!(in_sentence(name), shown, "{name:?}");
        }
    }

    #[test]
    fn a_day_is_named_from_today() {
        for (that, today, shown) in [
            ("2026-12-20", "2026-12-20", "Today"),
            ("2026-12-19", "2026-12-20", "Yesterday"),
            ("2026-12-31", "2027-01-01", "Yesterday"),
            ("2026-12-18", "2026-12-20", "Dec 18"),
            ("2026-01-05", "2026-12-20", "Jan 5"),
            ("2025-12-30", "2027-01-01", "Dec 30, 2025"),
            ("someday", "2026-12-20", "someday"),
        ] {
            assert_eq!(day(that, today), shown, "{that} from {today}");
        }
    }

    #[test]
    fn a_duration_shows_its_two_largest_units() {
        for (seconds, shown) in [
            (0, "0s"),
            (59, "59s"),
            (60, "1m 0s"),
            (185, "3m 5s"),
            (3599, "59m 59s"),
            (3600, "1h 0m"),
            (3_840 + 59, "1h 4m"),
            (86_399, "23h 59m"),
            (86_400, "1d 0h"),
            (2 * 86_400 + 3 * 3600 + 59 * 60, "2d 3h"),
        ] {
            assert_eq!(duration(seconds), shown, "{seconds} s");
        }
    }
}

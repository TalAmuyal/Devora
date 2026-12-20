//! How often an artifact's comments are read: often while the user is on it, less and less while nobody is, and
//! backing off while reads fail, since the connector's rate limit is unknown.

use std::time::Duration;

/// The wait while an artifact is hot.
pub const HOT: Duration = Duration::from_secs(60);
/// How long an artifact stays hot after the user opened it or someone commented on it.
pub const HOT_WINDOW: Duration = Duration::from_secs(30 * 60);
/// The waits of an idle artifact's successive polls; the last repeats.
pub const IDLE_STEPS: [Duration; 3] = [
    Duration::from_secs(2 * 60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
];
/// The longest wait after failures.
pub const BACKOFF_LIMIT: Duration = Duration::from_secs(60 * 60);

/// Where an artifact is in its pace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pace {
    /// Idle polls since it was last hot.
    pub idle_polls: u32,
    /// Failed polls in a row.
    pub failures: u32,
}

impl Pace {
    /// The wait after a poll that read the artifact, `last_activity` being when the user last opened it or its last
    /// comment came, whichever is later (Unix milliseconds).
    pub fn succeeded(&mut self, now: u64, last_activity: Option<u64>) -> Duration {
        self.failures = 0;
        let hot =
            last_activity.is_some_and(|at| now.saturating_sub(at) < HOT_WINDOW.as_millis() as u64);
        if hot {
            self.idle_polls = 0;
            return HOT;
        }
        let step = IDLE_STEPS[(self.idle_polls as usize).min(IDLE_STEPS.len() - 1)];
        self.idle_polls = self.idle_polls.saturating_add(1);
        step
    }

    /// The wait after a poll that failed: doubling with each failure in a row, up to [`BACKOFF_LIMIT`].
    pub fn failed(&mut self) -> Duration {
        self.failures = self.failures.saturating_add(1);
        HOT.saturating_mul(1 << self.failures.min(10))
            .min(BACKOFF_LIMIT)
    }
}

/// A connector time (`2026-12-20T09:40:38Z`, with or without fractions of a second) in Unix milliseconds.
pub fn unix_millis(time: &str) -> Option<u64> {
    let time = time.strip_suffix('Z')?;
    let (date, clock) = time.split_once('T')?;
    let mut date = date.splitn(3, '-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let (clock, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let mut clock = clock.splitn(3, ':').map(|part| part.parse::<i64>().ok());
    let (hour, minute, second) = (clock.next()??, clock.next()??, clock.next()??);
    let millis = format!("{fraction:0<3}")
        .get(..3)
        .and_then(|digits| digits.parse::<i64>().ok())?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second;
    u64::try_from(seconds * 1000 + millis).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: u64 = 60_000;

    #[test]
    fn a_hot_artifact_is_read_every_minute_and_an_idle_one_steps_back() {
        let now = 1_000 * MINUTE;
        let mut pace = Pace::default();
        assert_eq!(pace.succeeded(now, Some(now - 29 * MINUTE)), HOT);
        let idle = Some(now - 31 * MINUTE);
        assert_eq!(pace.succeeded(now, idle), IDLE_STEPS[0]);
        assert_eq!(pace.succeeded(now, idle), IDLE_STEPS[1]);
        assert_eq!(pace.succeeded(now, idle), IDLE_STEPS[2]);
        assert_eq!(pace.succeeded(now, None), IDLE_STEPS[2]);
        assert_eq!(
            pace.succeeded(now, Some(now)),
            HOT,
            "activity makes it hot again"
        );
        assert_eq!(
            pace.succeeded(now, idle),
            IDLE_STEPS[0],
            "and the steps start over"
        );
    }

    #[test]
    fn failures_double_the_wait_up_to_an_hour_and_a_success_resets_it() {
        let mut pace = Pace::default();
        assert_eq!(pace.failed(), Duration::from_secs(120));
        assert_eq!(pace.failed(), Duration::from_secs(240));
        for _ in 0..20 {
            pace.failed();
        }
        assert_eq!(pace.failed(), BACKOFF_LIMIT);
        pace.succeeded(0, None);
        assert_eq!(pace.failed(), Duration::from_secs(120));
    }

    #[test]
    fn connector_times_convert_to_unix_milliseconds() {
        assert_eq!(unix_millis("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_millis("2026-12-20T09:40:38Z"), Some(1_797_759_638_000));
        assert_eq!(
            unix_millis("2026-12-20T09:40:38.25Z"),
            Some(1_797_759_638_250)
        );
        assert_eq!(unix_millis("2024-02-29T00:00:01Z"), Some(1_709_164_801_000));
        assert_eq!(unix_millis("2026-12-20 09:40:38"), None);
        assert_eq!(unix_millis("2026-13-20T09:40:38Z"), None);
    }
}

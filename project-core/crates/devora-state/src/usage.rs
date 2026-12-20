//! How often the user did something in the app, counted per day on this Mac and never sent anywhere: so far, the Command Palette's commands run.
//! A row is a kind of use (`"palette"`), what was used (a command's key), a day of the user's calendar and a count, and only days with a count have one.
//! Rows are never dropped, by design: they are tiny, and they let "last used" reach past the longest window shown.

use rusqlite::{params, Connection};

pub(crate) const SCHEMA: &str = "
    CREATE TABLE usage_days (
        kind TEXT NOT NULL,
        key TEXT NOT NULL,
        day TEXT NOT NULL,
        count INTEGER NOT NULL,
        PRIMARY KEY (kind, key, day)
    );
";

/// The windows a use is summed over, in days ending today, today included.
pub const WINDOWS: [u32; 3] = [3, 7, 21];

/// One key's uses of a kind: its sums over [`WINDOWS`], in their order, and the latest day it has a count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Usage {
    pub key: String,
    pub counts: [u64; 3],
    /// "2026-12-12".
    pub last_day: String,
}

/// Adds one use of `key` on `day` ("2026-12-12").
pub(crate) fn record(conn: &Connection, kind: &str, key: &str, day: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO usage_days (kind, key, day, count) VALUES (?1, ?2, ?3, 1)
         ON CONFLICT (kind, key, day) DO UPDATE SET count = count + 1",
        params![kind, key, day],
    )?;
    Ok(())
}

/// Every key of `kind` that has a count, with its sums over the windows ending on `today`, by key.
pub(crate) fn read(conn: &Connection, kind: &str, today: &str) -> rusqlite::Result<Vec<Usage>> {
    let today = day_number(today);
    let mut query =
        conn.prepare("SELECT key, day, count FROM usage_days WHERE kind = ?1 ORDER BY key, day")?;
    let rows = query.query_map(params![kind], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, u64>(2)?,
        ))
    })?;
    let mut usages: Vec<Usage> = Vec::new();
    for row in rows {
        let (key, day, count) = row?;
        let usage = match usages.last_mut() {
            Some(usage) if usage.key == key => usage,
            _ => {
                usages.push(Usage {
                    key,
                    counts: [0; 3],
                    last_day: String::new(),
                });
                usages.last_mut().expect("pushed above")
            }
        };
        if let (Some(today), Some(that)) = (today, day_number(&day)) {
            let ago = today - that;
            for (sum, window) in usage.counts.iter_mut().zip(WINDOWS) {
                if (0..i64::from(window)).contains(&ago) {
                    *sum += count;
                }
            }
        }
        // The days come in order, so the last is the latest.
        usage.last_day = day;
    }
    Ok(usages)
}

pub(crate) fn reset(conn: &Connection, kind: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM usage_days WHERE kind = ?1", params![kind])?;
    Ok(())
}

/// The days since 1970-01-01 of a "2026-12-12" date of the proleptic Gregorian calendar; None when it isn't one.
pub fn day_number(day: &str) -> Option<i64> {
    let mut parts = day.splitn(3, '-').map(|part| part.parse::<i64>().ok());
    let (year, month, date) = (parts.next()??, parts.next()??, parts.next()??);
    if !(1..=12).contains(&month) || !(1..=31).contains(&date) {
        return None;
    }
    // Howard Hinnant's days_from_civil: the year starts in March, so the leap day is the year's last.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + date - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    Some(era * 146_097 + day_of_era - 719_468)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;

    fn used(store: &Store, key: &str, day: &str, times: usize) {
        for _ in 0..times {
            store.record_use("palette", key, day).unwrap();
        }
    }

    #[test]
    fn day_numbers_count_days_across_months_leap_days_and_years() {
        assert_eq!(day_number("1970-01-01"), Some(0));
        assert_eq!(
            day_number("2024-03-01")
                .zip(day_number("2024-02-28"))
                .map(|(a, b)| a - b),
            Some(2)
        );
        assert_eq!(
            day_number("2026-03-01")
                .zip(day_number("2026-02-28"))
                .map(|(a, b)| a - b),
            Some(1)
        );
        assert_eq!(
            day_number("2027-01-01")
                .zip(day_number("2026-12-31"))
                .map(|(a, b)| a - b),
            Some(1)
        );
        assert_eq!(day_number("2026-13-01"), None);
        assert_eq!(day_number("yesterday"), None);
    }

    #[test]
    fn each_window_ends_today_and_holds_exactly_its_number_of_days() {
        let store = Store::new();
        // Each day is the last, or the first past the end, of a window ending 2026-12-20.
        used(&store, "new-shell", "2026-12-20", 1);
        used(&store, "new-shell", "2026-12-18", 2);
        used(&store, "new-shell", "2026-12-17", 4);
        used(&store, "new-shell", "2026-12-14", 8);
        used(&store, "new-shell", "2026-12-13", 16);
        used(&store, "new-shell", "2026-11-30", 32);
        used(&store, "new-shell", "2026-11-29", 64);
        let usage = store.usage("palette", "2026-12-20").unwrap();
        assert_eq!(
            usage,
            vec![Usage {
                key: "new-shell".into(),
                counts: [1 + 2, 1 + 2 + 4 + 8, 1 + 2 + 4 + 8 + 16 + 32],
                last_day: "2026-12-20".into(),
            }]
        );
    }

    #[test]
    fn the_last_day_reaches_past_the_longest_window() {
        let store = Store::new();
        used(&store, "close-session", "2026-11-20", 1);
        used(&store, "close-session", "2026-10-02", 1);
        let usage = store.usage("palette", "2026-12-20").unwrap();
        assert_eq!(usage[0].counts, [0, 0, 0]);
        assert_eq!(usage[0].last_day, "2026-11-20");
    }

    #[test]
    fn a_reset_clears_its_kind_only() {
        let store = Store::new();
        used(&store, "health-hub", "2026-12-20", 1);
        store
            .record_use("elsewhere", "health-hub", "2026-12-20")
            .unwrap();
        store.reset_usage("palette").unwrap();
        assert_eq!(store.usage("palette", "2026-12-20").unwrap(), vec![]);
        assert_eq!(store.usage("elsewhere", "2026-12-20").unwrap().len(), 1);
    }

    #[test]
    fn the_counts_survive_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        used(
            &Store::open(&path).unwrap(),
            "workspace-hub",
            "2026-12-20",
            2,
        );
        let usage = Store::open(&path)
            .unwrap()
            .usage("palette", "2026-12-20")
            .unwrap();
        assert_eq!(usage[0].counts, [2, 2, 2]);
    }
}

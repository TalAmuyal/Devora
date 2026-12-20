//! How often the user ran each Command Palette command, as the app's state database counts it per day: on this Mac only, never sent anywhere.

use devora_state::{StateError, Store, USAGE_WINDOWS};

use crate::format;

/// The kind of use the palette's runs are counted under; the store is general, and this is its only kind so far.
const PALETTE: &str = "palette";

/// A palette command's runs over the last 3, 7 and 21 days (today included) and the day it was last run, as shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandUsage {
    /// The command's usage key (its id; one key for every profile switch).
    pub key: String,
    pub last_3_days: u64,
    pub last_7_days: u64,
    pub last_21_days: u64,
    /// The day it was last run, "2026-12-18", which orders the commands.
    pub last_day: String,
    /// That day as shown: "Today", "Yesterday", "Dec 18" (`format::day`).
    pub last_used: String,
}

const _: () = assert!(USAGE_WINDOWS[0] == 3 && USAGE_WINDOWS[1] == 7 && USAGE_WINDOWS[2] == 21);

/// Adds one run of the command `key` to today's count; an unknown date fails, as nothing can be counted without one.
pub fn record_command_use(state: &Store, key: &str) -> Result<(), StateError> {
    state.record_use(PALETTE, key, &today()?)
}

/// Every command that has a count, by key; a command never run has none, so the UI shows it at 0.
pub fn command_usage(state: &Store) -> Result<Vec<CommandUsage>, StateError> {
    let today = today()?;
    Ok(state
        .usage(PALETTE, &today)?
        .into_iter()
        .map(|usage| CommandUsage {
            last_used: format::day(&usage.last_day, &today),
            last_day: usage.last_day,
            key: usage.key,
            last_3_days: usage.counts[0],
            last_7_days: usage.counts[1],
            last_21_days: usage.counts[2],
        })
        .collect())
}

pub fn reset_command_usage(state: &Store) -> Result<(), StateError> {
    state.reset_usage(PALETTE)
}

fn today() -> Result<String, StateError> {
    crate::today().ok_or_else(|| StateError::Storage {
        message: "couldn't tell today's date".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_counts_today_and_a_reset_forgets_it() {
        let state = Store::new();
        record_command_use(&state, "new-shell").unwrap();
        record_command_use(&state, "new-shell").unwrap();
        assert_eq!(
            command_usage(&state).unwrap(),
            vec![CommandUsage {
                key: "new-shell".into(),
                last_3_days: 2,
                last_7_days: 2,
                last_21_days: 2,
                last_day: crate::today().unwrap(),
                last_used: "Today".into(),
            }]
        );
        reset_command_usage(&state).unwrap();
        assert_eq!(command_usage(&state).unwrap(), vec![]);
    }
}

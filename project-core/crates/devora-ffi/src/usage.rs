//! How often each Command Palette command was run (`devora-core`'s `usage`): counted on this Mac only, never sent anywhere.
use crate::{CoreError, DevoraCore};
use devora_core::usage;

/// A palette command's runs over the last 3, 7 and 21 days, today included, and the day it was last run, as shown.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CommandUsage {
    /// The command's usage key: its id, with one key for every profile switch.
    pub key: String,
    pub last_3_days: u64,
    pub last_7_days: u64,
    pub last_21_days: u64,
    /// The day it was last run, "2026-12-18", which orders the commands.
    pub last_day: String,
    /// That day as shown: "Today", "Yesterday", "Dec 18".
    pub last_used: String,
}

impl From<usage::CommandUsage> for CommandUsage {
    fn from(usage: usage::CommandUsage) -> Self {
        Self {
            key: usage.key,
            last_3_days: usage.last_3_days,
            last_7_days: usage.last_7_days,
            last_21_days: usage.last_21_days,
            last_day: usage.last_day,
            last_used: usage.last_used,
        }
    }
}

#[uniffi::export]
impl DevoraCore {
    /// Adds one run of the palette command `key` to today's count.
    pub fn record_command_use(&self, key: String) -> Result<(), CoreError> {
        Ok(usage::record_command_use(&self.state, &key)?)
    }

    /// Every palette command that has a count; a command never run has none.
    pub fn command_usage(&self) -> Result<Vec<CommandUsage>, CoreError> {
        Ok(usage::command_usage(&self.state)?
            .into_iter()
            .map(CommandUsage::from)
            .collect())
    }

    /// Forgets every palette command's count.
    pub fn reset_command_usage(&self) -> Result<(), CoreError> {
        Ok(usage::reset_command_usage(&self.state)?)
    }
}

#[cfg(test)]
mod tests {
    use crate::test_support::core;

    #[test]
    fn a_recorded_run_is_listed_today_and_a_reset_forgets_it() {
        let (core, _log) = core();
        assert_eq!(core.command_usage().unwrap(), vec![]);
        core.record_command_use("health-hub".into()).unwrap();
        let usage = core.command_usage().unwrap();
        assert_eq!(
            (
                usage[0].key.as_str(),
                usage[0].last_21_days,
                usage[0].last_used.as_str()
            ),
            ("health-hub", 1, "Today")
        );
        core.reset_command_usage().unwrap();
        assert_eq!(core.command_usage().unwrap(), vec![]);
    }
}

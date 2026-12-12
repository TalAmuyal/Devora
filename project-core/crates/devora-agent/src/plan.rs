use crate::protocol::{RateLimitInfo, UsageLimits, UsageReply, UsageWindow};

/// Where the account stands against its plan's limits, as one of its CLI's reports says: a `rate_limit_event`
/// ([`PlanUsage::from_rate_limit`]) or a `get_usage` reply ([`PlanUsage::from_usage`]). Empty where the CLI reports
/// neither windows nor overage, as for an API key or a provider with no limits of its own.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanUsage {
    pub windows: Vec<PlanWindow>,
    pub overage: Option<PlanOverage>,
}

/// One of the plan's limit windows.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanWindow {
    /// The CLI's name for it (`five_hour`), or for a per-model window of `get_usage`, `model:` and the model's name.
    pub key: String,
    /// As the user reads it: "5-hour", "Fable, 7-day".
    pub label: String,
    /// The share used, in whole percent.
    pub percent: u8,
    /// Unix seconds.
    pub resets_at: Option<u64>,
    /// Requests are refused until it resets.
    pub limited: bool,
}

/// Extra usage beyond the plan's limits, where the plan has it (Claude Enterprise).
#[derive(Debug, Clone, PartialEq)]
pub struct PlanOverage {
    /// "allowed" or "rejected".
    pub status: String,
    /// Unix seconds.
    pub resets_at: Option<u64>,
    pub in_use: bool,
}

impl PlanUsage {
    pub fn from_rate_limit(info: &RateLimitInfo) -> Self {
        let windows = info
            .unified_windows
            .iter()
            .map(|(name, window)| PlanWindow {
                key: name.clone(),
                label: rate_limit_label(name),
                percent: percent(window.utilization * 100.0),
                resets_at: window.resets_at,
                limited: window.status.as_deref() == Some("rejected")
                    || (info.status == "rejected"
                        && info.rate_limit_type.as_deref() == Some(name.as_str())),
            })
            .collect();
        let overage = info
            .overage_status
            .clone()
            .filter(|_| info.overage_disabled_reason.is_none())
            .map(|status| PlanOverage {
                status,
                resets_at: info.overage_resets_at,
                in_use: info.overage_in_use.unwrap_or(false),
            });
        Self { windows, overage }
    }

    /// A `rate_limit_event` from a CLI whose windows come from `get_usage` (`self`): it brings the overage, and marks a
    /// window it names as refusing; the windows themselves stay `get_usage`'s, whose names are the user's.
    pub fn with_rate_limit(&self, info: &RateLimitInfo) -> Self {
        let event = Self::from_rate_limit(info);
        let refusing = |key: &str| {
            event
                .windows
                .iter()
                .any(|window| window.key == key && window.limited)
        };
        Self {
            windows: self
                .windows
                .iter()
                .map(|window| PlanWindow {
                    limited: window.limited || refusing(&window.key),
                    ..window.clone()
                })
                .collect(),
            overage: event.overage,
        }
    }

    /// `previous` is what the CLI reported before: `get_usage` doesn't report overage, so its overage stays.
    pub fn from_usage(reply: &UsageReply, previous: &PlanUsage) -> Self {
        Self {
            windows: reply
                .rate_limits
                .as_ref()
                .map(usage_windows)
                .unwrap_or_default(),
            overage: previous.overage.clone(),
        }
    }
}

fn usage_windows(limits: &UsageLimits) -> Vec<PlanWindow> {
    let window = |key: String, label: String, window: &UsageWindow| PlanWindow {
        key,
        label,
        percent: percent(window.utilization),
        resets_at: window.resets_at.as_deref().and_then(unix_seconds),
        limited: window.utilization >= 100.0,
    };
    let mut windows: Vec<PlanWindow> = limits
        .windows()
        .map(|(name, usage)| window(name.to_owned(), rate_limit_label(name), &usage))
        .collect();
    let weekly_reset = windows
        .iter()
        .find(|window| window.key == "seven_day")
        .and_then(|window| window.resets_at);
    windows.extend(limits.model_scoped.iter().map(|scoped| {
        let mut shown = window(
            format!("model:{}", scoped.display_name),
            scoped.display_name.clone(),
            &scoped.window,
        );
        // A per-model window that resets with the weekly one is the week's share of that model.
        if shown.resets_at.is_some() && shown.resets_at == weekly_reset {
            shown.label = format!("{}, 7-day", scoped.display_name);
        }
        shown
    }));
    windows
}

/// A window's name as the user reads it, from the CLI's internal one; one Devora doesn't know is shown with spaces.
fn rate_limit_label(name: &str) -> String {
    match name {
        "five_hour" => "5-hour".into(),
        "seven_day" => "7-day".into(),
        "seven_day_opus" => "Opus, 7-day".into(),
        "seven_day_sonnet" => "Sonnet, 7-day".into(),
        // The per-model window, which a rate_limit_event doesn't name the model of.
        "seven_day_overage_included" => "7-day, model".into(),
        other => other.replace('_', " "),
    }
}

fn percent(value: f64) -> u8 {
    // A share past the limit says no more than "reached".
    value.round().clamp(0.0, 100.0) as u8
}

/// An RFC 3339 time (`2026-12-12T20:40:00.5+00:00`, `…Z`) in Unix seconds, or None for anything else.
fn unix_seconds(text: &str) -> Option<u64> {
    let number = |part: &str| part.parse::<i64>().ok();
    let (date, time) = text.split_once(['T', 't', ' '])?;
    let mut date = date.splitn(3, '-');
    let (year, month, day) = (
        number(date.next()?)?,
        number(date.next()?)?,
        number(date.next()?)?,
    );
    let (clock, offset) = time.split_at(time.find(['Z', 'z', '+', '-'])?);
    let offset = match offset {
        "Z" | "z" => 0,
        signed => {
            let (hours, minutes) = signed[1..].split_once(':')?;
            let seconds = number(hours)? * 3600 + number(minutes)? * 60;
            if signed.starts_with('-') {
                -seconds
            } else {
                seconds
            }
        }
    };
    let clock = clock.split('.').next()?;
    let mut clock = clock.splitn(3, ':');
    let (hour, minute, second) = (
        number(clock.next()?)?,
        number(clock.next()?)?,
        number(clock.next()?)?,
    );
    // Days from the civil date (Howard Hinnant's algorithm).
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let of_era_day = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    let days = era * 146_097 + of_era_day - 719_468;
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second - offset).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rate_limit(info: serde_json::Value) -> PlanUsage {
        PlanUsage::from_rate_limit(&serde_json::from_value(info).unwrap())
    }

    fn usage(reply: serde_json::Value, previous: &PlanUsage) -> PlanUsage {
        PlanUsage::from_usage(&serde_json::from_value(reply).unwrap(), previous)
    }

    fn window(key: &str, label: &str, percent: u8, resets_at: u64, limited: bool) -> PlanWindow {
        PlanWindow {
            key: key.into(),
            label: label.into(),
            percent,
            resets_at: Some(resets_at),
            limited,
        }
    }

    #[test]
    fn a_rate_limit_event_names_its_windows_and_marks_the_one_that_refuses() {
        let plan = rate_limit(json!({
            "status": "rejected", "rateLimitType": "five_hour", "resetsAt": 1796647200,
            "overageStatus": "rejected", "overageDisabledReason": "org_level_disabled", "isUsingOverage": false,
            "unifiedWindows": {
                "five_hour": {"utilization": 1.0, "resetsAt": 1796647200, "status": "allowed"},
                "seven_day": {"utilization": 0.426, "resetsAt": 1797138000, "status": "allowed"},
                "seven_day_overage_included": {"utilization": 0.3, "resetsAt": 1797138000, "status": "rejected"},
                "thirty_day": {"utilization": 0.05, "resetsAt": 1798000000},
            },
        }));
        assert_eq!(
            plan,
            PlanUsage {
                windows: vec![
                    window("five_hour", "5-hour", 100, 1796647200, true),
                    window("seven_day", "7-day", 43, 1797138000, false),
                    window(
                        "seven_day_overage_included",
                        "7-day, model",
                        30,
                        1797138000,
                        true
                    ),
                    window("thirty_day", "thirty day", 5, 1798000000, false),
                ],
                // Turned off by the organization: no extra usage to show.
                overage: None,
            }
        );
    }

    #[test]
    fn enterprise_reports_only_its_overage_and_a_provider_without_limits_nothing() {
        let enterprise = rate_limit(json!({
            "status": "allowed", "resetsAt": 1798761600, "rateLimitType": "overage", "overageStatus": "allowed",
            "overageResetsAt": 1798761600, "isUsingOverage": false, "overageInUse": true,
        }));
        assert_eq!(
            enterprise,
            PlanUsage {
                windows: vec![],
                overage: Some(PlanOverage {
                    status: "allowed".into(),
                    resets_at: Some(1798761600),
                    in_use: true,
                }),
            }
        );
        assert_eq!(
            rate_limit(json!({"status": "allowed", "isUsingOverage": false})),
            PlanUsage::default()
        );
    }

    #[test]
    fn get_usage_names_the_per_model_window_and_keeps_the_overage_it_doesnt_report() {
        let previous = PlanUsage {
            windows: vec![window("five_hour", "5-hour", 3, 1, false)],
            overage: Some(PlanOverage {
                status: "allowed".into(),
                resets_at: None,
                in_use: false,
            }),
        };
        let plan = usage(
            json!({
                "session": {"total_cost_usd": 0.5, "model_usage": {}},
                "subscription_type": "max", "rate_limits_available": true, "behaviors": null,
                "rate_limits": {
                    "five_hour": {"utilization": 24, "resets_at": "2026-12-12T20:40:00.412+00:00"},
                    "seven_day": {"utilization": 100, "resets_at": "2026-12-17T08:00:00Z"},
                    "seven_day_opus": null,
                    "model_scoped": [
                        {"display_name": "Fable", "utilization": 41.6, "resets_at": "2026-12-17T08:00:00Z"},
                        {"display_name": "Haiku", "utilization": 2, "resets_at": "2026-12-13T09:00:00+01:00"},
                    ],
                },
            }),
            &previous,
        );
        assert_eq!(
            plan,
            PlanUsage {
                windows: vec![
                    window("five_hour", "5-hour", 24, 1797108000, false),
                    window("seven_day", "7-day", 100, 1797494400, true),
                    window("model:Fable", "Fable, 7-day", 42, 1797494400, false),
                    window("model:Haiku", "Haiku", 2, 1797148800, false),
                ],
                overage: previous.overage.clone(),
            }
        );
    }

    // Where get_usage names the windows, a turn's rate_limit_event doesn't rename them: it brings its overage and marks
    // the window it says refuses requests.
    #[test]
    fn a_rate_limit_event_keeps_get_usages_windows_and_brings_its_overage() {
        let from_usage = usage(
            json!({"rate_limits": {
                "five_hour": {"utilization": 99, "resets_at": "2026-12-12T20:40:00Z"},
                "model_scoped": [{"display_name": "Fable", "utilization": 137, "resets_at": "2026-12-17T08:00:00Z"}],
            }}),
            &PlanUsage::default(),
        );
        let event: RateLimitInfo = serde_json::from_value(json!({
            "status": "rejected", "rateLimitType": "five_hour", "overageStatus": "allowed", "overageInUse": false,
            "unifiedWindows": {
                "five_hour": {"utilization": 1.0, "resetsAt": 1797108000, "status": "rejected"},
                "seven_day_overage_included": {"utilization": 0.4, "resetsAt": 1797494400, "status": "allowed"},
            },
        }))
        .unwrap();
        assert_eq!(
            from_usage.with_rate_limit(&event),
            PlanUsage {
                windows: vec![
                    window("five_hour", "5-hour", 99, 1797108000, true),
                    // A share past the limit reads as the limit.
                    window("model:Fable", "Fable", 100, 1797494400, true),
                ],
                overage: Some(PlanOverage {
                    status: "allowed".into(),
                    resets_at: None,
                    in_use: false,
                }),
            }
        );
    }

    #[test]
    fn get_usage_without_limits_has_no_windows() {
        let plan = usage(
            json!({"subscription_type": "enterprise", "rate_limits": null, "behaviors": null}),
            &PlanUsage::default(),
        );
        assert_eq!(plan, PlanUsage::default());
    }

    #[test]
    fn a_time_that_isnt_rfc_3339_has_no_reset() {
        assert_eq!(unix_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_seconds("2000-03-01T00:00:00-00:30"), Some(951_870_600));
        // The months the algorithm counts in the year before, and a leap day.
        assert_eq!(unix_seconds("2027-01-01T00:00:00Z"), Some(1_798_761_600));
        assert_eq!(unix_seconds("2027-02-28T23:59:59Z"), Some(1_803_859_199));
        assert_eq!(unix_seconds("2028-02-29T12:00:00Z"), Some(1_835_438_400));
        assert_eq!(unix_seconds("1999-12-31T23:59:59Z"), Some(946_684_799));
        assert_eq!(unix_seconds("tomorrow"), None);
        assert_eq!(unix_seconds("2026-12-12T20:40:00"), None);
    }
}

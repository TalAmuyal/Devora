//! How the user's view of an agent's subscriptions and queue is worded (`devora_agent_space::inbox` has the facts):
//! pure, over the facts and the time now, so a view words them again each second without asking the space.

pub use devora_agent_space::inbox::{
    set_system_state, Inbox, InboxQueued, InboxSubscription, InboxSummary, SubscriptionHealth,
    SubscriptionKind, SystemState, WARN_AFTER,
};

use crate::format::duration;

/// What the view shows of an inbox at a time: each subscription's status, in the inbox's order, and when each queued
/// notification arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxWording {
    pub statuses: Vec<String>,
    pub arrivals: Vec<String>,
}

pub fn wording(inbox: &Inbox, now_ms: u64) -> InboxWording {
    worded(inbox, now_ms, "fires when the agent runs")
}

/// `wording` for the user's own subscriptions, which run while Devora is open.
pub fn user_wording(inbox: &Inbox, now_ms: u64) -> InboxWording {
    worded(inbox, now_ms, "fires when Devora is open")
}

fn worded(inbox: &Inbox, now_ms: u64, due: &str) -> InboxWording {
    InboxWording {
        statuses: inbox
            .subscriptions
            .iter()
            .map(|subscription| status(subscription, now_ms, due))
            .collect(),
        arrivals: inbox
            .queued
            .iter()
            .map(|queued| ago(now_ms, queued.arrived_at))
            .collect(),
    }
}

/// The widget's label: what is queued, else what the agent is subscribed to; none when there is neither.
pub fn widget_label(summary: &InboxSummary) -> Option<String> {
    match (summary.queued, summary.subscriptions) {
        (0, 0) => None,
        (0, subscribed) => Some(format!("{subscribed} subscribed")),
        (queued, _) => Some(format!("{queued} queued")),
    }
}

/// How many subscriptions ask for the user, if any do.
pub fn attention_label(summary: &InboxSummary) -> Option<String> {
    match summary.attention {
        0 => None,
        1 => Some("1 needs attention".into()),
        many => Some(format!("{many} need attention")),
    }
}

/// The Workspace Hub's line for an agent.
pub fn summary_line(summary: &InboxSummary) -> String {
    let mut parts = vec![
        match summary.subscriptions {
            0 => "No subscriptions".to_owned(),
            1 => "1 subscription".to_owned(),
            many => format!("{many} subscriptions"),
        },
        format!("{} queued", summary.queued),
    ];
    parts.extend(attention_label(summary));
    parts.join(" · ")
}

/// How long ago `at` was, at `now` (Unix ms).
fn ago(now: u64, at: u64) -> String {
    match now.saturating_sub(at) / 1000 {
        0 => "just now".into(),
        seconds => format!("{} ago", duration(seconds)),
    }
}

fn runs(count: u32) -> String {
    match count {
        1 => "1 run".into(),
        many => format!("{many} runs"),
    }
}

/// `due` says when a timer that is due fires.
fn status(subscription: &InboxSubscription, now: u64, due: &str) -> String {
    let pull = subscription.kind == SubscriptionKind::PullRequest;
    let ran = if pull { "polled" } else { "ran" };
    let every = subscription.every_seconds.map(duration).unwrap_or_default();
    match &subscription.health {
        SubscriptionHealth::Stopped { reason } => format!("Stopped: {reason}"),
        SubscriptionHealth::Offline => {
            let mut line = "Offline · retries when the network is back".to_owned();
            if let Some(last) = subscription.last_run_at {
                line.push_str(&format!(" · last {ran} {}", ago(now, last)));
            }
            line
        }
        SubscriptionHealth::Failing | SubscriptionHealth::Warning => {
            let since = subscription.failing_since.unwrap_or(now);
            let mut line = format!(
                "Failing for {} · {}",
                duration(now.saturating_sub(since) / 1000),
                runs(subscription.failed_runs)
            );
            if let Some(failure) = &subscription.last_failure {
                line.push_str(&format!(" · {failure}"));
            }
            line
        }
        SubscriptionHealth::Ok => match subscription.kind {
            SubscriptionKind::Timer => match subscription.due_at {
                Some(due) if due > now => {
                    format!("Fires in {} · once", duration((due - now).div_ceil(1000)))
                }
                Some(at) => format!("Due {} · {due}", ago(now, at)),
                None => "Once".into(),
            },
            SubscriptionKind::Command if subscription.once => {
                let mut line = format!("Until it succeeds · tried every {every}");
                if subscription.failed_runs > 0 {
                    line.push_str(&format!(" · {} so far", runs(subscription.failed_runs)));
                }
                line
            }
            _ => {
                let last = match (subscription.last_run_at, pull) {
                    (Some(last), true) => format!("Polled {}", ago(now, last)),
                    (Some(last), false) => format!("Ran {}", ago(now, last)),
                    (None, true) => "Not polled yet".into(),
                    (None, false) => "No run finished yet".into(),
                };
                if pull {
                    format!("{last} · until merged or closed")
                } else {
                    format!("{last} · every {every}")
                }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000_000_000;

    fn subscription(kind: SubscriptionKind, health: SubscriptionHealth) -> InboxSubscription {
        InboxSubscription {
            id: 5,
            kind,
            subject: "Nightly build".into(),
            watches: "./check.sh".into(),
            every_seconds: Some(if kind == SubscriptionKind::PullRequest {
                120
            } else {
                60
            }),
            once: false,
            due_at: None,
            last_run_at: Some(NOW - 12_000),
            failing_since: None,
            failed_runs: 0,
            last_failure: None,
            structured: false,
            health,
        }
    }

    fn worded(subscription: InboxSubscription) -> String {
        wording(
            &Inbox {
                subscriptions: vec![subscription],
                queued: vec![],
            },
            NOW,
        )
        .statuses
        .remove(0)
    }

    #[test]
    fn each_kind_says_when_it_last_ran_and_what_follows() {
        assert_eq!(
            worded(subscription(
                SubscriptionKind::Command,
                SubscriptionHealth::Ok
            )),
            "Ran 12s ago · every 1m 0s"
        );
        assert_eq!(
            worded(subscription(
                SubscriptionKind::PullRequest,
                SubscriptionHealth::Ok
            )),
            "Polled 12s ago · until merged or closed"
        );
        let fresh = InboxSubscription {
            last_run_at: None,
            ..subscription(SubscriptionKind::Command, SubscriptionHealth::Ok)
        };
        assert_eq!(worded(fresh), "No run finished yet · every 1m 0s");
        let timer = |due_at| InboxSubscription {
            every_seconds: None,
            last_run_at: None,
            due_at: Some(due_at),
            ..subscription(SubscriptionKind::Timer, SubscriptionHealth::Ok)
        };
        assert_eq!(worded(timer(NOW + 55_200_500)), "Fires in 15h 20m · once");
        assert_eq!(
            worded(timer(NOW - 3_600_000)),
            "Due 1h 0m ago · fires when the agent runs"
        );
        let once = InboxSubscription {
            once: true,
            failed_runs: 4,
            ..subscription(SubscriptionKind::Command, SubscriptionHealth::Ok)
        };
        assert_eq!(
            worded(once),
            "Until it succeeds · tried every 1m 0s · 4 runs so far"
        );
    }

    #[test]
    fn a_failure_says_for_how_long_how_many_runs_and_what_it_said() {
        let failing = InboxSubscription {
            failing_since: Some(NOW - 14 * 60_000),
            failed_runs: 4,
            last_failure: Some("exit code 1: curl: (7) Failed to connect".into()),
            ..subscription(SubscriptionKind::Command, SubscriptionHealth::Warning)
        };
        assert_eq!(
            worded(failing),
            "Failing for 14m 0s · 4 runs · exit code 1: curl: (7) Failed to connect"
        );
        let offline = InboxSubscription {
            last_run_at: Some(NOW - 6 * 60_000),
            ..subscription(SubscriptionKind::PullRequest, SubscriptionHealth::Offline)
        };
        assert_eq!(
            worded(offline),
            "Offline · retries when the network is back · last polled 6m 0s ago"
        );
        let stopped = subscription(
            SubscriptionKind::Command,
            SubscriptionHealth::Stopped {
                reason: "it failed 20 runs in a row over more than a day".into(),
            },
        );
        assert_eq!(
            worded(stopped),
            "Stopped: it failed 20 runs in a row over more than a day"
        );
    }

    #[test]
    fn the_summaries_say_what_is_queued_subscribed_and_asks_for_the_user() {
        let summary = |subscriptions, queued, attention| InboxSummary {
            subscriptions,
            queued,
            attention,
        };
        assert_eq!(widget_label(&summary(0, 0, 0)), None);
        assert_eq!(
            widget_label(&summary(4, 0, 0)).as_deref(),
            Some("4 subscribed")
        );
        assert_eq!(widget_label(&summary(4, 1, 0)).as_deref(), Some("1 queued"));
        assert_eq!(
            summary_line(&summary(5, 1, 0)),
            "5 subscriptions · 1 queued"
        );
        assert_eq!(
            summary_line(&summary(1, 0, 1)),
            "1 subscription · 0 queued · 1 needs attention"
        );
        assert_eq!(
            summary_line(&summary(0, 2, 0)),
            "No subscriptions · 2 queued"
        );
        let inbox = Inbox {
            subscriptions: vec![],
            queued: vec![InboxQueued {
                id: 1,
                subject: "PR #502".into(),
                line: "ci passed".into(),
                arrived_at: NOW - 400,
            }],
        };
        assert_eq!(wording(&inbox, NOW).arrivals, ["just now"]);
    }
}

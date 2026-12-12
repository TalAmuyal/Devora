use devora_agent::plan::{PlanOverage, PlanUsage, PlanWindow};
use devora_agent::protocol::InitializeResponse;
use devora_state::{ChatPlan, ChatPlanOverage, ChatPlanWindow, ChatSpend};
use serde_json::Value;

/// Who an agent's CLI is logged in as (its initialize's `account`), which tells agents that share their plan's limits.
/// It names the stored login, not the provider in use: an agent whose provider reports no limits can have the same one
/// as an agent on that login's plan. Kept in memory only, never logged or stored, since it holds an email address.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Account {
    organization: Option<String>,
    email: Option<String>,
    subscription: Option<String>,
}

impl Account {
    pub(super) fn of(capabilities: &InitializeResponse) -> Option<Self> {
        let account = capabilities.extra.get("account")?;
        let text = |key: &str| account.get(key).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            organization: text("organization"),
            email: text("email"),
            subscription: text("subscriptionType"),
        })
    }
}

/// What an agent's own CLI reported of its plan.
#[derive(Clone, Default)]
pub(super) struct AgentPlan {
    pub(super) account: Option<Account>,
    /// The windows its CLI last reported and when (`Inner::plan_reports`); none until it has reported some. A report
    /// without windows leaves them: get_usage has none before the session's first request.
    windows: Option<(u64, Vec<PlanWindow>)>,
    overage: Option<PlanOverage>,
    /// Its CLI process was launched resuming its session, so a session the ledger hasn't seen spent before the ledger knew it (`devora_state::SpendReport::resumed`).
    pub(super) resumed: bool,
    /// What it and its profile's agents spent, as the ledger last summed it.
    pub(super) spend: Option<ChatSpend>,
}

impl AgentPlan {
    /// Starts anew for a new CLI process logged in as `account`. It knows nothing of its own until that process reports,
    /// even under the same login: a relaunch can run through another provider, one with no limits of its own.
    /// Its spend is the ledger's, which a new process doesn't change.
    pub(super) fn ready(&mut self, account: Option<Account>, resumed: bool) {
        *self = Self {
            account,
            resumed,
            spend: self.spend.take(),
            ..Self::default()
        };
    }

    /// Takes a report of its CLI's, the `sequence`th the registry has had.
    pub(super) fn reported(&mut self, usage: PlanUsage, sequence: u64) {
        if !usage.windows.is_empty() {
            self.windows = Some((sequence, usage.windows));
        }
        self.overage = usage.overage;
    }

    /// Whether `other` shares this agent's limits: the same login, which a CLI with no account shares with no one.
    pub(super) fn shares_with(&self, other: &AgentPlan) -> bool {
        self.account.is_some() && self.account == other.account
    }

    /// What its Plan widget shows, with `others`, the other agents' plans: once its own CLI has reported windows, the
    /// freshest of those of the agents it shares its limits with that reported some; an agent whose CLI reports none
    /// (a provider with no limits of its own) shows no one's.
    pub(super) fn shown<'a>(&'a self, others: impl IntoIterator<Item = &'a AgentPlan>) -> ChatPlan {
        let windows = self.windows.as_ref().map(|own| {
            others
                .into_iter()
                .filter(|other| self.shares_with(other))
                .filter_map(|other| other.windows.as_ref())
                .fold(own, |freshest, other| {
                    if other.0 > freshest.0 {
                        other
                    } else {
                        freshest
                    }
                })
        });
        ChatPlan {
            subscription: self
                .account
                .as_ref()
                .and_then(|account| account.subscription.clone()),
            windows: windows
                .map(|(_, windows)| windows.iter().map(window).collect())
                .unwrap_or_default(),
            overage: self.overage.as_ref().map(|overage| ChatPlanOverage {
                status: overage.status.clone(),
                resets_at: overage.resets_at,
                in_use: overage.in_use,
            }),
            spend: self.spend.clone(),
        }
    }
}

fn window(window: &PlanWindow) -> ChatPlanWindow {
    ChatPlanWindow {
        key: window.key.clone(),
        label: window.label.clone(),
        percent: window.percent,
        resets_at: window.resets_at,
        limited: window.limited,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(email: &str) -> Option<Account> {
        Some(Account {
            organization: Some("Example".into()),
            email: Some(email.into()),
            subscription: Some("Claude Max".into()),
        })
    }

    fn windows(percent: u8) -> PlanUsage {
        PlanUsage {
            windows: vec![PlanWindow {
                key: "five_hour".into(),
                label: "5-hour".into(),
                percent,
                resets_at: Some(1),
                limited: false,
            }],
            overage: None,
        }
    }

    fn agent(email: &str) -> AgentPlan {
        let mut plan = AgentPlan::default();
        plan.ready(account(email), false);
        plan
    }

    fn percents(plan: &ChatPlan) -> Vec<u8> {
        plan.windows.iter().map(|window| window.percent).collect()
    }

    #[test]
    fn an_agent_shows_the_freshest_windows_of_its_login_once_its_own_cli_reported_some() {
        let mut reporting = agent("a@example.invalid");
        let mut later = agent("a@example.invalid");
        let mut no_limits = agent("a@example.invalid");
        let mut other_login = agent("b@example.invalid");
        reporting.reported(windows(10), 1);
        other_login.reported(windows(90), 3);
        // Its provider reports no limits, under the same login.
        no_limits.reported(PlanUsage::default(), 4);

        assert_eq!(
            percents(&no_limits.shown([&reporting, &other_login])),
            [0u8; 0]
        );
        assert_eq!(percents(&later.shown([&reporting])), [0u8; 0]);
        later.reported(windows(20), 2);
        assert_eq!(
            percents(&reporting.shown([&later, &no_limits, &other_login])),
            [20]
        );
        assert_eq!(percents(&later.shown([&reporting])), [20]);
        reporting.reported(windows(30), 5);
        assert_eq!(percents(&later.shown([&reporting])), [30]);
        assert_eq!(
            later.shown([&reporting]).subscription.as_deref(),
            Some("Claude Max")
        );
    }

    #[test]
    fn a_report_without_windows_keeps_them_and_a_new_process_drops_them() {
        let mut plan = agent("a@example.invalid");
        plan.reported(windows(10), 1);
        let overage = PlanOverage {
            status: "allowed".into(),
            resets_at: Some(7),
            in_use: true,
        };
        plan.reported(
            PlanUsage {
                windows: vec![],
                overage: Some(overage),
            },
            2,
        );
        let shown = plan.shown([]);
        assert_eq!(percents(&shown), [10]);
        assert!(shown.overage.is_some_and(|overage| overage.in_use));

        // Relaunched, under the same login: perhaps through a provider that reports no limits.
        plan.ready(account("a@example.invalid"), true);
        assert_eq!(
            plan.shown([]),
            ChatPlan {
                subscription: Some("Claude Max".into()),
                ..ChatPlan::default()
            }
        );
    }

    #[test]
    fn a_cli_with_no_account_shares_with_no_one() {
        let mut lone = AgentPlan::default();
        let mut other = AgentPlan::default();
        lone.reported(windows(10), 1);
        other.reported(windows(20), 2);
        assert_eq!(percents(&lone.shown([&other])), [10]);
    }
}

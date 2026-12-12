//! What Devora's agents spent, by Claude Code's own count of each session's cost: a ledger the app keeps, since the CLI counts only the session it runs.
//! It lives in the app's state database, so a deleted agent's spend stays in its profile's.
//! Rows are keyed by the agent's name, so an agent created under a deleted one's name starts with its spend for the month; the profile's sums are right either way.
//! `spend_sessions` keeps a row per session and never drops one, by design: the rows are tiny.

use rusqlite::{params, Connection, OptionalExtension};

/// - `spend_days`: what an agent spent on a day of the user's calendar, in millionths of a dollar, and the prices it is at (`SpendBasis::stored`).
/// - `spend_sessions`: the latest total Claude Code reported for each of an agent's sessions, which a result counts from.
pub(crate) const SCHEMA: &str = "
    CREATE TABLE spend_days (
        profile_path TEXT NOT NULL,
        agent TEXT NOT NULL,
        day TEXT NOT NULL,
        micros INTEGER NOT NULL,
        basis TEXT NOT NULL,
        PRIMARY KEY (profile_path, agent, day)
    );
    CREATE TABLE spend_sessions (
        profile_path TEXT NOT NULL,
        agent TEXT NOT NULL,
        session_id TEXT NOT NULL,
        total_micros INTEGER NOT NULL,
        PRIMARY KEY (profile_path, agent, session_id)
    );
";

/// The prices a spend is at, as Claude Code says it priced it (`costBasis`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpendBasis {
    /// "list": API list prices, which on a subscription plan is what the use would have cost, not money spent.
    ListPrices,
    /// "managed": the prices the organization set.
    OrganizationPrices,
    /// Anything else, or a mix of the two.
    Estimated,
}

impl SpendBasis {
    fn of(cost_basis: Option<&str>) -> Self {
        match cost_basis {
            Some("list") => Self::ListPrices,
            Some("managed") => Self::OrganizationPrices,
            _ => Self::Estimated,
        }
    }

    fn stored(self) -> &'static str {
        match self {
            Self::ListPrices => "list",
            Self::OrganizationPrices => "managed",
            Self::Estimated => "estimated",
        }
    }

    fn read(stored: &str) -> Self {
        Self::of(Some(stored))
    }

    fn with(self, other: Self) -> Self {
        if self == other {
            self
        } else {
            Self::Estimated
        }
    }
}

/// A result's report of its session's cost, for [`crate::Store::record_spend`].
#[derive(Clone, Debug, PartialEq)]
pub struct SpendReport {
    pub profile_path: String,
    pub agent: String,
    pub session_id: String,
    /// The session's total so far, in dollars (`total_cost_usd`).
    pub total_usd: f64,
    /// The result's `costBasis`, when its models agree on one.
    pub cost_basis: Option<String>,
    /// Devora launched the process that reported it resuming the session (`--resume`), rather than starting it.
    pub resumed: bool,
    /// The user's local date when it came, "2026-12-12".
    pub day: String,
}

/// A sum of spend, in millionths of a dollar, and the prices it is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChatSpendAmount {
    pub micros: u64,
    pub basis: SpendBasis,
}

/// What an agent and its profile's agents spent on `day` and in its month, for the Plan widget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatSpend {
    /// The local date the sums are for, "2026-12-12": on a later day, they are no longer today's.
    pub day: String,
    pub agent_today: ChatSpendAmount,
    pub agent_month: ChatSpendAmount,
    pub agents_today: ChatSpendAmount,
    pub agents_month: ChatSpendAmount,
}

fn micros(usd: f64) -> u64 {
    (usd.max(0.0) * 1_000_000.0).round() as u64
}

/// Adds what `report` says the session spent since the ledger's last count of it.
/// - A total above the last one adds the difference: a resumed session reports what it cost before too.
/// - A total below it adds the whole total: the session started counting afresh.
/// - A session never seen adds its whole total when Devora started it, and when Devora resumed it only becomes the count's start: its cost so far was spent before the ledger knew it (an agent from before the ledger, a state database restored from before).
pub(crate) fn record(conn: &mut Connection, report: &SpendReport) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    let total = micros(report.total_usd);
    let last: Option<u64> = tx
        .query_row(
            "SELECT total_micros FROM spend_sessions WHERE profile_path = ?1 AND agent = ?2 AND session_id = ?3",
            params![report.profile_path, report.agent, report.session_id],
            |row| row.get(0),
        )
        .optional()?;
    let spent = match last {
        Some(last) if total >= last => total - last,
        Some(_) => total,
        None if report.resumed => 0,
        None => total,
    };
    tx.execute(
        "INSERT INTO spend_sessions (profile_path, agent, session_id, total_micros) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (profile_path, agent, session_id) DO UPDATE SET total_micros = excluded.total_micros",
        params![report.profile_path, report.agent, report.session_id, total],
    )?;
    if spent > 0 {
        let basis = SpendBasis::of(report.cost_basis.as_deref());
        let known: Option<(u64, String)> = tx
            .query_row(
                "SELECT micros, basis FROM spend_days WHERE profile_path = ?1 AND agent = ?2 AND day = ?3",
                params![report.profile_path, report.agent, report.day],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (micros, basis) = match known {
            Some((micros, known)) => (micros + spent, SpendBasis::read(&known).with(basis)),
            None => (spent, basis),
        };
        tx.execute(
            "INSERT INTO spend_days (profile_path, agent, day, micros, basis) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (profile_path, agent, day) DO UPDATE SET micros = excluded.micros, basis = excluded.basis",
            params![report.profile_path, report.agent, report.day, micros, basis.stored()],
        )?;
    }
    tx.commit()
}

pub(crate) fn read(
    conn: &Connection,
    profile_path: &str,
    agent: &str,
    day: &str,
) -> rusqlite::Result<Option<ChatSpend>> {
    let counted: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM spend_sessions WHERE profile_path = ?1 AND agent = ?2)",
        params![profile_path, agent],
        |row| row.get(0),
    )?;
    if !counted {
        return Ok(None);
    }
    let month = format!("{}%", day.get(..8).unwrap_or(day));
    let sum = |agent: Option<&str>, days: &str| -> rusqlite::Result<ChatSpendAmount> {
        let mut query = conn.prepare(
            "SELECT micros, basis FROM spend_days WHERE profile_path = ?1 AND (?2 IS NULL OR agent = ?2) AND day LIKE ?3",
        )?;
        let rows = query.query_map(params![profile_path, agent, days], |row| {
            Ok((row.get::<_, u64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut total = 0;
        let mut basis = None;
        for row in rows {
            let (micros, stored) = row?;
            total += micros;
            let stored = SpendBasis::read(&stored);
            basis = Some(basis.map_or(stored, |basis: SpendBasis| basis.with(stored)));
        }
        Ok(ChatSpendAmount {
            micros: total,
            basis: basis.unwrap_or(SpendBasis::Estimated),
        })
    };
    Ok(Some(ChatSpend {
        day: day.to_owned(),
        agent_today: sum(Some(agent), day)?,
        agent_month: sum(Some(agent), &month)?,
        agents_today: sum(None, day)?,
        agents_month: sum(None, &month)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;

    fn report(agent: &str, session: &str, total_usd: f64, resumed: bool, day: &str) -> SpendReport {
        SpendReport {
            profile_path: "/work".into(),
            agent: agent.into(),
            session_id: session.into(),
            total_usd,
            cost_basis: Some("list".into()),
            resumed,
            day: day.into(),
        }
    }

    fn today(store: &Store, agent: &str, day: &str) -> u64 {
        store
            .spend("/work", agent, day)
            .unwrap()
            .unwrap()
            .agent_today
            .micros
    }

    #[test]
    fn a_session_counts_what_each_result_adds_to_its_total() {
        let store = Store::new();
        assert_eq!(store.spend("/work", "Echo", "2026-12-12").unwrap(), None);
        store
            .record_spend(&report("Echo", "s1", 0.25, false, "2026-12-12"))
            .unwrap();
        assert_eq!(today(&store, "Echo", "2026-12-12"), 250_000);
        // The same session resumed in a new process reports its old total again, plus its own.
        store
            .record_spend(&report("Echo", "s1", 0.60, true, "2026-12-12"))
            .unwrap();
        assert_eq!(today(&store, "Echo", "2026-12-12"), 600_000);
        // A total below the last one started counting afresh: all of it is new.
        store
            .record_spend(&report("Echo", "s1", 0.10, false, "2026-12-12"))
            .unwrap();
        assert_eq!(today(&store, "Echo", "2026-12-12"), 700_000);
    }

    #[test]
    fn a_resumed_session_never_seen_counts_from_its_first_total() {
        let store = Store::new();
        store
            .record_spend(&report("Echo", "old", 12.5, true, "2026-12-12"))
            .unwrap();
        assert_eq!(today(&store, "Echo", "2026-12-12"), 0);
        store
            .record_spend(&report("Echo", "old", 12.75, true, "2026-12-12"))
            .unwrap();
        assert_eq!(today(&store, "Echo", "2026-12-12"), 250_000);
    }

    #[test]
    fn the_sums_cover_the_day_and_its_month_for_the_agent_and_its_profiles_agents() {
        let store = Store::new();
        store
            .record_spend(&report("Echo", "a", 1.0, false, "2026-11-30"))
            .unwrap();
        store
            .record_spend(&report("Echo", "b", 2.0, false, "2026-12-01"))
            .unwrap();
        store
            .record_spend(&report("Echo", "b", 2.5, false, "2026-12-12"))
            .unwrap();
        store
            .record_spend(&report("Foxtrot", "c", 4.0, false, "2026-12-12"))
            .unwrap();
        let mut other = report("Golf", "d", 8.0, false, "2026-12-12");
        other.profile_path = "/home".into();
        store.record_spend(&other).unwrap();
        let spend = store.spend("/work", "Echo", "2026-12-12").unwrap().unwrap();
        let amount = |micros| ChatSpendAmount {
            micros,
            basis: SpendBasis::ListPrices,
        };
        assert_eq!(
            spend,
            ChatSpend {
                day: "2026-12-12".into(),
                agent_today: amount(500_000),
                agent_month: amount(2_500_000),
                agents_today: amount(4_500_000),
                agents_month: amount(6_500_000),
            }
        );
    }

    #[test]
    fn spend_at_different_prices_is_an_estimate() {
        let store = Store::new();
        store
            .record_spend(&report("Echo", "a", 1.0, false, "2026-12-12"))
            .unwrap();
        let mut managed = report("Foxtrot", "b", 1.0, false, "2026-12-12");
        managed.cost_basis = Some("managed".into());
        store.record_spend(&managed).unwrap();
        let spend = store
            .spend("/work", "Foxtrot", "2026-12-12")
            .unwrap()
            .unwrap();
        assert_eq!(spend.agent_today.basis, SpendBasis::OrganizationPrices);
        assert_eq!(spend.agents_today.basis, SpendBasis::Estimated);
        // A day of one agent's at two kinds of prices.
        let mut unknown = report("Foxtrot", "b", 1.5, false, "2026-12-12");
        unknown.cost_basis = None;
        store.record_spend(&unknown).unwrap();
        let spend = store
            .spend("/work", "Foxtrot", "2026-12-12")
            .unwrap()
            .unwrap();
        assert_eq!(spend.agent_today.basis, SpendBasis::Estimated);
    }

    #[test]
    fn the_ledger_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let store = Store::open(&path).unwrap();
        store
            .record_spend(&report("Echo", "s1", 0.25, false, "2026-12-12"))
            .unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        // The session's last total is kept too: its next result adds only the difference.
        store
            .record_spend(&report("Echo", "s1", 0.30, true, "2026-12-12"))
            .unwrap();
        assert_eq!(today(&store, "Echo", "2026-12-12"), 300_000);
    }
}

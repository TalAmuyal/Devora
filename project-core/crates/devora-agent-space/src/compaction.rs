//! Devora owns compaction (ADR-012), and compaction only compacts: near the
//! threshold, or when the user asks, Devora sends the agent one short sweep
//! turn, then `/compact` with instructions naming what the summary keeps. The
//! sweep isn't a save: the summary carries the state of the work, and the sweep
//! only asks for loose ends and for lessons not yet written where they belong.
//! When the context is already too full for the sweep, Devora compacts without
//! it. Nothing follows a compaction, Devora's or one the CLI made itself.
//!
//! A pure state machine over the session's usage, results and compaction
//! boundaries; the space actor sends the turns it asks for.
use devora_agent::protocol::{CompactMetadata, TurnResult};
use devora_agent::transcript::SystemKind;
use serde_json::Value;

pub use devora_config::agent::DEFAULT_COMPACT_THRESHOLD as DEFAULT_THRESHOLD;

/// How full the context is, as the chat's context bar shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Context {
    pub used_tokens: u64,
    /// Zero until the first result reports the model's context window.
    pub window_tokens: u64,
    /// This agent's threshold: its own, when it has one, else the profile's.
    pub threshold_percent: u8,
    /// The profile's threshold, which the agent follows without one of its own.
    pub default_threshold_percent: u8,
    /// The agent's own threshold, as stored, even when it equals the profile's.
    pub own_threshold_percent: Option<u8>,
    pub progress: Progress,
}

/// Where a compaction is, as far as the user can act on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Idle,
    /// The user asked for one, which starts when the running turn ends.
    Requested,
    /// Its turns are running (the sweep, then compacting).
    Underway,
}

/// Why the agent sweeps before a compaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Threshold,
    Requested,
}

/// Whether the agent swept before Devora compacts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sweep {
    Swept,
    /// The sweep turn was refused: the context was too full for it.
    TooFullToSweep,
}

/// A turn Devora sends on the agent's behalf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Sweep(Trigger),
    Compact(Sweep),
}

/// What the end of a turn asks of the space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    Send(Step),
    /// Devora's `/compact` failed: the transcript says so, and what to try, in a
    /// failure row, which the chat always shows.
    CompactionFailed,
}

/// What the transcript says when Devora's `/compact` failed.
pub const COMPACTION_FAILED: &str = "Devora couldn't compact the conversation. Press Compact Now to try again, or send /compact as a prompt.";

impl Step {
    pub fn prompt(&self) -> String {
        match self {
            Self::Sweep(Trigger::Threshold) => format!("{SWEEP_AT_THRESHOLD} {SWEEP}"),
            Self::Sweep(Trigger::Requested) => format!("{SWEEP_REQUESTED} {SWEEP}"),
            Self::Compact(_) => format!("/compact {SUMMARY_KEEPS}"),
        }
    }

    /// The kind of row its announcement is: a system message, except that compacting
    /// without the sweep is a warning, which the chat shows whether or not it shows
    /// system messages, right after the error that caused it.
    pub fn row_kind(&self) -> SystemKind {
        match self {
            Self::Compact(Sweep::TooFullToSweep) => SystemKind::Warning,
            _ => SystemKind::Compaction,
        }
    }

    /// What the transcript says Devora did, before the turn it sends.
    pub fn announcement(&self, context: &Context) -> String {
        match self {
            Self::Sweep(Trigger::Threshold) => format!(
                "The context is {}% full: Devora asks the agent for a short sweep, then compacts.",
                context.percent()
            ),
            Self::Sweep(Trigger::Requested) => format!(
                "Compaction requested at {}% full: Devora asks the agent for a short sweep, then compacts.",
                context.percent()
            ),
            Self::Compact(Sweep::Swept) => "Devora compacts the conversation.".into(),
            Self::Compact(Sweep::TooFullToSweep) => {
                "The context is too full for the agent's sweep: Devora compacts the conversation now."
                    .into()
            }
        }
    }
}

impl Context {
    pub fn percent(&self) -> u64 {
        (self.used_tokens * 100)
            .checked_div(self.window_tokens)
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Idle,
    Sweeping,
    /// The CLI compacted on its own while the sweep ran: the sweep's end ends the compaction, with no `/compact`.
    CompactedWhileSweeping,
    Compacting(Sweep),
}

pub struct Compaction {
    context: Context,
    stage: Stage,
    /// The user asked for a compaction while a turn ran; it starts at that turn's result.
    requested: bool,
}

impl Compaction {
    /// The agent's own threshold (`own`), if it has one, over its profile's.
    pub fn new(own: Option<u8>, default_threshold_percent: u8) -> Self {
        Self {
            context: Context {
                used_tokens: 0,
                window_tokens: 0,
                threshold_percent: in_force(own, default_threshold_percent),
                default_threshold_percent,
                own_threshold_percent: own,
                progress: Progress::Idle,
            },
            stage: Stage::Idle,
            requested: false,
        }
    }

    pub fn context(&self) -> Context {
        Context {
            progress: match (self.stage, self.requested) {
                (Stage::Idle, false) => Progress::Idle,
                (Stage::Idle, true) => Progress::Requested,
                _ => Progress::Underway,
            },
            ..self.context
        }
    }

    /// The agent's own threshold, or none to follow the profile's; it is checked
    /// when the next turn ends, so lowering it below the current usage starts
    /// nothing by itself.
    pub fn set_threshold(&mut self, own: Option<u8>) {
        self.context.own_threshold_percent = own;
        self.context.threshold_percent = in_force(own, self.context.default_threshold_percent);
    }

    /// The user asks for a compaction with no turn running: its first step, to
    /// send now, unless one is already under way.
    pub fn begin(&mut self) -> Option<Step> {
        if self.stage != Stage::Idle {
            return None;
        }
        self.requested = false;
        self.stage = Stage::Sweeping;
        Some(Step::Sweep(Trigger::Requested))
    }

    /// The user asks for a compaction while a turn runs: it starts when that
    /// turn's result arrives, as reaching the threshold does. False when one is
    /// already under way.
    pub fn request(&mut self) -> bool {
        if self.stage != Stage::Idle {
            return false;
        }
        self.requested = true;
        true
    }

    /// A message's usage: everything the request sent, plus what it produced,
    /// is what the next request carries.
    pub fn usage(&mut self, usage: &Value) -> bool {
        let tokens = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
        let used = tokens("input_tokens")
            + tokens("cache_creation_input_tokens")
            + tokens("cache_read_input_tokens")
            + tokens("output_tokens");
        if used == 0 || used == self.context.used_tokens {
            return false;
        }
        self.context.used_tokens = used;
        true
    }

    /// The end of a turn Devora sent: learns the context window, and moves the
    /// compaction on. `stopped` says Devora interrupted the turn itself (the user's
    /// Stop), so its error is no failure to report.
    pub fn result(&mut self, result: &TurnResult, stopped: bool) -> Option<Next> {
        if let Some(window) = context_window(result) {
            self.context.window_tokens = window;
        }
        if result.is_error {
            let stage = std::mem::replace(&mut self.stage, Stage::Idle);
            self.requested = false;
            return match stage {
                // The context is too full for any ordinary turn, while `/compact`
                // still works: compact without the sweep.
                Stage::Sweeping if result.prompt_too_long() => {
                    self.stage = Stage::Compacting(Sweep::TooFullToSweep);
                    Some(Next::Send(Step::Compact(Sweep::TooFullToSweep)))
                }
                Stage::Compacting(_) if !stopped => Some(Next::CompactionFailed),
                // Any other interrupted or failed turn abandons the compaction, and
                // a request with it; the next result over the threshold starts it again.
                _ => None,
            };
        }
        let step = match self.stage {
            Stage::Idle if self.requested => {
                self.requested = false;
                self.stage = Stage::Sweeping;
                Some(Step::Sweep(Trigger::Requested))
            }
            Stage::Idle if self.over_threshold() => {
                self.stage = Stage::Sweeping;
                Some(Step::Sweep(Trigger::Threshold))
            }
            Stage::Sweeping => {
                self.stage = Stage::Compacting(Sweep::Swept);
                Some(Step::Compact(Sweep::Swept))
            }
            Stage::Compacting(_) | Stage::CompactedWhileSweeping => {
                self.stage = Stage::Idle;
                None
            }
            Stage::Idle => None,
        };
        step.map(Next::Send)
    }

    /// The end of a turn the agent's CLI started itself (`ActiveTurn::Agents`), as when a background task reports: a
    /// compaction the user asked for during it, or the threshold reached, starts now, and an interrupted or failed one
    /// drops the request, as at the end of a turn Devora sent. So an agent that works from its background tasks is
    /// compacted too. Only from `Idle`: such a turn is no step of a compaction under way.
    pub fn agents_turn_ended(&mut self, result: &TurnResult) -> Option<Step> {
        if let Some(window) = context_window(result) {
            self.context.window_tokens = window;
        }
        if result.is_error {
            self.requested = false;
            return None;
        }
        if self.stage != Stage::Idle {
            return None;
        }
        let trigger = if std::mem::take(&mut self.requested) {
            Trigger::Requested
        } else if self.over_threshold() {
            Trigger::Threshold
        } else {
            return None;
        };
        self.stage = Stage::Sweeping;
        Some(Step::Sweep(trigger))
    }

    /// A compaction boundary, Devora's own `/compact` or one the CLI made itself: `post_tokens` is how full the context
    /// is now. Nothing more is sent after either; one the CLI made during the sweep makes Devora's `/compact` needless.
    pub fn compacted(&mut self, metadata: &CompactMetadata) {
        self.context.used_tokens = metadata
            .extra
            .get("post_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if self.stage == Stage::Sweeping {
            self.stage = Stage::CompactedWhileSweeping;
        }
    }

    /// The process was replaced or stopped: any step in flight is gone.
    pub fn reset(&mut self) {
        self.stage = Stage::Idle;
        self.requested = false;
    }

    fn over_threshold(&self) -> bool {
        self.context.window_tokens > 0
            && self.context.used_tokens * 100
                >= self.context.window_tokens * u64::from(self.context.threshold_percent)
    }
}

const SWEEP_AT_THRESHOLD: &str =
    "Devora: your context is nearly full, and Devora will compact the conversation after this turn.";

const SWEEP_REQUESTED: &str =
    "Devora: the user asked to compact the conversation, and Devora will compact it after this turn.";

/// The sweep (ADR-012): loose ends, lessons not yet in their homes, and what misled the agent (optional), but not
/// the state of the work, which the summary keeps. Not eager: a lesson costs every later reader, and "nothing" is the
/// usual answer. It names the save it replaces, since agents created before it have a template that asks for one.
const SWEEP: &str = "Before it does, take a short sweep, not a save (this replaces any instruction you have to save \
what matters to memory/ before a compaction):
1. Loose ends: anything you skipped or promised that isn't done. Do it now if it's quick, or say it in your reply so \
the summary carries it.
2. Optional: anything you learned since the last compaction that isn't written down where it belongs: a rule or correction from \
your user, or a recipe you would need again, goes in memory/; a lesson about a project goes in its nearest CLAUDE.md or \
a code comment, in your current or next pull request. Put it there now.
3. Optional: if something in your instructions, a CLAUDE.md or the code misled you, and your user should know, tell \
them with message_user as an FYI: what misled you, the wording you suggest, and what it might break.

Don't write the state of your work to memory/: the summary keeps it. Most sweeps produce nothing, and \"nothing\" is a \
complete answer: every line you write costs each later reader, so record something only if it would have saved real \
time or prevented a real mistake, and is likely to come up again. Never write one to have something to report. Reply \
briefly when you're done.";

/// What `/compact` asks the summary to keep, since the summary, not `memory/`, carries the state of the work.
const SUMMARY_KEEPS: &str = "Keep what is needed to carry on: the item or task in flight, its state and its next step; \
who or what you are waiting on; open pull requests; uncommitted local work, and where it is; and the user's recent \
instructions, word for word.";

/// The threshold compaction runs at: the agent's own, as stored, limited to the range (one stored before it, 1 to 100,
/// is used as its nearest limit), else the profile's, which its config already limits.
fn in_force(own: Option<u8>, profile: u8) -> u8 {
    own.and_then(|stored| devora_config::agent::limit_compact_threshold(u64::from(stored)).ok())
        .unwrap_or(profile)
}

/// The largest window among the models the turn used (`modelUsage`).
fn context_window(result: &TurnResult) -> Option<u64> {
    result
        .extra
        .get("modelUsage")?
        .as_object()?
        .values()
        .filter_map(|model| model.get("contextWindow")?.as_u64())
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn result(is_error: bool) -> TurnResult {
        serde_json::from_value(json!({
            "subtype": if is_error { "error_during_execution" } else { "success" },
            "session_id": "s", "is_error": is_error, "num_turns": 1,
            "usage": {"input_tokens": 1, "output_tokens": 1},
            "modelUsage": {"haiku": {"contextWindow": 1000}, "opus": {"contextWindow": 200}},
        }))
        .unwrap()
    }

    /// As the pinned CLI ends a turn the API refused as too long (`session_cli.rs`
    /// asserts `terminal_reason` on it).
    fn too_long() -> TurnResult {
        serde_json::from_value(json!({
            "subtype": "success", "session_id": "s", "is_error": true, "num_turns": 1,
            "usage": {"input_tokens": 0, "output_tokens": 0},
            "result": "Prompt is too long", "terminal_reason": "prompt_too_long",
            "api_error_status": 400, "api_error_type": "invalid_request_error",
            "modelUsage": {"haiku": {"contextWindow": 1000}},
        }))
        .unwrap()
    }

    fn boundary(trigger: &str) -> CompactMetadata {
        serde_json::from_value(json!({"trigger": trigger, "pre_tokens": 900, "post_tokens": 100}))
            .unwrap()
    }

    #[test]
    fn over_the_threshold_sweeps_then_compacts_then_rests() {
        let mut compaction = Compaction::new(None, 80);
        compaction.usage(
            &json!({"input_tokens": 10, "cache_read_input_tokens": 700, "output_tokens": 50}),
        );
        assert_eq!(
            compaction.result(&result(false), false),
            None,
            "760 of 1000 is under 80%"
        );
        assert_eq!(compaction.context().window_tokens, 1000);

        compaction.usage(
            &json!({"input_tokens": 10, "cache_read_input_tokens": 790, "output_tokens": 5}),
        );
        assert!(matches!(
            compaction.result(&result(false), false),
            Some(Next::Send(Step::Sweep(_)))
        ));
        assert_eq!(
            compaction.result(&result(false), false),
            Some(Next::Send(Step::Compact(Sweep::Swept)))
        );
        compaction.compacted(&boundary("manual"));
        assert_eq!(compaction.context().used_tokens, 100);
        assert_eq!(
            compaction.result(&result(false), false),
            None,
            "nothing follows Devora's own compaction"
        );
    }

    #[test]
    fn the_sweep_is_no_save_and_compact_says_what_the_summary_keeps() {
        for trigger in [Trigger::Threshold, Trigger::Requested] {
            let sweep = Step::Sweep(trigger).prompt();
            assert!(sweep.contains("take a short sweep, not a save"), "{sweep}");
            assert!(
                sweep.contains("Don't write the state of your work to memory/"),
                "{sweep}"
            );
            assert!(
                sweep.contains("\"nothing\" is a complete answer"),
                "{sweep}"
            );
        }
        for swept in [Sweep::Swept, Sweep::TooFullToSweep] {
            let compact = Step::Compact(swept).prompt();
            assert!(
                compact.starts_with("/compact Keep what is needed to carry on:"),
                "{compact}"
            );
            assert!(
                compact.contains("the user's recent instructions, word for word"),
                "{compact}"
            );
        }
    }

    #[test]
    fn an_interrupted_step_abandons_the_compaction() {
        let mut compaction = Compaction::new(Some(50), 80);
        compaction.usage(&json!({"input_tokens": 600}));
        assert!(matches!(
            compaction.result(&result(false), false),
            Some(Next::Send(Step::Sweep(_)))
        ));
        assert_eq!(compaction.result(&result(true), false), None);
        assert!(
            matches!(
                compaction.result(&result(false), false),
                Some(Next::Send(Step::Sweep(_)))
            ),
            "still over the threshold, it starts again"
        );
    }

    #[test]
    fn a_compaction_the_cli_made_itself_is_followed_by_nothing() {
        let mut compaction = Compaction::new(None, 80);
        compaction.usage(&json!({"input_tokens": 900}));
        compaction.compacted(&boundary("auto"));
        assert_eq!(compaction.context().used_tokens, 100);
        assert_eq!(
            compaction.result(&result(false), false),
            None,
            "no turn after the one it happened in, and 10% is under the threshold"
        );
        assert_eq!(compaction.context().progress, Progress::Idle);
    }

    #[test]
    fn a_compaction_the_cli_made_during_the_sweep_ends_it_without_compact() {
        let mut compaction = Compaction::new(None, 80);
        compaction.usage(&json!({"input_tokens": 900}));
        assert_eq!(
            compaction.result(&result(false), false),
            Some(Next::Send(Step::Sweep(Trigger::Threshold)))
        );
        compaction.compacted(&boundary("auto"));
        assert_eq!(compaction.context().progress, Progress::Underway);
        assert_eq!(
            compaction.result(&result(false), false),
            None,
            "the context was just compacted: no second compaction"
        );
        assert_eq!(compaction.context().progress, Progress::Idle);
    }

    #[test]
    fn a_request_with_no_turn_running_starts_at_once_and_says_why() {
        let mut compaction = Compaction::new(None, 80);
        compaction.usage(&json!({"input_tokens": 100}));
        assert_eq!(
            compaction.result(&result(false), false),
            None,
            "10% is under 80%"
        );
        let step = compaction.begin();
        assert_eq!(step, Some(Step::Sweep(Trigger::Requested)));
        let step = step.unwrap();
        assert!(step
            .prompt()
            .starts_with("Devora: the user asked to compact"));
        assert!(step
            .announcement(&compaction.context())
            .starts_with("Compaction requested at 10% full"));
        assert_eq!(compaction.context().progress, Progress::Underway);
        assert_eq!(compaction.begin(), None, "one compaction at a time");
        assert!(!compaction.request(), "nor a second one queued behind it");
        assert_eq!(
            compaction.result(&result(false), false),
            Some(Next::Send(Step::Compact(Sweep::Swept)))
        );
        assert_eq!(compaction.result(&result(false), false), None);
        assert_eq!(compaction.context().progress, Progress::Idle);
    }

    #[test]
    fn a_request_during_a_turn_starts_at_its_result_and_an_error_drops_it() {
        let mut compaction = Compaction::new(None, 80);
        assert!(compaction.request());
        assert_eq!(compaction.context().progress, Progress::Requested);
        assert_eq!(
            compaction.result(&result(false), false),
            Some(Next::Send(Step::Sweep(Trigger::Requested))),
            "under the threshold, but asked for"
        );

        let mut compaction = Compaction::new(None, 80);
        assert!(compaction.request());
        assert_eq!(compaction.result(&result(true), false), None);
        assert_eq!(compaction.context().progress, Progress::Idle);
        assert_eq!(
            compaction.result(&result(false), false),
            None,
            "the interrupted turn took the request with it"
        );
    }

    #[test]
    fn a_new_threshold_is_checked_when_the_next_turn_ends() {
        let mut compaction = Compaction::new(None, 80);
        compaction.usage(&json!({"input_tokens": 600}));
        assert_eq!(
            compaction.result(&result(false), false),
            None,
            "60% is under 80%"
        );
        compaction.set_threshold(Some(50));
        assert_eq!(compaction.context().threshold_percent, 50);
        assert_eq!(compaction.context().default_threshold_percent, 80);
        assert_eq!(compaction.context().own_threshold_percent, Some(50));
        assert_eq!(
            compaction.context().progress,
            Progress::Idle,
            "lowering it starts nothing by itself"
        );
        assert_eq!(
            compaction.result(&result(false), false),
            Some(Next::Send(Step::Sweep(Trigger::Threshold)))
        );
    }

    #[test]
    fn the_threshold_is_checked_when_a_turn_the_agents_cli_started_ends() {
        let mut compaction = Compaction::new(None, 80);
        compaction.usage(&json!({"input_tokens": 600}));
        assert_eq!(
            compaction.agents_turn_ended(&result(false)),
            None,
            "60% is under 80%"
        );
        compaction.usage(&json!({"input_tokens": 900}));
        assert_eq!(
            compaction.agents_turn_ended(&result(true)),
            None,
            "an interrupted or failed turn starts nothing"
        );
        assert_eq!(
            compaction.agents_turn_ended(&result(false)),
            Some(Step::Sweep(Trigger::Threshold))
        );
        assert_eq!(
            compaction.agents_turn_ended(&result(false)),
            None,
            "the compaction under way goes on through Devora's own turns"
        );
        assert_eq!(compaction.context().progress, Progress::Underway);
    }

    #[test]
    fn an_own_threshold_equal_to_the_profiles_is_still_the_agents_own() {
        let mut compaction = Compaction::new(None, 80);
        compaction.set_threshold(Some(80));
        let context = compaction.context();
        assert_eq!(context.threshold_percent, 80);
        assert_eq!(
            context.own_threshold_percent,
            Some(80),
            "pinned at the profile's value, not following it"
        );
        compaction.set_threshold(None);
        assert_eq!(compaction.context().own_threshold_percent, None);
        assert_eq!(compaction.context().threshold_percent, 80);
    }

    /// From a sweep turn the API refused: `/compact` without the sweep, and nothing after it.
    fn falls_back(compaction: &mut Compaction) {
        assert_eq!(
            compaction.result(&too_long(), false),
            Some(Next::Send(Step::Compact(Sweep::TooFullToSweep)))
        );
        assert_eq!(compaction.context().progress, Progress::Underway);
        compaction.compacted(&boundary("manual"));
        assert_eq!(compaction.result(&result(false), false), None);
        assert_eq!(compaction.context().progress, Progress::Idle);
    }

    #[test]
    fn a_sweep_refused_as_too_long_at_the_threshold_compacts_without_it() {
        let mut compaction = Compaction::new(None, 80);
        compaction.usage(&json!({"input_tokens": 900}));
        assert_eq!(
            compaction.result(&result(false), false),
            Some(Next::Send(Step::Sweep(Trigger::Threshold)))
        );
        falls_back(&mut compaction);
    }

    #[test]
    fn a_requested_sweep_refused_as_too_long_compacts_without_it_whichever_turn_it_waited_for() {
        let mut compaction = Compaction::new(None, 80);
        assert_eq!(compaction.begin(), Some(Step::Sweep(Trigger::Requested)));
        falls_back(&mut compaction);

        let mut compaction = Compaction::new(None, 80);
        assert!(
            compaction.request(),
            "flagged during a turn the agent's CLI started itself"
        );
        assert_eq!(
            compaction.agents_turn_ended(&result(false)),
            Some(Step::Sweep(Trigger::Requested))
        );
        falls_back(&mut compaction);
    }

    #[test]
    fn only_a_sweep_refused_as_too_long_falls_back() {
        let mut compaction = Compaction::new(None, 80);
        compaction.begin();
        assert_eq!(
            compaction.result(&result(true), false),
            None,
            "another failure abandons the compaction"
        );
        assert_eq!(compaction.context().progress, Progress::Idle);
        assert_eq!(
            compaction.result(&too_long(), false),
            None,
            "an ordinary turn refused as too long starts nothing"
        );
    }

    #[test]
    fn a_failed_compact_is_reported_unless_the_user_stopped_it() {
        for sweep in [Sweep::Swept, Sweep::TooFullToSweep] {
            let mut compaction = Compaction::new(None, 80);
            compaction.begin();
            let swept = match sweep {
                Sweep::Swept => result(false),
                Sweep::TooFullToSweep => too_long(),
            };
            assert_eq!(
                compaction.result(&swept, false),
                Some(Next::Send(Step::Compact(sweep)))
            );
            assert_eq!(
                compaction.result(&result(true), false),
                Some(Next::CompactionFailed)
            );
            assert_eq!(compaction.context().progress, Progress::Idle);
            assert_eq!(
                compaction.begin(),
                Some(Step::Sweep(Trigger::Requested)),
                "Compact Now works again"
            );
        }

        let mut compaction = Compaction::new(None, 80);
        compaction.begin();
        compaction.result(&result(false), false);
        assert_eq!(
            compaction.result(&result(true), true),
            None,
            "a stop isn't a failure"
        );
    }
}

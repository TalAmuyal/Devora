//! Who stopped a turn: Claude Code's `Interrupt` hook (2.1.335 on; an older CLI accepts the registration and never
//! calls it), which comes before the result that ends the turn. Its output is ignored by the CLI, so the answer is empty.
use serde::Serialize;
use serde_json::Value;

/// The callback that hears the CLI's `Interrupt` hook.
pub(super) const INTERRUPT: &str = "devora-interrupt";

/// A turn's interruption, as Claude Code's hook described it. The values are kept as sent, since the CLI may add some.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Interruption {
    /// `user` (a person, or a request that doesn't say who sent it: Devora's own interrupt reads so), `session`
    /// (Claude in another session) or `system` (a hook, plugin, permission check or service).
    pub source: String,
    /// `stop`, `permission_denied` (a denial ended the turn), `rewind` or `other`.
    pub reason: String,
    /// `terminal` or `client` (Devora's own); the CLI may leave it out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

impl Interruption {
    /// The interruption a hook's input describes; None for an input without a source or a reason.
    pub(super) fn read(input: &Value) -> Option<Self> {
        Some(Self {
            source: input["source"].as_str()?.into(),
            reason: input["reason"].as_str()?.into(),
            via: input["via"].as_str().map(Into::into),
        })
    }

    /// The chat's line for a turn this interruption ended, when Devora didn't ask for it.
    pub fn stop_text(&self) -> &'static str {
        match (self.source.as_str(), self.reason.as_str()) {
            ("system", "permission_denied") => "Turn stopped: a permission check denied an action",
            ("system", _) => "Turn stopped by a hook or a service",
            ("session", _) => "Turn stopped by another Claude session",
            _ => "Turn stopped",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_hooks_input_and_names_who_stopped_the_turn() {
        let read = |input: Value| Interruption::read(&input).map(|it| it.stop_text());
        assert_eq!(
            read(
                json!({"hook_event_name": "Interrupt", "source": "system", "reason": "permission_denied", "via": "client"})
            ),
            Some("Turn stopped: a permission check denied an action")
        );
        assert_eq!(
            read(json!({"source": "system", "reason": "other"})),
            Some("Turn stopped by a hook or a service")
        );
        assert_eq!(
            read(json!({"source": "session", "reason": "stop"})),
            Some("Turn stopped by another Claude session")
        );
        assert_eq!(
            read(json!({"source": "user", "reason": "stop", "via": "terminal"})),
            Some("Turn stopped")
        );
        assert_eq!(
            read(json!({"source": "a-new-one", "reason": "stop"})),
            Some("Turn stopped"),
            "an unknown source is still a stop"
        );
        assert_eq!(
            read(json!({"source": "user"})),
            None,
            "no reason, no interruption"
        );
    }
}

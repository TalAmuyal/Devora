//! The registry's side of rendering an agent's instructions again (`devora-agent-space`'s `refresh`): a write of what
//! they are rendered from reaches the running agents it may change, and a render that fails reaches the user.

use super::{lock, Agents, Inner, Key};
use devora_agent_space::user_messages::{Agent, Kind, Outgoing, UserMessages};
use devora_app::log::{Level, Log};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

impl Agents {
    /// Devora wrote what agents' instructions are rendered from: the agent settings or knowledge bases of `profile`,
    /// or the global config (none), which every profile inherits. Each running agent it may change renders its
    /// instructions again; a paused one does at its next launch.
    pub fn instructions_changed(&self, profile: Option<&Path>) {
        let profile = profile.and_then(|profile| std::fs::canonicalize(profile).ok());
        self.refresh_where(|key_profile, _| {
            profile
                .as_ref()
                .is_none_or(|profile| key_profile == profile)
        });
    }

    /// As `instructions_changed`, for the named agents alone, each by its profile and name.
    pub(super) fn instructions_changed_of(&self, agents: &[(PathBuf, String)]) {
        let agents: Vec<(PathBuf, String)> = agents
            .iter()
            .filter_map(|(profile, name)| {
                Some((std::fs::canonicalize(profile).ok()?, name.clone()))
            })
            .collect();
        self.refresh_where(|profile, name| {
            agents
                .iter()
                .any(|(agent_profile, agent)| agent_profile == profile && agent == name)
        });
    }

    fn refresh_where(&self, picked: impl Fn(&Path, &str) -> bool) {
        let handles: Vec<_> = lock(&self.inner)
            .owners
            .iter()
            .filter(|(key, _)| picked(&key.profile, &key.name))
            .filter_map(|(key, owner)| {
                owner
                    .handle
                    .clone()
                    .map(|handle| (key.name.clone(), handle))
            })
            .collect();
        let log = self.log.clone();
        for (name, handle) in handles {
            let log = log.clone();
            self.runtime.spawn(async move {
                match handle.refresh_instructions().await {
                    Err(error) if !devora_agent_space::actor_stopped(&error) => log.write(
                        Level::Warn,
                        &format!("{name}: couldn't render its instructions again: {error}"),
                    ),
                    _ => {}
                }
            });
        }
    }
}

/// An agent's instructions couldn't be rendered (`failure`), or could again (none). The user is told once per profile
/// and message, since every agent of a profile meets the same broken template or config, until a render succeeds.
pub(super) fn rendered(
    inner: &Mutex<Inner>,
    log: &Log,
    key: &Key,
    user_messages: &dyn UserMessages,
    failure: Option<&str>,
) {
    let new = worth_telling(&mut lock(inner).instruction_failures, &key.profile, failure);
    let Some(failure) = failure.filter(|_| new) else {
        return;
    };
    let message = Outgoing {
        thread: None,
        kind: Kind::Fyi,
        subject: FAILURE_SUBJECT.into(),
        body: format!("{FAILURE_BODY}\n\n{failure}"),
    };
    let agent = Agent {
        profile: &key.profile,
        name: &key.name,
    };
    if let Err(error) = user_messages.post(&agent, message) {
        log.write(
            Level::Warn,
            &format!(
                "{}: couldn't tell the user its instructions couldn't be rendered: {error}",
                key.name
            ),
        );
    }
}

/// Whether `failure` of `profile`'s agents is news to the user, keeping what they were told in `told`.
fn worth_telling(
    told: &mut BTreeMap<PathBuf, String>,
    profile: &Path,
    failure: Option<&str>,
) -> bool {
    match failure {
        None => {
            told.remove(profile);
            false
        }
        Some(failure) => {
            told.insert(profile.to_owned(), failure.to_owned())
                .as_deref()
                != Some(failure)
        }
    }
}

const FAILURE_SUBJECT: &str = "Agents' instructions couldn't be rendered";
const FAILURE_BODY: &str = "Devora couldn't render the instructions of this profile's agents again, so they keep the ones they have. Once the template or the setting below is fixed, each agent picks it up when its next turn ends.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profiles_failure_is_told_once_until_a_render_succeeds() {
        let mut told = BTreeMap::new();
        let (work, home) = (Path::new("/work"), Path::new("/home"));
        assert!(worth_telling(&mut told, work, Some("broken")));
        assert!(
            !worth_telling(&mut told, work, Some("broken")),
            "another agent of the profile"
        );
        assert!(
            worth_telling(&mut told, home, Some("broken")),
            "another profile"
        );
        assert!(worth_telling(&mut told, work, Some("broken elsewhere")));
        assert!(!worth_telling(&mut told, work, None));
        assert!(
            worth_telling(&mut told, work, Some("broken elsewhere")),
            "broken again after a fix"
        );
    }
}

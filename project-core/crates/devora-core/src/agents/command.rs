//! Changing the Claude Code command of an existing agent: each agent keeps the command it was created with
//! (`CreationForm.command`), and this is how the user moves one to another, to a wrapper or away from one.
//!
//! A change is stored at once and takes effect at the agent's next launch; a running agent's CLI keeps the command it
//! was launched with until then, and the chat says both (`ChatClaudeCommand`), so a UI can offer the restart. The first
//! launch through a changed command may not find the conversation, when Claude Code keeps its sessions elsewhere under
//! it: the chat then says what the agent can go back to, and the user chooses between that and a new conversation.

use super::{events, lock, Agents, Key, Owner};
use devora_agent::models;
use devora_agent_space::{LaunchContext, Space, SpaceHandle};
use devora_config::config;
use devora_state::{ChatClaudeCommand, ChatUpdate, Store};
use std::path::Path;

/// Shows `owner`'s command on its chat, as `change` leaves it.
pub(super) fn show(state: &Store, owner: &mut Owner, change: impl FnOnce(&mut ChatClaudeCommand)) {
    let Some(command) = owner.command.as_mut() else {
        return;
    };
    change(command);
    if let Some(tab) = owner.tab {
        events::update(
            state,
            tab,
            owner.generation,
            ChatUpdate::ClaudeCommand {
                command: command.clone(),
            },
        );
    }
}

/// What a chat first shows of its agent's command: what it's set to, and its profile's as it is now.
pub(super) fn stored(space: &Space, key: &Key, context: &LaunchContext) -> ChatClaudeCommand {
    ChatClaudeCommand {
        set_to: space.command().to_owned(),
        runs: None,
        profile: config::claude_command(&context.global_config, key.profile.to_str()),
        resume_failed_from: None,
    }
}

impl Agents {
    /// Sets the agent on `tab` to run `command` from its next launch on. Refused, with what to do about it, unless the
    /// command can be found, answers `--version` as Claude Code does, and offers the model the agent is set to: a
    /// change the next launch would fail on is caught here, at the field. A running agent keeps its CLI.
    pub async fn set_command(
        &self,
        tab: u64,
        generation: u64,
        command: String,
    ) -> Result<(), String> {
        let command = command.trim().to_owned();
        let (key, running, context) = self.owner_for_command(tab, Some(generation))?;
        let model = match &running {
            Some(_) => self
                .state
                .chat_snapshot()
                .into_iter()
                .find(|chat| chat.tab == tab)
                .and_then(|chat| chat.model)
                .map(|model| model.set_to)
                .ok_or("Devora doesn't know this agent's model yet.")?,
            None => {
                let (stored, launch) = (key.clone(), context.clone());
                self.runtime
                    .spawn_blocking(move || {
                        Ok::<_, String>(
                            Space::open(&stored.profile, &stored.name)?
                                .launch_model(&launch)?
                                .0,
                        )
                    })
                    .await
                    .map_err(|e| e.to_string())??
            }
        };
        self.check_command(&key.profile, &command, &model, &context)
            .await?;
        match running {
            Some(handle) => {
                let (reply, received) = tokio::sync::oneshot::channel();
                let stored = command.clone();
                self.runtime.spawn(async move {
                    let _ = reply.send(handle.set_command(stored).await);
                });
                received.await.map_err(|e| e.to_string())??;
            }
            None => {
                let (stored, set) = (key.clone(), command.clone());
                self.runtime
                    .spawn_blocking(move || {
                        Space::open(&stored.profile, &stored.name)?.set_command(&set)
                    })
                    .await
                    .map_err(|e| e.to_string())??;
            }
        }
        if let Some(owner) = lock(&self.inner).owners.get_mut(&key) {
            let runs = owner.launched_command.clone();
            show(&self.state, owner, |shown| {
                shown.runs = runs.filter(|runs| *runs != command);
                shown.set_to = command;
            });
        }
        Ok(())
    }

    /// Whether an agent of `profile`, set to `model`, could launch through `command`; the error says why not.
    async fn check_command(
        &self,
        profile: &Path,
        command: &str,
        model: &str,
        context: &LaunchContext,
    ) -> Result<(), String> {
        config::check_claude_command(command)?;
        let probe = Space::command_probe_options(context, profile, command)?;
        let models = lock(&self.inner).models.clone();
        let (profile, command, model) =
            (profile.to_path_buf(), command.to_owned(), model.to_owned());
        self.runtime
            .spawn(async move {
                devora_agent_space::check_command_version(&probe, &command, &profile).await?;
                let offered = models.offered(&profile, probe).await?;
                // What no model field offers (`opusplan`, from a profile's default) is Claude Code's own to run.
                if offered.offers(&model) || models::IGNORED.contains(&model.as_str()) {
                    return Ok(());
                }
                Err(format!(
                    "Claude Code doesn't offer this agent's model {model} through “{command}”. Set the agent to a model both offer first."
                ))
            })
            .await
            .map_err(|e| e.to_string())?
    }

    /// Restarts the agent on `tab` so that it runs the command it's set to: its running turn ends first, as a pause
    /// lets it, then it launches again in the same tab.
    pub async fn restart(&self, tab: u64, generation: u64) -> Result<(), String> {
        let (key, _, context) = self.owner_for_command(tab, Some(generation))?;
        self.pause_after_turn(tab, generation)?;
        self.open(&key.profile, &key.name, context)
            .await
            .map(|_| ())
    }

    /// After a launch that couldn't resume the conversation through a changed command: sets the agent back to the
    /// command its last ready launch ran, and launches it.
    pub async fn use_previous_command(&self, tab: u64) -> Result<(), String> {
        self.change_then_open(tab, |space| {
            let previous = space
                .changed_command()?
                .ok_or("This agent has no earlier command to go back to.")?;
            space.set_command(&previous)
        })
        .await
    }

    /// After a launch that couldn't resume the conversation through a changed command: gives the conversation up
    /// (`Space::clear_conversation`) and launches the agent through the new command.
    pub async fn clear_conversation(&self, tab: u64) -> Result<(), String> {
        self.change_then_open(tab, Space::clear_conversation).await
    }

    /// Applies `change` to the stopped agent on `tab`, then opens it as the user's Retry does.
    async fn change_then_open(
        &self,
        tab: u64,
        change: impl FnOnce(&mut Space) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        let (key, running, context) = self.owner_for_command(tab, None)?;
        if running.is_some() {
            return Err("This agent is running.".into());
        }
        let stored = key.clone();
        self.runtime
            .spawn_blocking(move || change(&mut Space::open(&stored.profile, &stored.name)?))
            .await
            .map_err(|e| e.to_string())??;
        self.open(&key.profile, &key.name, context)
            .await
            .map(|_| ())
    }

    /// The agent on `tab` (of `generation`, when the caller observed one), its session when it runs one, and the launch
    /// its next one would get.
    fn owner_for_command(
        &self,
        tab: u64,
        generation: Option<u64>,
    ) -> Result<(Key, Option<SpaceHandle>, LaunchContext), String> {
        let inner = lock(&self.inner);
        let (key, owner) = inner
            .owners
            .iter()
            .find(|(_, owner)| owner.tab == Some(tab))
            .ok_or("agent is not open")?;
        if inner.closing || generation.is_some_and(|generation| owner.generation != generation) {
            return Err("agent generation is stale".into());
        }
        let running = match (owner.live, &owner.handle) {
            (false, _) => None,
            (true, Some(handle)) if !*owner.pause.borrow() => Some(handle.clone()),
            (true, _) => {
                return Err(
                    "This agent is starting or pausing. Change its command once it has.".into(),
                )
            }
        };
        let context = inner
            .launch
            .clone()
            .ok_or("Devora doesn't know how to launch this agent yet.")?;
        Ok((key.clone(), running, context))
    }
}

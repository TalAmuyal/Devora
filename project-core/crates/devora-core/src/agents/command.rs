//! Changing the Claude Code command of an existing agent: each agent keeps the command it was created with
//! (`CreationForm.command`), and this is how the user moves one to another, to a wrapper or away from one.
//!
//! A change is stored at once and takes effect at the agent's next launch; a running agent's CLI keeps the command it
//! was launched with until then, and the chat says both (`ChatClaudeCommand`), so a UI can offer the restart. The first
//! launch through a changed command may not find the conversation, when Claude Code keeps its sessions elsewhere under
//! it: the chat then says what the agent can go back to, and the user chooses between that and a new conversation.

use super::{events, lock, Agents, Guard, Key, Owner};
use devora_agent::models::{self, ModelList};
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

/// Why a change of command was refused.
#[derive(Debug)]
pub enum CommandRefusal {
    /// The command isn't found or isn't Claude Code, or the agent can't take a change now: what to do about it.
    Refused(String),
    /// The command doesn't offer the agent's model: the models it does, to switch to with it (`Agents::switch_command`),
    /// and the agent's effort, which a model that doesn't take it leaves to Claude Code's default.
    ModelNotOffered {
        model: String,
        effort: Option<String>,
        offered: ModelList,
    },
}

impl From<String> for CommandRefusal {
    fn from(message: String) -> Self {
        CommandRefusal::Refused(message)
    }
}

impl From<&str> for CommandRefusal {
    fn from(message: &str) -> Self {
        CommandRefusal::Refused(message.to_owned())
    }
}

impl Agents {
    /// Sets the agent on `tab` to run `command` from its next launch on. Refused, with what to do about it, unless the
    /// command can be found, answers `--version` as Claude Code does, and offers the model the agent is set to: a
    /// change the next launch would fail on is caught here, at the field. A command that doesn't offer the model is
    /// refused with the models it does (`CommandRefusal::ModelNotOffered`), for `switch_command`. A running agent keeps
    /// its CLI.
    pub async fn set_command(
        &self,
        tab: u64,
        generation: u64,
        command: String,
    ) -> Result<(), CommandRefusal> {
        let command = command.trim().to_owned();
        let (key, running, context) = self.owner_for_command(tab, Some(generation))?;
        let (model, effort) = self
            .agent_model(tab, &key, running.is_some(), &context)
            .await?;
        let offered = self
            .offered_through(&key.profile, &command, &context)
            .await?;
        // What no model field offers (`opusplan`, typed when the agent was created) is Claude Code's own to run: an
        // agent set to it passes, and never gets the list to switch from.
        if !offered.offers(&model) && !models::IGNORED.contains(&model.as_str()) {
            return Err(CommandRefusal::ModelNotOffered {
                model,
                effort,
                offered,
            });
        }
        match running {
            Some(handle) => {
                let stored = command.clone();
                self.on_runtime(async move { handle.set_command(stored).await })
                    .await?;
            }
            None => {
                let set = command.clone();
                self.with_space(&key, move |space| space.set_command(&set))
                    .await?;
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

    /// Switches the agent on `tab` to `command` together with `model`, one `command` offers, where `set_command` refused
    /// the command for the agent's own model. Both are stored in one write, with the agent's effort when `model` takes
    /// it, else none (Claude Code's default). A running agent can't take the model, which its CLI doesn't offer: its
    /// running turn ends first, as Restart Now lets it, and it launches again with both. Going back after a launch that
    /// can't resume the conversation restores the model too (`Space::use_previous_command`).
    pub async fn switch_command(
        &self,
        tab: u64,
        generation: u64,
        command: String,
        model: String,
    ) -> Result<(), String> {
        let command = command.trim().to_owned();
        let (key, running, context) = self.owner_for_command(tab, Some(generation))?;
        let offered = self
            .offered_through(&key.profile, &command, &context)
            .await?;
        if !offered.offers(&model) {
            return Err(format!(
                "Claude Code doesn't offer the model {model} through “{command}”."
            ));
        }
        let (_, effort) = self
            .agent_model(tab, &key, running.is_some(), &context)
            .await?;
        let effort = effort.filter(|effort| {
            offered
                .effort_levels(&model)
                .is_some_and(|levels| levels.contains(effort))
        });
        let choice = devora_agent_space::ModelChoice { model, effort };
        if running.is_none() {
            self.with_space(&key, move |space| space.switch_command(&command, choice))
                .await?;
            return self
                .open(&key.profile, &key.name, context)
                .await
                .map(|_| ());
        }
        // The pause can't be taken back once asked for, so the switch goes on from here. If the app quits meanwhile,
        // the agent comes back paused on its old command, as after a quit during Restart Now.
        self.pause_after_turn(tab, generation)?;
        self.stopped(&key).await;
        // The user may have closed the agent's tab during the turn: then nothing is switched, and it isn't reopened.
        if !lock(&self.inner)
            .owners
            .get(&key)
            .is_some_and(|owner| owner.tab == Some(tab))
        {
            return Err(
                "The agent's tab was closed before its turn ended, so nothing was switched.".into(),
            );
        }
        // The command may have gone or changed during the turn: it's checked again before it's written.
        let written = match self.offered_through(&key.profile, &command, &context).await {
            Ok(offered) if offered.offers(&choice.model) => {
                self.with_space(&key, move |space| space.switch_command(&command, choice))
                    .await
            }
            Ok(_) => Err(format!(
                "Claude Code no longer offers the model {} through “{command}”.",
                choice.model
            )),
            Err(error) => Err(error),
        };
        // The user didn't pause the agent: it runs again, on its old command when the switch couldn't be written.
        let opened = self
            .open(&key.profile, &key.name, context)
            .await
            .map(|_| ());
        written.and(opened)
    }

    /// The model and effort the agent on `tab` is set to: as its chat says while it runs (a choice made in this run
    /// included), else as its space stores them.
    async fn agent_model(
        &self,
        tab: u64,
        key: &Key,
        running: bool,
        context: &LaunchContext,
    ) -> Result<(String, Option<String>), String> {
        if running {
            let model = self
                .chat_model(tab)
                .ok_or("Devora doesn't know this agent's model yet.")?;
            return Ok((model, self.chat_effort(tab)));
        }
        let launch = context.clone();
        self.with_space(key, move |space| space.launch_model(&launch))
            .await
    }

    /// The models `command` offers an agent of `profile`, once it's found and answers `--version` as Claude Code does;
    /// the error says why not.
    async fn offered_through(
        &self,
        profile: &Path,
        command: &str,
        context: &LaunchContext,
    ) -> Result<ModelList, String> {
        config::check_claude_command(command)?;
        let probe = Space::command_probe_options(context, profile, command)?;
        let models = lock(&self.inner).models.clone();
        let (profile, command) = (profile.to_path_buf(), command.to_owned());
        self.runtime
            .spawn(async move {
                devora_agent_space::check_command_version(&probe, &command, &profile).await?;
                models.offered(&profile, probe).await
            })
            .await
            .map_err(|e| e.to_string())?
    }

    /// What the chat on `tab` says the agent's model is set to.
    fn chat_model(&self, tab: u64) -> Option<String> {
        self.state
            .chat_snapshot()
            .into_iter()
            .find(|chat| chat.tab == tab)
            .and_then(|chat| chat.model)
            .map(|model| model.set_to)
    }

    /// The effort the chat on `tab` says the agent is set to; none is Claude Code's default.
    fn chat_effort(&self, tab: u64) -> Option<String> {
        self.state
            .chat_snapshot()
            .into_iter()
            .find(|chat| chat.tab == tab)
            .and_then(|chat| chat.effort)
            .and_then(|effort| effort.set_to)
    }

    /// Waits until the agent of `key` has stopped (its owner is done), as a pause it was asked for ends.
    async fn stopped(&self, key: &Key) {
        let done = lock(&self.inner)
            .owners
            .get(key)
            .map(|owner| owner.done.subscribe());
        if let Some(mut done) = done {
            let _ = done.wait_for(|done| *done).await;
        }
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
    /// command its last ready launch ran, with the model and effort a switch moved it off, and launches it.
    pub async fn use_previous_command(&self, tab: u64) -> Result<(), String> {
        self.change_then_open(tab, Space::use_previous_command)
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
        self.with_space(&key, change).await?;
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
        let (key, owner) = inner.owner_for(tab, generation, Guard::Open)?;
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

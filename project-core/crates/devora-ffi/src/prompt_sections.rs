//! The prompt-section inventories, for the Prompt Sections page, and an agent's links, for the New Agent dialog and
//! the agent's instructions sheet (`devora-core`'s `agents::prompt_sections`). A scope is a profile's path, or none
//! for the global inventory.
use crate::{CoreError, DevoraCore};
use devora_core::agent_config::sections as inventory;
use devora_core::agents::{SectionLink, SectionScope};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PromptSectionScope {
    Global,
    Profile,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptSectionLink {
    pub scope: PromptSectionScope,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptSection {
    pub name: String,
    /// What the name is compared by (`prompt_section_key`).
    pub key: String,
    /// The file a linked entry points at; none for one Devora stores.
    pub linked_file: Option<String>,
    /// The content's size in bytes, when it can be read.
    pub size: Option<u64>,
    /// Why it can't be used, when it can't.
    pub problem: Option<String>,
    /// The agents that link to it: by name, or "<profile>/<name>" for a global entry.
    pub used_by: Vec<String>,
    /// The templates that list it, which keep it from being removed.
    pub in_templates: Vec<String>,
}

/// An agent's role, intro and sections, as its instructions sheet edits them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AgentSections {
    /// The agent's own role; none follows the profile's.
    pub role: Option<String>,
    /// An intro entry; none: its own intro, or none.
    pub intro_entry: Option<PromptSectionLink>,
    /// Its own intro, when it has no intro entry.
    pub intro: Option<String>,
    pub sections: Vec<PromptSectionLink>,
    /// The template its instructions are made of (Template v2): when there is one, it alone says what the sections
    /// are, and `intro_entry` and `sections` are empty.
    pub template: Option<crate::prompt_templates::PromptTemplateRef>,
}

/// A section Devora ships with: shown read-only, and no agent links one.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BuiltinSection {
    pub name: String,
    /// What the name is compared by (`prompt_section_key`).
    pub key: String,
    /// The content's size in bytes.
    pub size: u64,
}

/// The sizes the UI warns over and the reads are cut at, as the core has them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptSectionLimits {
    pub budget: u64,
    pub read_limit: u64,
    pub name_limit: u32,
}

impl From<PromptSectionScope> for SectionScope {
    fn from(scope: PromptSectionScope) -> Self {
        match scope {
            PromptSectionScope::Global => SectionScope::Global,
            PromptSectionScope::Profile => SectionScope::Profile,
        }
    }
}

impl From<SectionScope> for PromptSectionScope {
    fn from(scope: SectionScope) -> Self {
        match scope {
            SectionScope::Global => PromptSectionScope::Global,
            SectionScope::Profile => PromptSectionScope::Profile,
        }
    }
}

impl From<PromptSectionLink> for SectionLink {
    fn from(link: PromptSectionLink) -> Self {
        SectionLink {
            scope: link.scope.into(),
            name: link.name,
        }
    }
}

impl From<SectionLink> for PromptSectionLink {
    fn from(link: SectionLink) -> Self {
        PromptSectionLink {
            scope: link.scope.into(),
            name: link.name,
        }
    }
}

impl DevoraCore {
    /// The registered profiles, the ones a global entry may be linked from.
    pub(crate) fn profiles(&self) -> Result<Vec<PathBuf>, CoreError> {
        devora_core::profile::registered_paths(&self.config_path)?
            .into_iter()
            .map(|path| Ok(PathBuf::from(devora_core::config::expand_tilde(&path)?)))
            .collect()
    }

    /// Turns the config's intro and custom sections into entries and links every agent from before to them
    /// (`Agents::migrate_sections`), before any agent launches.
    pub(crate) async fn migrate_prompt_sections(&self) -> Result<(), CoreError> {
        let profiles = self.profiles()?;
        Ok(self
            .agents
            .migrate_sections(&self.config_path, &profiles)
            .await?)
    }

    /// Template v2's migration (`devora_core`'s `templates_migration`), after the sections': what the user is told of
    /// it is reported, as a failure of the sections' migration is.
    pub(crate) async fn migrate_prompt_templates(&self) -> Result<(), CoreError> {
        let profiles = self.profiles()?;
        let migration = self
            .agents
            .migrate_templates(&self.config_path, &profiles)
            .await?;
        for notice in migration.notices {
            self.tell_once(&profiles, notice);
        }
        Ok(())
    }

    /// Posts a migration's notice to the user's inbox as an FYI from Devora, unless the profile's inbox has one by its
    /// subject already (archived included), so a case met at every start is told once. One for the global config goes
    /// to the first profile, since every message is a profile's.
    fn tell_once(
        &self,
        profiles: &[std::path::PathBuf],
        notice: devora_core::agents::TemplatesNotice,
    ) {
        let Some(profile) = notice.profile.clone().or_else(|| profiles.first().cloned()) else {
            self.log.warn(&notice.body);
            return;
        };
        let told = self.user_inbox().ok().and_then(|inbox| {
            inbox
                .list(&devora_core::user_inbox::List {
                    profile: Some(profile.to_string_lossy().into_owned()),
                    filter: devora_core::user_inbox::Filter::All,
                    before: None,
                    limit: u32::MAX,
                })
                .ok()
        });
        if told.is_some_and(|told| {
            told.iter()
                .any(|conversation| conversation.subject == notice.subject)
        }) {
            return;
        }
        if let Err(error) =
            self.agent_messages()
                .post_from_devora(&profile, &notice.subject, &notice.body)
        {
            self.log.warn(&format!(
                "{} (couldn't tell the user: {error})",
                notice.body
            ));
        }
    }
}

#[uniffi::export]
impl DevoraCore {
    pub fn prompt_section_limits(&self) -> PromptSectionLimits {
        PromptSectionLimits {
            budget: inventory::BUDGET,
            read_limit: inventory::READ_LIMIT,
            name_limit: inventory::NAME_LIMIT as u32,
        }
    }

    /// A scope's entries, by name, with the agents that link to each.
    pub fn list_prompt_sections(
        &self,
        profile_path: Option<String>,
    ) -> Result<Vec<PromptSection>, CoreError> {
        let profiles = self.profiles()?;
        Ok(self
            .agents
            .list_sections(
                profile_path.as_deref().map(Path::new),
                &self.config_path,
                &profiles,
            )?
            .into_iter()
            .map(|listed| PromptSection {
                key: inventory::key(&listed.entry.name),
                name: listed.entry.name,
                linked_file: match listed.entry.kind {
                    inventory::Kind::Stored => None,
                    inventory::Kind::Linked(target) => Some(target.to_string_lossy().into_owned()),
                },
                size: listed.entry.size,
                problem: listed.entry.problem,
                used_by: listed.used_by,
                in_templates: listed.in_templates,
            })
            .collect())
    }

    /// An entry's content, as it goes into the instructions.
    pub fn read_prompt_section(
        &self,
        profile_path: Option<String>,
        name: String,
    ) -> Result<String, CoreError> {
        Ok(inventory::read(
            &self.section_folder(profile_path.as_deref()),
            &name,
        )?)
    }

    /// The sections Devora ships, in name order.
    pub fn builtin_prompt_sections(&self) -> Vec<BuiltinSection> {
        inventory::builtins()
            .map(|(name, text)| BuiltinSection {
                key: inventory::key(name),
                name: name.to_owned(),
                size: text.len() as u64,
            })
            .collect()
    }

    /// A built-in section's text.
    pub fn read_builtin_prompt_section(&self, name: String) -> Result<String, CoreError> {
        inventory::builtin(&name)
            .map(str::to_owned)
            .ok_or_else(|| CoreError::Failed {
                message: format!("There is no built-in section named “{name}”."),
            })
    }

    /// What linking `path` would show: its content, read by the inventory's rules (its size, text, a regular file), or
    /// why it can't be used.
    pub fn read_prompt_section_file(&self, path: String) -> Result<String, CoreError> {
        Ok(inventory::read_file(Path::new(&path))?)
    }

    /// What an entry's name is compared by, as every comparison of the core makes it: two names with the same key name
    /// the same entry.
    pub fn prompt_section_key(&self, name: String) -> Result<String, CoreError> {
        Ok(inventory::key(&name))
    }

    /// Whether `name` can name a new entry of the scope: a refusal to show, or none.
    pub fn check_prompt_section_name(
        &self,
        profile_path: Option<String>,
        name: String,
        previous: Option<String>,
    ) -> Result<Option<String>, CoreError> {
        if let Err(refusal) = inventory::check_name(&name) {
            return Ok(Some(refusal));
        }
        let taken = inventory::find(&self.section_folder(profile_path.as_deref()), &name)?;
        Ok(taken
            .filter(|taken| {
                previous
                    .as_deref()
                    .is_none_or(|previous| inventory::key(previous) != inventory::key(taken))
            })
            .map(|taken| format!("There's already a section named \"{taken}\".")))
    }

    /// Saves a stored entry, creating it when there is none by that name.
    pub fn save_prompt_section(
        &self,
        profile_path: Option<String>,
        name: String,
        content: String,
    ) -> Result<(), CoreError> {
        Ok(self.agents.save_section(
            profile_path.as_deref().map(Path::new),
            &self.config_path,
            &name,
            &content,
        )?)
    }

    /// Links an entry to a file the user keeps, creating it or re-pointing it.
    pub fn link_prompt_section(
        &self,
        profile_path: Option<String>,
        name: String,
        target: String,
    ) -> Result<(), CoreError> {
        Ok(self.agents.link_section(
            profile_path.as_deref().map(Path::new),
            &self.config_path,
            &name,
            Path::new(&target),
        )?)
    }

    /// Removes an entry, refused while a template lists it; the agents that link to it keep its last text.
    pub fn remove_prompt_section(
        &self,
        profile_path: Option<String>,
        name: String,
    ) -> Result<(), CoreError> {
        let profiles = self.profiles()?;
        Ok(self.agents.remove_section(
            profile_path.as_deref().map(Path::new),
            &self.config_path,
            &profiles,
            &name,
        )?)
    }

    /// Renames an entry and the links to it: the agents the change couldn't reach, which show it missing.
    pub async fn rename_prompt_section(
        &self,
        profile_path: Option<String>,
        from: String,
        to: String,
    ) -> Result<Vec<String>, CoreError> {
        let profiles = self.profiles()?;
        Ok(self
            .agents
            .rename_section(
                profile_path.as_deref().map(Path::new),
                &self.config_path,
                &profiles,
                &from,
                &to,
            )
            .await?)
    }

    /// An agent's role, intro and sections, as stored.
    pub fn agent_sections(
        &self,
        profile_path: String,
        name: String,
    ) -> Result<AgentSections, CoreError> {
        let form = self.agents.form(Path::new(&profile_path), &name)?;
        Ok(AgentSections {
            role: form.role,
            intro_entry: form.sections.intro.map(Into::into),
            intro: form.inputs.get("intro").cloned(),
            sections: form.sections.list.into_iter().map(Into::into).collect(),
            template: form.sections.template.map(Into::into),
        })
    }

    /// The instructions the agent would have with `sections` set, as setting them would make them.
    pub fn agent_sections_preview(
        &self,
        profile_path: String,
        name: String,
        sections: AgentSections,
    ) -> Result<String, CoreError> {
        Ok(self.agents.instructions_preview(
            Path::new(&profile_path),
            &self.config_path,
            &name,
            sections.role,
            sections.intro,
            &agent_links(sections.intro_entry, sections.sections, sections.template),
        )?)
    }

    /// Sets an agent's role, intro and sections; a running agent renders its instructions again.
    pub async fn set_agent_sections(
        &self,
        profile_path: String,
        name: String,
        sections: AgentSections,
    ) -> Result<(), CoreError> {
        Ok(self
            .agents
            .set_agent_sections(
                Path::new(&profile_path),
                &name,
                sections.role,
                sections.intro,
                agent_links(sections.intro_entry, sections.sections, sections.template),
            )
            .await?)
    }
}

impl DevoraCore {
    fn section_folder(&self, profile_path: Option<&str>) -> PathBuf {
        match profile_path {
            Some(profile) => inventory::folder(Path::new(profile)),
            None => inventory::global_folder(&self.config_path),
        }
    }
}

/// An agent's links as the core keeps them: its template alone when it has one, else its intro entry and sections.
fn agent_links(
    intro_entry: Option<PromptSectionLink>,
    sections: Vec<PromptSectionLink>,
    template: Option<crate::prompt_templates::PromptTemplateRef>,
) -> devora_core::agents::Sections {
    match template {
        Some(template) => devora_core::agents::Sections {
            template: Some(template.into()),
            ..devora_core::agents::Sections::new()
        },
        None => devora_core::agents::Sections {
            intro: intro_entry.map(Into::into),
            list: sections.into_iter().map(Into::into).collect(),
            ..devora_core::agents::Sections::new()
        },
    }
}

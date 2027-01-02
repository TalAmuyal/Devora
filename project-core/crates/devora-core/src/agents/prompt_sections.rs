//! The registry's side of the prompt-section inventories (ADR-012; `devora_config::agent::sections` owns the folders,
//! `devora_agent_space::sections` an agent's links): what the user does to an entry reaches the agents that link to it,
//! and the migration that turns the config's intro and custom sections into entries.
//!
//! - **An edit** (saving, linking, removing) is a change to what instructions are rendered from: the running agents of
//!   the scope render theirs again (`instructions_changed`); a removed entry renders as its last text.
//! - **A rename** rewrites the links of every agent that has one, across profiles for a global entry, through
//!   `deliver`, which reaches a running agent's actor or opens a paused one's space. One it can't reach in time keeps the
//!   old name, so it shows the entry missing and keeps its text, as after a rename made by hand.
//! - **The migration** runs at startup, before any agent launches, in an order a crash can't break: (a) the config's
//!   intro and custom sections become entries (one with the same name and content is reused); (b) each form from before
//!   the inventory links to what it followed, and is marked migrated (`sections::VERSION`), so it's never migrated
//!   again; (c) a scope's old keys are removed only once every agent that could follow them is migrated, else the next
//!   start tries again.
use super::{prompt_templates, Agents, ForAgent, SectionLink, SectionScope, SectionsChange};
use devora_agent_space::sections::{keep_as_entry, VERSION};
use devora_agent_space::Space;
use devora_app::log::Level;
use devora_config::agent::{sections as inventory, templates};
use std::path::{Path, PathBuf};

/// The names the migration gives the config's intro and custom sections.
pub const MIGRATED_INTRO: &str = "Intro";
pub const MIGRATED_SECTIONS: &str = "Custom sections";

/// One entry of a scope's inventory, with what uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedSection {
    pub entry: inventory::Entry,
    /// The agents that have it: "<profile name>/<agent>" for a global entry, the agent's name for a profile's.
    pub used_by: Vec<String>,
    /// The templates that list it, as `prompt_templates` names them.
    pub in_templates: Vec<String>,
}

/// Where a scope's inventory is: the profile's, or the global one (none).
fn folder(profile: Option<&Path>, global_config: &Path) -> PathBuf {
    match profile {
        Some(profile) => inventory::folder(profile),
        None => inventory::global_folder(global_config),
    }
}

fn scope(profile: Option<&Path>) -> SectionScope {
    match profile {
        Some(_) => SectionScope::Profile,
        None => SectionScope::Global,
    }
}

/// The profiles whose agents may link to the scope's entries: the one, or every profile for the global scope.
fn reached<'a>(profile: Option<&'a Path>, profiles: &'a [PathBuf]) -> Vec<&'a Path> {
    match profile {
        Some(profile) => vec![profile],
        None => profiles.iter().map(PathBuf::as_path).collect(),
    }
}

/// How a global entry's users name the profile an agent is in.
fn profile_label(profile: &Path) -> String {
    profile
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn links_to(
    sections: &devora_agent_space::sections::Sections,
    scope: SectionScope,
    name: &str,
) -> bool {
    let key = inventory::key(name);
    sections
        .links()
        .any(|link| link.scope == scope && inventory::key(&link.name) == key)
}

impl Agents {
    /// A scope's entries, each with the agents that link to it or have it through their template, whichever template of
    /// its bases lists it. An agent whose template can't be resolved has none.
    pub fn list_sections(
        &self,
        profile: Option<&Path>,
        global_config: &Path,
        profiles: &[PathBuf],
    ) -> Result<Vec<ListedSection>, String> {
        let scope = scope(profile);
        let mut spaces = vec![];
        for reached in reached(profile, profiles) {
            let label = profile.is_none().then(|| profile_label(reached));
            for space in Space::list(reached)? {
                if let Some(sections) = space.sections {
                    let name = match &label {
                        Some(label) => format!("{label}/{}", space.name),
                        None => space.name,
                    };
                    let through_template = sections
                        .template
                        .as_ref()
                        .and_then(|template| {
                            self.resolve_template(Some(reached), global_config, &template.to_ref())
                                .ok()
                        })
                        .map(|resolved| resolved.sections)
                        .unwrap_or_default();
                    spaces.push((name, sections, through_template));
                }
            }
        }
        inventory::list(&folder(profile, global_config))?
            .into_iter()
            .map(|entry| {
                let this = templates::Ref::new(prompt_templates::scope(profile), &entry.name);
                Ok(ListedSection {
                    used_by: spaces
                        .iter()
                        .filter(|(_, sections, through_template)| {
                            links_to(sections, scope, &entry.name)
                                || through_template
                                    .iter()
                                    .any(|listed| prompt_templates::same(listed, &this))
                        })
                        .map(|(name, _, _)| name.clone())
                        .collect(),
                    in_templates: self.section_templates(
                        profile,
                        global_config,
                        profiles,
                        &entry.name,
                    )?,
                    entry,
                })
            })
            .collect()
    }

    /// Saves a stored entry, creating it when there is none by that name.
    pub fn save_section(
        &self,
        profile: Option<&Path>,
        global_config: &Path,
        name: &str,
        content: &str,
    ) -> Result<(), String> {
        inventory::save(&folder(profile, global_config), name, content)?;
        self.instructions_changed(profile);
        Ok(())
    }

    /// Links an entry to a file the user keeps, creating it or re-pointing it.
    pub fn link_section(
        &self,
        profile: Option<&Path>,
        global_config: &Path,
        name: &str,
        target: &Path,
    ) -> Result<(), String> {
        inventory::link(&folder(profile, global_config), name, target)?;
        self.instructions_changed(profile);
        Ok(())
    }

    /// Removes an entry, refused while a template lists it; the agents that link to it keep its last text, and are told
    /// it's missing.
    pub fn remove_section(
        &self,
        profile: Option<&Path>,
        global_config: &Path,
        profiles: &[PathBuf],
        name: &str,
    ) -> Result<(), String> {
        let listed_in = self.section_templates(profile, global_config, profiles, name)?;
        if !listed_in.is_empty() {
            return Err(format!(
                "\"{name}\" is in the templates {}.",
                listed_in.join(", ")
            ));
        }
        inventory::remove(&folder(profile, global_config), name)?;
        self.instructions_changed(profile);
        Ok(())
    }

    /// Renames an entry, the templates that list it and the links to it; the templates and agents the change couldn't
    /// reach, which show it missing.
    pub async fn rename_section(
        &self,
        profile: Option<&Path>,
        global_config: &Path,
        profiles: &[PathBuf],
        from: &str,
        to: &str,
    ) -> Result<Vec<String>, String> {
        let scope = scope(profile);
        let folder = folder(profile, global_config);
        let from = inventory::find(&folder, from)?
            .ok_or_else(|| format!("There's no section named \"{from}\"."))?;
        // Copied to its new name first (which refuses a name that's taken) and removed last, once everything that names
        // it follows, so a stop in between leaves both and everything names one that is there; a retry resumes. A
        // change of case only can't be copied, and is renamed in place.
        let copied = inventory::key(&from) != inventory::key(to);
        if copied {
            inventory::copy(&folder, &from, to)?;
        } else {
            inventory::rename(&folder, &from, to)?;
        }
        let mut unreached = self.rename_in_templates(
            profile,
            global_config,
            profiles,
            devora_config::agent::templates::Named::Section,
            &from,
            to,
        )?;
        // A profile or an agent that can't be reached is reported, not an error, and keeps the old entry.
        for reached in reached(profile, profiles) {
            let named = |agent: &str| match profile {
                Some(_) => agent.to_owned(),
                None => format!("{}/{agent}", profile_label(reached)),
            };
            let spaces = match Space::list(reached) {
                Ok(spaces) => spaces,
                Err(error) => {
                    self.log.write(
                        Level::Warn,
                        &format!("{}: its agents' links to \"{from}\" couldn't follow the rename to \"{to}\": {error}", reached.display()),
                    );
                    unreached.push(format!("every agent of {}", profile_label(reached)));
                    continue;
                }
            };
            for space in spaces {
                if !space
                    .sections
                    .as_ref()
                    .is_some_and(|sections| links_to(sections, scope, &from))
                {
                    continue;
                }
                let change = SectionsChange::Rename {
                    scope,
                    from: from.clone(),
                    to: to.to_owned(),
                };
                if let Err(error) = self
                    .deliver(reached, &space.name, ForAgent::Sections(change))
                    .await
                {
                    self.log.write(
                        Level::Warn,
                        &format!("{}: its link to \"{from}\" couldn't follow the rename to \"{to}\": {error}", space.name),
                    );
                    unreached.push(named(&space.name));
                }
            }
        }
        // What couldn't follow still names the old one, so it stays.
        if copied && unreached.is_empty() {
            inventory::remove(&folder, &from)?;
        }
        Ok(unreached)
    }

    /// An agent's creation form as stored, its links included; refused until it's migrated.
    pub fn form(
        &self,
        profile: &Path,
        name: &str,
    ) -> Result<devora_agent_space::CreationForm, String> {
        let form = Space::read_form(profile, name)?;
        devora_agent_space::sections::migrated(name, &form)?;
        Ok(form)
    }

    /// Sets an agent's own intro (none: no intro of its own) and links: its template, or
    /// its intro entry and prompt sections.
    pub async fn set_agent_sections(
        &self,
        profile: &Path,
        global_config: &Path,
        name: &str,
        intro: Option<String>,
        sections: devora_agent_space::sections::Sections,
    ) -> Result<(), String> {
        let change = SectionsChange::Set {
            intro,
            sections: devora_agent_space::sections::Sections {
                version: VERSION,
                ..sections
            },
            global_config: global_config.to_owned(),
        };
        self.deliver(profile, name, ForAgent::Sections(change))
            .await
    }

    /// The instructions an agent would have with its own intro and links set as given, without setting them
    /// (`Space::instructions_preview`).
    pub fn instructions_preview(
        &self,
        profile: &Path,
        global_config: &Path,
        name: &str,
        intro: Option<String>,
        links: &devora_agent_space::sections::Sections,
    ) -> Result<String, String> {
        Space::instructions_preview(profile, global_config, name, &intro, links)
    }

    /// The migration to the inventories (the module's rules), for every profile, before any agent launches.
    pub async fn migrate_sections(
        &self,
        global_config: &Path,
        profiles: &[PathBuf],
    ) -> Result<(), String> {
        let mut global_done = true;
        for profile in profiles {
            let done = self.migrate_profile(global_config, profile).await;
            if let Err(error) = &done {
                self.log.write(
                    Level::Warn,
                    &format!(
                        "{}: its intro and custom sections couldn't all become prompt sections yet: {error}",
                        profile.display()
                    ),
                );
            }
            global_done &= done.is_ok();
        }
        if global_done {
            // The global file's own values, which a profile that sets its own never resolved to, are kept too.
            let config = devora_config::agent::read_global(global_config)?;
            let folder = inventory::global_folder(global_config);
            for (placeholder, name) in [
                ("intro", MIGRATED_INTRO),
                ("custom.sections", MIGRATED_SECTIONS),
            ] {
                if let Some((text, _)) = config
                    .inputs
                    .get(placeholder)
                    .filter(|(text, _)| !text.trim().is_empty())
                {
                    keep_as_entry(&folder, name, text)?;
                }
            }
            devora_config::agent::remove_intro_and_sections(global_config)?;
        }
        Ok(())
    }

    async fn migrate_profile(&self, global_config: &Path, profile: &Path) -> Result<(), String> {
        // (a) What the profile's agents followed becomes entries, in the scope that set it.
        let config = devora_config::agent::read(global_config, profile)?;
        let entry = |placeholder: &str, name: &str| -> Result<Option<SectionLink>, String> {
            let Some((text, set_by)) = config
                .inputs
                .get(placeholder)
                .filter(|(text, _)| !text.trim().is_empty())
            else {
                return Ok(None);
            };
            let scope = match set_by {
                devora_config::agent::Scope::Global => SectionScope::Global,
                devora_config::agent::Scope::Profile => SectionScope::Profile,
            };
            let name = keep_as_entry(&scope.folder(profile, global_config), name, text)?;
            Ok(Some(SectionLink { scope, name }))
        };
        let intro = entry("intro", MIGRATED_INTRO)?;
        let sections = entry("custom.sections", MIGRATED_SECTIONS)?;
        // (b) Each form from before links to them; (c) the keys go once none is left.
        let mut failed = vec![];
        for space in Space::list(profile)? {
            if space
                .sections
                .as_ref()
                .is_some_and(|sections| sections.version >= VERSION)
            {
                continue;
            }
            let change = SectionsChange::Migrate {
                intro: intro.clone(),
                sections: sections.clone(),
                global_config: global_config.to_owned(),
            };
            if let Err(error) = self
                .deliver(profile, &space.name, ForAgent::Sections(change))
                .await
            {
                failed.push(format!("{}: {error}", space.name));
            }
        }
        if !failed.is_empty() {
            return Err(failed.join("; "));
        }
        devora_config::agent::remove_intro_and_sections(&profile.join("config.json"))
    }
}

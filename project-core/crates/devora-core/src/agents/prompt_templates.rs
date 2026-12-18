//! The registry's side of the prompt templates (ADR-012; `devora_config::agent::templates` owns the folders and the
//! format, `devora_agent_space::sections` an agent's link to its template): what the user does to a template reaches
//! the agents that use it, through it or through a template that extends it.
//!
//! - **An edit** (saving) is checked first (`templates::check`) and is a change to what instructions are rendered from:
//!   the running agents that use the template, or one that extends it, render theirs again.
//! - **Removing** a template that an agent uses, that another template extends, or that a config names as its default
//!   (`agent.template`) is refused, so nothing is left naming a template that isn't there; likewise a section a
//!   template lists.
//! - **A rename** rewrites the `extends:` lines that name it, the configs that name it, and the links of every agent
//!   that uses it, across profiles for a global template, as a section's rename rewrites the templates that list it.
//!   A template is rewritten line by line, so a line Devora can't read stays as the user wrote it, and a linked one
//!   (a file the user keeps) isn't written, but reported.
use super::{Agents, ForAgent, SectionsChange};
use devora_agent_space::sections::{TemplateLink, TemplateScope};
use devora_agent_space::Space;
use devora_app::log::Level;
use devora_config::agent::{sections as inventory, templates};
use std::path::{Path, PathBuf};

/// One template of a scope's inventory, with what uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedTemplate {
    pub entry: inventory::Entry,
    /// "<profile name>/<agent>" for a global template, the agent's name for a profile's.
    pub used_by: Vec<String>,
    /// The templates that extend it, as a template names them ("global/Team").
    pub extended_by: Vec<String>,
}

fn root(profile: Option<&Path>, global_config: &Path) -> PathBuf {
    match profile {
        Some(profile) => profile.to_owned(),
        None => global_config.parent().unwrap_or(Path::new(".")).to_owned(),
    }
}

fn scope(profile: Option<&Path>) -> templates::Scope {
    match profile {
        Some(_) => templates::Scope::Profile,
        None => templates::Scope::Global,
    }
}

fn link_scope(profile: Option<&Path>) -> TemplateScope {
    match profile {
        Some(_) => TemplateScope::Profile,
        None => TemplateScope::Global,
    }
}

fn label(profile: &Path) -> String {
    profile
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn uses(link: Option<&TemplateLink>, scope: TemplateScope, name: &str) -> bool {
    link.is_some_and(|link| {
        link.scope == scope && templates::key(&link.name) == templates::key(name)
    })
}

/// The templates that may name something of the scope: its own, and every profile's for a global one.
fn naming_scopes<'a>(
    profile: Option<&'a Path>,
    global_config: &Path,
    profiles: &'a [PathBuf],
) -> Vec<(templates::Scope, PathBuf)> {
    let mut scopes = vec![(scope(profile), root(profile, global_config))];
    if profile.is_none() {
        scopes.extend(
            profiles
                .iter()
                .map(|profile| (templates::Scope::Profile, profile.clone())),
        );
    }
    scopes
}

/// A template of the scopes that can name it, that a rename couldn't rewrite: one linked to a file the user keeps, or
/// one that couldn't be read or written; it keeps the old name, so it shows the renamed thing missing.
fn unrewritten(own: templates::Scope, root: &Path, profile: Option<&Path>, name: &str) -> String {
    match own {
        templates::Scope::Global => format!("global/{name}"),
        _ if profile.is_none() => format!("{}/{name}", label(root)),
        _ => name.to_owned(),
    }
}

/// The config files whose `agent.template` may name a template of the scope, each with how a message names it: the
/// profile's, or for a global template the global file and every profile's.
fn configs(
    profile: Option<&Path>,
    global_config: &Path,
    profiles: &[PathBuf],
) -> Vec<(PathBuf, String)> {
    match profile {
        Some(profile) => vec![(profile.join("config.json"), label(profile))],
        None => std::iter::once((global_config.to_owned(), "the global settings".to_owned()))
            .chain(
                profiles
                    .iter()
                    .map(|profile| (profile.join("config.json"), label(profile))),
            )
            .collect(),
    }
}

/// Whether a config's `agent.template` value (as a profile's template names one) names `this`.
fn config_names(value: &str, this: &templates::Ref) -> bool {
    let (named, problems) = templates::parse(value, templates::Scope::Profile);
    problems.is_empty()
        && named
            .sections
            .first()
            .is_some_and(|named| same(named, this))
}

/// What a template's file names, read as `own` writes it; nothing for one that can't be read.
fn parsed(folder: &Path, name: &str, own: templates::Scope) -> templates::Template {
    let text = templates::read(folder, name).unwrap_or_default();
    templates::parse(&text, own).0
}

impl Agents {
    /// The agents that use a template of the scope, by label.
    fn template_users(
        &self,
        profile: Option<&Path>,
        profiles: &[PathBuf],
        name: &str,
    ) -> Result<Vec<String>, String> {
        let reached: Vec<&Path> = match profile {
            Some(profile) => vec![profile],
            None => profiles.iter().map(PathBuf::as_path).collect(),
        };
        let mut users = vec![];
        for reached in reached {
            for space in Space::list(reached)? {
                let link = space
                    .sections
                    .as_ref()
                    .and_then(|sections| sections.template.as_ref());
                if uses(link, link_scope(profile), name) {
                    users.push(match profile {
                        Some(_) => space.name,
                        None => format!("{}/{}", label(reached), space.name),
                    });
                }
            }
        }
        Ok(users)
    }

    /// The templates, of the scopes that can name it, that extend a template of the scope or list a section of it.
    fn naming(
        &self,
        profile: Option<&Path>,
        global_config: &Path,
        profiles: &[PathBuf],
        named: impl Fn(&templates::Template) -> bool,
    ) -> Result<Vec<String>, String> {
        let mut found = vec![];
        for (own, root) in naming_scopes(profile, global_config, profiles) {
            let folder = templates::folder(&root);
            for entry in templates::list(&folder)? {
                if named(&parsed(&folder, &entry.name, own)) {
                    found.push(unrewritten(own, &root, profile, &entry.name));
                }
            }
        }
        Ok(found)
    }

    /// Rewrites, in every template that can name it, the lines naming `from` (a template of the scope as a base, or a
    /// section of it) to name `to`, line by line, so nothing else in a template changes; the templates it couldn't
    /// rewrite (`unrewritten`), each logged.
    pub(super) fn rename_in_templates(
        &self,
        profile: Option<&Path>,
        global_config: &Path,
        profiles: &[PathBuf],
        named: templates::Named,
        from: &str,
        to: &str,
    ) -> Result<Vec<String>, String> {
        let this = templates::Ref::new(scope(profile), from);
        let mut skipped = vec![];
        for (own, root) in naming_scopes(profile, global_config, profiles) {
            let folder = templates::folder(&root);
            for entry in templates::list(&folder)? {
                let Ok(text) = templates::read(&folder, &entry.name) else {
                    continue;
                };
                let Some(text) = templates::renamed_in(&text, own, named, &this, to) else {
                    continue;
                };
                let written = match entry.kind {
                    inventory::Kind::Linked(_) => {
                        Err("it's linked to a file you keep, which Devora doesn't write".to_owned())
                    }
                    inventory::Kind::Stored => templates::save(&folder, &entry.name, &text),
                };
                if let Err(error) = written {
                    let name = unrewritten(own, &root, profile, &entry.name);
                    self.log.write(
                        Level::Warn,
                        &format!("The template {name} still names \"{from}\", renamed to \"{to}\": {error}"),
                    );
                    skipped.push(name);
                }
            }
        }
        Ok(skipped)
    }

    /// The agents a change to a template of the scope reaches: those that use it, or a template that extends it,
    /// through every extension, each by its profile and name.
    fn reached_by(
        &self,
        profile: Option<&Path>,
        global_config: &Path,
        profiles: &[PathBuf],
        name: &str,
    ) -> Result<Vec<(PathBuf, String)>, String> {
        // Each template reached, with the profile it's of (none for a global one).
        let mut reached = vec![(
            templates::Ref::new(scope(profile), name),
            profile.map(Path::to_owned),
        )];
        let mut next = 0;
        while next < reached.len() {
            let (base, owner) = reached[next].clone();
            next += 1;
            for (own, root) in naming_scopes(owner.as_deref(), global_config, profiles) {
                let folder = templates::folder(&root);
                for entry in templates::list(&folder)? {
                    let extends = parsed(&folder, &entry.name, own)
                        .base
                        .is_some_and(|named| same(&named, &base));
                    let this = templates::Ref::new(own, &entry.name);
                    let owner = (own == templates::Scope::Profile).then(|| root.clone());
                    if extends
                        && !reached
                            .iter()
                            .any(|(known, of)| same(known, &this) && *of == owner)
                    {
                        reached.push((this, owner));
                    }
                }
            }
        }
        let mut agents = vec![];
        let agent_profiles: Vec<&Path> = match profile {
            Some(profile) => vec![profile],
            None => profiles.iter().map(PathBuf::as_path).collect(),
        };
        for agent_profile in agent_profiles {
            for space in Space::list(agent_profile)? {
                let Some(link) = space
                    .sections
                    .as_ref()
                    .and_then(|sections| sections.template.as_ref())
                else {
                    continue;
                };
                let used = link.to_ref();
                if reached.iter().any(|(template, owner)| {
                    same(template, &used)
                        && owner.as_deref().is_none_or(|owner| owner == agent_profile)
                }) {
                    agents.push((agent_profile.to_owned(), space.name));
                }
            }
        }
        Ok(agents)
    }

    /// A scope's templates, each with the agents that use it and the templates that extend it.
    pub fn list_templates(
        &self,
        profile: Option<&Path>,
        global_config: &Path,
        profiles: &[PathBuf],
    ) -> Result<Vec<ListedTemplate>, String> {
        let own = scope(profile);
        templates::list(&templates::folder(&root(profile, global_config)))?
            .into_iter()
            .map(|entry| {
                let this = templates::Ref::new(own, &entry.name);
                Ok(ListedTemplate {
                    used_by: self.template_users(profile, profiles, &entry.name)?,
                    extended_by: self.naming(profile, global_config, profiles, |template| {
                        template.base.as_ref().is_some_and(|base| same(base, &this))
                    })?,
                    entry,
                })
            })
            .collect()
    }

    /// The templates that list a section of the scope, as `list_sections` shows them.
    pub fn section_templates(
        &self,
        profile: Option<&Path>,
        global_config: &Path,
        profiles: &[PathBuf],
        section: &str,
    ) -> Result<Vec<String>, String> {
        let this = templates::Ref::new(scope(profile), section);
        self.naming(profile, global_config, profiles, |template| {
            template.sections.iter().any(|listed| same(listed, &this))
        })
    }

    /// A template's file as it is, read in its scope.
    pub fn read_template(
        &self,
        profile: Option<&Path>,
        global_config: &Path,
        name: &str,
    ) -> Result<(templates::Template, Vec<String>), String> {
        let text = templates::read(&templates::folder(&root(profile, global_config)), name)?;
        Ok(templates::parse(&text, scope(profile)))
    }

    /// The sections a template is made of, through its bases.
    pub fn resolve_template(
        &self,
        profile: Option<&Path>,
        global_config: &Path,
        template: &templates::Ref,
    ) -> Result<templates::Resolved, String> {
        let global = global_config.parent().unwrap_or(Path::new("."));
        templates::resolve(templates::Scopes { global, profile }, template)
    }

    /// Saves a template, creating it when there is none by that name, once it's checked (`templates::check`).
    pub fn save_template(
        &self,
        profile: Option<&Path>,
        global_config: &Path,
        profiles: &[PathBuf],
        name: &str,
        template: &templates::Template,
    ) -> Result<(), String> {
        let own = scope(profile);
        let text = templates::write(template, own);
        let global = global_config.parent().unwrap_or(Path::new("."));
        templates::check_name(name)?;
        templates::check(templates::Scopes { global, profile }, own, name, &text)?;
        templates::save(
            &templates::folder(&root(profile, global_config)),
            name,
            &text,
        )?;
        // Only the agents it reaches render again, since each render keeps the texts it read.
        self.instructions_changed_of(&self.reached_by(profile, global_config, profiles, name)?);
        Ok(())
    }

    /// Removes a template, refused while an agent uses it or another template extends it.
    pub fn remove_template(
        &self,
        profile: Option<&Path>,
        global_config: &Path,
        profiles: &[PathBuf],
        name: &str,
    ) -> Result<(), String> {
        let used_by = self.template_users(profile, profiles, name)?;
        if !used_by.is_empty() {
            return Err(format!("\"{name}\" is used by {}.", used_by.join(", ")));
        }
        let this = templates::Ref::new(scope(profile), name);
        let defaults: Vec<String> = configs(profile, global_config, profiles)
            .into_iter()
            .filter(|(file, _)| {
                devora_config::agent::template_of(file)
                    .ok()
                    .flatten()
                    .is_some_and(|value| config_names(&value, &this))
            })
            .map(|(_, label)| label)
            .collect();
        if !defaults.is_empty() {
            return Err(format!(
                "\"{name}\" is the default template of {}.",
                defaults.join(", ")
            ));
        }
        let extended_by = self.naming(profile, global_config, profiles, |template| {
            template.base.as_ref().is_some_and(|base| same(base, &this))
        })?;
        if !extended_by.is_empty() {
            return Err(format!(
                "\"{name}\" is extended by {}.",
                extended_by.join(", ")
            ));
        }
        templates::remove(&templates::folder(&root(profile, global_config)), name)
    }

    /// Renames a template, the `extends:` lines that name it, and the links of the agents that use it; the agents the
    /// change couldn't reach, which then show it missing and keep their text.
    pub async fn rename_template(
        &self,
        profile: Option<&Path>,
        global_config: &Path,
        profiles: &[PathBuf],
        from: &str,
        to: &str,
    ) -> Result<Vec<String>, String> {
        let folder = templates::folder(&root(profile, global_config));
        templates::check_name(to)?;
        let entry = templates::list(&folder)?
            .into_iter()
            .find(|entry| templates::key(&entry.name) == templates::key(from))
            .ok_or_else(|| format!("There's no template named \"{from}\"."))?;
        let from = entry.name;
        // A stored template is copied to its new name first and removed last, so a stop in between leaves both, and
        // every template, config and agent names one that is there; a linked one, or a change of case only, can't be.
        let copied =
            entry.kind == inventory::Kind::Stored && templates::key(&from) != templates::key(to);
        if copied {
            if templates::find(&folder, to)?.is_some() {
                return Err(format!("There's already a template named \"{to}\"."));
            }
            templates::save(&folder, to, &templates::read(&folder, &from)?)?;
        } else {
            templates::rename(&folder, &from, to)?;
        }
        let mut unreached = self.rename_in_templates(
            profile,
            global_config,
            profiles,
            templates::Named::Base,
            &from,
            to,
        )?;
        let this = templates::Ref::new(scope(profile), &from);
        let renamed = templates::Ref::new(scope(profile), to);
        for (file, label) in configs(profile, global_config, profiles) {
            let rewritten = devora_config::agent::rename_template(&file, |value| {
                config_names(value, &this).then(|| renamed.written(templates::Scope::Profile))
            });
            if let Err(error) = rewritten {
                self.log.write(
                    Level::Warn,
                    &format!("The default template of {label} still names \"{from}\", renamed to \"{to}\": {error}"),
                );
                unreached.push(format!("the default of {label}"));
            }
        }
        let reached: Vec<&Path> = match profile {
            Some(profile) => vec![profile],
            None => profiles.iter().map(PathBuf::as_path).collect(),
        };
        for reached in reached {
            for space in Space::list(reached)? {
                let link = space
                    .sections
                    .as_ref()
                    .and_then(|sections| sections.template.as_ref());
                if !uses(link, link_scope(profile), &from) {
                    continue;
                }
                let change = SectionsChange::SetTemplate {
                    template: TemplateLink {
                        scope: link_scope(profile),
                        name: to.to_owned(),
                    },
                    global_config: global_config.to_owned(),
                };
                if let Err(error) = self
                    .deliver(reached, &space.name, ForAgent::Sections(change))
                    .await
                {
                    self.log.write(
                        Level::Warn,
                        &format!("{}: its template \"{from}\" couldn't follow the rename to \"{to}\": {error}", space.name),
                    );
                    unreached.push(space.name);
                }
            }
        }
        if copied {
            templates::remove(&folder, &from)?;
        }
        self.instructions_changed(profile);
        Ok(unreached)
    }

    /// Sets the template an agent uses.
    pub async fn set_agent_template(
        &self,
        profile: &Path,
        global_config: &Path,
        name: &str,
        template: TemplateLink,
    ) -> Result<(), String> {
        self.deliver(
            profile,
            name,
            ForAgent::Sections(SectionsChange::SetTemplate {
                template,
                global_config: global_config.to_owned(),
            }),
        )
        .await
    }
}

fn same(a: &templates::Ref, b: &templates::Ref) -> bool {
    a.scope == b.scope && templates::key(&a.name) == templates::key(&b.name)
}

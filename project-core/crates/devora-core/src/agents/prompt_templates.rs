//! The registry's side of the prompt templates (ADR-012; `devora_config::agent::templates` owns the folders and the
//! format, `devora_agent_space::sections` an agent's link to its template): what the user does to a template reaches
//! the agents that use it, through it or through a template that extends it.
//!
//! - **An edit** (saving) is checked first (`templates::check`) and is a change to what instructions are rendered from:
//!   the running agents of the scope render theirs again (`instructions_changed`).
//! - **Removing** a template that an agent uses, or that another template extends, is refused, so nothing is left
//!   naming a template that isn't there; likewise a section a template lists.
//! - **A rename** rewrites the `extends:` lines that name it and the links of every agent that uses it, across profiles
//!   for a global template, as a section's rename does.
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
                    found.push(match own {
                        templates::Scope::Global => format!("global/{}", entry.name),
                        _ if profile.is_none() => format!("{}/{}", label(&root), entry.name),
                        _ => entry.name,
                    });
                }
            }
        }
        Ok(found)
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
        self.instructions_changed(profile);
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
        let from = templates::find(&folder, from)?
            .ok_or_else(|| format!("There's no template named \"{from}\"."))?;
        templates::rename(&folder, &from, to)?;
        let this = templates::Ref::new(scope(profile), &from);
        for (own, root) in naming_scopes(profile, global_config, profiles) {
            let folder = templates::folder(&root);
            for entry in templates::list(&folder)? {
                let mut template = parsed(&folder, &entry.name, own);
                if let Some(base) = template.base.as_mut().filter(|base| same(base, &this)) {
                    base.name = to.to_owned();
                    templates::save(&folder, &entry.name, &templates::write(&template, own))?;
                }
            }
        }
        let mut unreached = vec![];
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
        self.instructions_changed(profile);
        Ok(unreached)
    }

    /// Sets the template an agent uses.
    pub async fn set_agent_template(
        &self,
        profile: &Path,
        name: &str,
        template: TemplateLink,
    ) -> Result<(), String> {
        self.deliver(
            profile,
            name,
            ForAgent::Sections(SectionsChange::SetTemplate { template }),
        )
        .await
    }
}

fn same(a: &templates::Ref, b: &templates::Ref) -> bool {
    a.scope == b.scope && templates::key(&a.name) == templates::key(&b.name)
}

//! Template v2's migration (ADR-012): every agent comes to use a template that lists what its instructions were made
//! of, so that none of their texts changes, and the config's `agent.template-file` becomes `agent.template`.
//!
//! - **The profile's template**, what an agent with nothing of its own uses: the built-in one, or, for a profile with a
//!   template file, a template of its own listing that file, linked as a section in the scope that set it (so the
//!   user's edits to the file still reach the agents). A file that says where the agents' own sections go
//!   (`{{custom.sections}}`) can't be linked when an agent has some, since they go in the middle: it's copied instead,
//!   cut there into two stored sections.
//! - **An agent with sections of its own** uses a template that extends the profile's with them, after it, as they
//!   were; agents with the same sections in the same order share one. Where they can't come after it (the cut file),
//!   the template is a copy, with them in the middle.
//! - **An intro entry** sat inside the built-in template's text, after its greeting, so an agent with one uses a copy
//!   of the built-in template with the entry after "Introduction". A template file says itself where its intro goes,
//!   which a template can't, so there the entry's text becomes the agent's own intro instead.
//! - **The order a crash can't break**, as for the sections' migration: the sections and templates are written first
//!   (one with the same name and content is reused), then each agent's form, which then has a template and is never
//!   migrated again, and a config's template file is replaced only once every agent that could use it is migrated.
use super::{Agents, ForAgent, SectionLink, SectionScope, SectionsChange};
use devora_agent_space::sections::{keep_as_entry, TemplateLink, TemplateScope, VERSION};
use devora_agent_space::Space;
use devora_app::log::Level;
use devora_config::agent::{sections as inventory, templates, Scope as ConfigScope};
use std::path::{Path, PathBuf};

const CUSTOM_SECTIONS: &str = "{{custom.sections}}";
const INTRODUCTION: &str = "Introduction";

/// What a profile's agents use when they have nothing of their own.
enum Base {
    /// A template that agents' own sections can extend.
    Template(TemplateLink),
    /// A template file cut where the agents' own sections go: the two sections it became, and the template of both.
    Cut {
        start: SectionLink,
        end: SectionLink,
        template: TemplateLink,
    },
}

impl Base {
    fn template(&self) -> &TemplateLink {
        match self {
            Base::Template(template) | Base::Cut { template, .. } => template,
        }
    }
}

fn section_ref(link: &SectionLink) -> templates::Ref {
    let scope = match link.scope {
        SectionScope::Global => templates::Scope::Global,
        SectionScope::Profile => templates::Scope::Profile,
    };
    templates::Ref::new(scope, &link.name)
}

fn link_of(scope: ConfigScope, name: String) -> (SectionScope, TemplateLink) {
    match scope {
        ConfigScope::Global => (
            SectionScope::Global,
            TemplateLink {
                scope: TemplateScope::Global,
                name,
            },
        ),
        ConfigScope::Profile => (
            SectionScope::Profile,
            TemplateLink {
                scope: TemplateScope::Profile,
                name,
            },
        ),
    }
}

/// How the config names a template, from a profile (`agent.template`).
pub fn written(template: &TemplateLink) -> String {
    let scope = match template.scope {
        TemplateScope::BuiltIn => "built-in",
        TemplateScope::Global => "global",
        TemplateScope::Profile => "profile",
    };
    format!("{scope}/{}", template.name)
}

/// Stores `text` as a template named `name`, or `name (2)` and so on when that name has other text: the name it has.
/// One already there with the same text is reused, so the migration run again adds nothing, and agents with the same
/// sections share one.
fn keep_template(folder: &Path, name: &str, text: &str) -> Result<String, String> {
    for entry in templates::list(folder)? {
        if templates::read(folder, &entry.name).as_deref() == Ok(text) {
            return Ok(entry.name);
        }
    }
    for n in 1.. {
        let candidate = if n == 1 {
            name.to_owned()
        } else {
            format!("{name} ({n})")
        };
        if templates::find(folder, &candidate)?.is_none() {
            templates::save(folder, &candidate, text)?;
            return Ok(candidate);
        }
    }
    unreachable!("an unbounded search ends with a free name")
}

/// Links `file` as a section named after it in `folder`, or reuses a link there to it already: the section's name.
fn link_file(folder: &Path, file: &Path) -> Result<String, String> {
    let stem = file
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Template")
        .replace([':', '/'], " ");
    let target = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    for entry in inventory::list(folder)? {
        if let inventory::Kind::Linked(linked) = &entry.kind {
            if std::fs::canonicalize(linked).unwrap_or_else(|_| linked.clone()) == target {
                return Ok(entry.name);
            }
        }
    }
    for n in 1.. {
        let candidate = if n == 1 {
            stem.clone()
        } else {
            format!("{stem} ({n})")
        };
        if inventory::find(folder, &candidate)?.is_none() {
            inventory::link(folder, &candidate, &target)?;
            return Ok(candidate);
        }
    }
    unreachable!("an unbounded search ends with a free name")
}

impl Agents {
    /// The migration to templates (the module's rules), for every profile, after the sections' migration and before
    /// any agent launches.
    pub async fn migrate_templates(
        &self,
        global_config: &Path,
        profiles: &[PathBuf],
    ) -> Result<(), String> {
        let mut global_done = true;
        let mut global_template = None;
        for profile in profiles {
            match self.migrate_profile_templates(global_config, profile).await {
                Ok(used) => global_template = global_template.or(used),
                Err(error) => {
                    self.log.write(
                        Level::Warn,
                        &format!(
                            "{}: its agents couldn't all move to templates yet: {error}",
                            profile.display()
                        ),
                    );
                    global_done = false;
                }
            }
        }
        if global_done {
            let config = devora_config::agent::read_global(global_config)?;
            if let Some(file) = config.template_file {
                // The template a profile made of the global file, or, when no profile used it, one made now, so the
                // global setting isn't lost.
                let template = match global_template {
                    Some(template) => template,
                    None => self
                        .file_template(global_config, None, ConfigScope::Global, &file, false)?
                        .template()
                        .clone(),
                };
                devora_config::agent::replace_template_file(global_config, &written(&template))?;
            }
        }
        Ok(())
    }

    /// The template a template file becomes (`Base`), in the scope that set it; `cut` when agents' own sections go
    /// in the middle of it.
    fn file_template(
        &self,
        global_config: &Path,
        profile: Option<&Path>,
        set_by: ConfigScope,
        file: &Path,
        cut: bool,
    ) -> Result<Base, String> {
        let (section_scope, _) = link_of(set_by, String::new());
        let folder = match section_scope {
            SectionScope::Global => inventory::global_folder(global_config),
            SectionScope::Profile => {
                inventory::folder(profile.ok_or("a profile's template file needs its profile")?)
            }
        };
        let stem = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("Template")
            .replace([':', '/'], " ");
        let templates_root = match section_scope {
            SectionScope::Global => global_config.parent().unwrap_or(Path::new(".")).to_owned(),
            SectionScope::Profile => profile.expect("checked above").to_owned(),
        };
        let templates_folder = templates::folder(&templates_root);
        if cut {
            let text = inventory::read_file(file)?;
            let (start, end) = text
                .split_once(CUSTOM_SECTIONS)
                .expect("cut only a file that says where they go");
            let start_name = keep_as_entry(&folder, &format!("{stem} (start)"), start)?;
            let end_name = keep_as_entry(&folder, &format!("{stem} (end)"), end)?;
            let start = SectionLink {
                scope: section_scope,
                name: start_name,
            };
            let end = SectionLink {
                scope: section_scope,
                name: end_name,
            };
            let own = match section_scope {
                SectionScope::Global => templates::Scope::Global,
                SectionScope::Profile => templates::Scope::Profile,
            };
            let text = templates::write(
                &templates::Template {
                    base: None,
                    sections: vec![section_ref(&start), section_ref(&end)],
                },
                own,
            );
            let name = keep_template(&templates_folder, &stem, &text)?;
            let (_, template) = link_of(set_by, name);
            self.log.write(
                Level::Info,
                &format!(
                    "{} was copied into the sections \"{}\" and \"{}\", since agents' own sections go in the middle of it; Devora no longer reads the file.",
                    file.display(),
                    start.name,
                    end.name
                ),
            );
            return Ok(Base::Cut {
                start,
                end,
                template,
            });
        }
        let name = link_file(&folder, file)?;
        let name = keep_template(&templates_folder, &name, &format!("{name}\n"))?;
        let (_, template) = link_of(set_by, name);
        Ok(Base::Template(template))
    }

    /// Moves one profile's agents to templates; the template the global config's template file became, when the
    /// profile used it.
    async fn migrate_profile_templates(
        &self,
        global_config: &Path,
        profile: &Path,
    ) -> Result<Option<TemplateLink>, String> {
        let config = devora_config::agent::read(global_config, profile)?;
        let spaces: Vec<_> = Space::list(profile)?
            .into_iter()
            .filter_map(|space| {
                let sections = space.sections?;
                (sections.version >= VERSION && sections.template.is_none())
                    .then_some((space.name, sections))
            })
            .collect();
        let file = config.template_file.clone().zip(config.template_file_scope);
        let base = match &file {
            None => Base::Template(TemplateLink::default_builtin()),
            Some((file, set_by)) => {
                let says_where = inventory::read_file(file)?.contains(CUSTOM_SECTIONS);
                let cut =
                    says_where && spaces.iter().any(|(_, sections)| !sections.list.is_empty());
                self.file_template(global_config, Some(profile), *set_by, file, cut)?
            }
        };
        let profile_templates = templates::folder(profile);
        let mut failed = vec![];
        for (name, sections) in &spaces {
            let picks: Vec<templates::Ref> = sections.list.iter().map(section_ref).collect();
            let mut intro_text = None;
            let mut intro = sections.intro.as_ref().map(section_ref);
            if intro.is_some() && file.is_some() {
                // A template file places its intro itself: the entry's text becomes the agent's own.
                let link = sections.intro.as_ref().expect("checked");
                let folder = link.scope.folder(profile, global_config);
                intro_text = Some(inventory::read(&folder, &link.name).unwrap_or_default());
                intro = None;
            }
            let template = match (&base, intro, picks.is_empty()) {
                (base, None, true) => base.template().clone(),
                (Base::Template(base), None, false) => {
                    let text = templates::write(
                        &templates::Template {
                            base: Some(base.to_ref()),
                            sections: picks,
                        },
                        templates::Scope::Profile,
                    );
                    let kept =
                        keep_template(&profile_templates, &format!("{name}'s template"), &text)?;
                    TemplateLink {
                        scope: TemplateScope::Profile,
                        name: kept,
                    }
                }
                (Base::Cut { start, end, .. }, None, false) => {
                    let mut listed = vec![section_ref(start)];
                    listed.extend(picks);
                    listed.push(section_ref(end));
                    let text = templates::write(
                        &templates::Template {
                            base: None,
                            sections: listed,
                        },
                        templates::Scope::Profile,
                    );
                    let kept =
                        keep_template(&profile_templates, &format!("{name}'s template"), &text)?;
                    TemplateLink {
                        scope: TemplateScope::Profile,
                        name: kept,
                    }
                }
                (_, Some(intro), _) => {
                    // Only with the built-in template (see above): a copy of it, with the entry after its greeting.
                    let (built_in, _) = templates::parse(
                        templates::builtin(templates::DEFAULT)
                            .ok_or("no default built-in template")?,
                        templates::Scope::BuiltIn,
                    );
                    let mut listed = vec![];
                    for section in built_in.sections {
                        let greeting =
                            templates::key(&section.name) == templates::key(INTRODUCTION);
                        listed.push(section);
                        if greeting {
                            listed.push(intro.clone());
                        }
                    }
                    listed.extend(picks);
                    let text = templates::write(
                        &templates::Template {
                            base: None,
                            sections: listed,
                        },
                        templates::Scope::Profile,
                    );
                    let kept =
                        keep_template(&profile_templates, &format!("{name}'s template"), &text)?;
                    TemplateLink {
                        scope: TemplateScope::Profile,
                        name: kept,
                    }
                }
            };
            let change = SectionsChange::UseTemplate {
                template,
                intro: intro_text,
            };
            if let Err(error) = self
                .deliver(profile, name, ForAgent::Sections(change))
                .await
            {
                failed.push(format!("{name}: {error}"));
            }
        }
        if !failed.is_empty() {
            return Err(failed.join("; "));
        }
        match file {
            Some((_, ConfigScope::Profile)) => {
                devora_config::agent::replace_template_file(
                    &profile.join("config.json"),
                    &written(base.template()),
                )?;
                Ok(None)
            }
            Some((_, ConfigScope::Global)) => Ok(Some(base.template().clone())),
            None => Ok(None),
        }
    }
}

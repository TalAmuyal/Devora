//! Template v2's migration (ADR-012): every agent comes to use a template that lists what its instructions were made
//! of, so that none of their texts changes, and the config's `agent.template-file` becomes `agent.template`.
//!
//! - **The profile's template**, what an agent with nothing of its own uses: the built-in one, or, for a profile with a
//!   template file, a template of its own listing that file, linked as a section in the scope that set it (so the
//!   user's edits to the file still reach the agents). A file that says where the agents' own sections go
//!   (`{{custom.sections}}`) can't be linked when an agent has some, since they go in the middle: it's copied instead,
//!   cut there into two stored sections, and the user is told the file is no longer read, once the config stops
//!   naming it (until then an agent left on it still reads it).
//! - **An agent with sections of its own** uses a template that extends the profile's with them, after it, as they
//!   were; agents with the same sections in the same order share one, named by what it adds ("Devora + Review").
//!   Where they can't come after it (the cut file), the template is a copy, with them in the middle.
//! - **An intro entry** sat inside the built-in template's text, after its greeting, so an agent with one uses a copy
//!   of the built-in template with the entry after "Introduction" (and an older intro of its own, which the entry
//!   overrode, goes). A template file says itself where its intro goes, which a template can't, so there the entry's
//!   text becomes the agent's own intro instead, and the user is told the link ended.
//! - **Checked, not assumed:** an agent moves only when its instructions with the template are the very text they are
//!   now (`Space::template_preview`); one that would differ stays as it is, on the first version's rendering, and the
//!   user is told, once (`Telling`). So does an agent that can't be reached, or whose sections aren't migrated yet,
//!   which the log alone shows, since the next start moves it.
//! - **The order a crash can't break**, as for the sections' migration: the sections and templates are written first
//!   (one with the same name and content is reused), then each agent's form, which then has a template and is never
//!   migrated again, and a config's template file is replaced only once every agent that could use it has moved.
use super::{Agents, ForAgent, SectionLink, SectionScope, SectionsChange, UserMessages};
use devora_agent_space::sections::{keep_as_entry, TemplateLink, TemplateScope, VERSION};
use devora_agent_space::Space;
use devora_app::log::Level;
use devora_config::agent::{sections as inventory, templates, Scope as ConfigScope};
use std::path::{Path, PathBuf};

const CUSTOM_SECTIONS: &str = "{{custom.sections}}";
const INTRODUCTION: &str = "Introduction";

/// What a profile's agents use when they have nothing of their own.
#[derive(Clone)]
enum Base {
    /// A template that agents' own sections can extend.
    Template(TemplateLink),
    /// A template file cut where the agents' own sections go: the two sections it became, and the template of both.
    Cut {
        start: SectionLink,
        end: SectionLink,
        template: TemplateLink,
        file: PathBuf,
    },
}

impl Base {
    fn template(&self) -> &TemplateLink {
        match self {
            Base::Template(template) | Base::Cut { template, .. } => template,
        }
    }
}

/// Where the migration tells the user what they should know of (a link that ended, a file no longer read, an agent
/// left as it was): an FYI from Devora in their inbox, each once. An agent's is recorded in its space
/// (`Agents::tell_of`); a file's is told as its config stops naming it, so the config is its record.
struct Telling<'a> {
    messages: &'a dyn UserMessages,
    /// The profile a notice of the global config goes to, since every message is a profile's.
    first_profile: Option<&'a Path>,
}

impl Telling<'_> {
    fn tell(&self, agents: &Agents, profile: Option<&Path>, subject: &str, body: &str) {
        let Some(profile) = profile.or(self.first_profile) else {
            agents.log.write(Level::Warn, body);
            return;
        };
        if let Err(error) = self.messages.post_from_devora(profile, subject, body) {
            agents.log.write(
                Level::Warn,
                &format!("{body} (couldn't tell the user: {error})"),
            );
        }
    }

    /// Tells that a template file is no longer read, as its config stops naming it.
    fn cut(&self, agents: &Agents, profile: Option<&Path>, base: &Base) {
        let Base::Cut {
            start, end, file, ..
        } = base
        else {
            return;
        };
        self.tell(
            agents,
            profile,
            &format!("Your template file {} is no longer read", stem(file)),
            &format!(
                "Your agent template {} became the prompt sections \"{}\" and \"{}\", since agents' own sections go in the middle of it. Devora no longer reads the file: edit the sections instead.",
                file.display(),
                start.name,
                end.name
            ),
        );
    }
}

fn section_ref(link: &SectionLink) -> templates::Ref {
    let scope = match link.scope {
        SectionScope::Global => templates::Scope::Global,
        SectionScope::Profile => templates::Scope::Profile,
    };
    templates::Ref::new(scope, &link.name)
}

fn section_scope(set_by: ConfigScope) -> SectionScope {
    match set_by {
        ConfigScope::Global => SectionScope::Global,
        ConfigScope::Profile => SectionScope::Profile,
    }
}

fn template_link(set_by: ConfigScope, name: String) -> TemplateLink {
    let scope = match set_by {
        ConfigScope::Global => TemplateScope::Global,
        ConfigScope::Profile => TemplateScope::Profile,
    };
    TemplateLink { scope, name }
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

/// What a template file's section and template are named after: its name, less what a name can't hold.
fn stem(file: &Path) -> String {
    file.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Template")
        .replace([':', '/'], " ")
}

/// `name`, or `name (2)` and so on: the first that `taken` says is free.
fn free_name(name: &str, taken: impl Fn(&str) -> Result<bool, String>) -> Result<String, String> {
    for n in 1.. {
        let candidate = if n == 1 {
            name.to_owned()
        } else {
            format!("{name} ({n})")
        };
        if !taken(&candidate)? {
            return Ok(candidate);
        }
    }
    unreachable!("an unbounded search ends with a free name")
}

/// Stores `text` as a template named `name` (or `name (2)`…): the name it has. One already there with the same text is
/// reused, so the migration run again adds nothing, and agents with the same sections share one.
fn keep_template(folder: &Path, name: &str, text: &str) -> Result<String, String> {
    keep_new_template(folder, name, text).map(|(name, _)| name)
}

/// As `keep_template`, and whether it was written now rather than reused.
fn keep_new_template(folder: &Path, name: &str, text: &str) -> Result<(String, bool), String> {
    for entry in templates::list(folder)? {
        if templates::read(folder, &entry.name).as_deref() == Ok(text) {
            return Ok((entry.name, false));
        }
    }
    let name = free_name(name, |candidate| {
        Ok(templates::find(folder, candidate)?.is_some())
    })?;
    templates::save(folder, &name, text)?;
    Ok((name, true))
}

/// Links `file` as a section named after it in `folder`, or reuses a link there to it already: the section's name.
fn link_file(folder: &Path, file: &Path) -> Result<String, String> {
    let target = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    for entry in inventory::list(folder)? {
        if let inventory::Kind::Linked(linked) = &entry.kind {
            if std::fs::canonicalize(linked).unwrap_or_else(|_| linked.clone()) == target {
                return Ok(entry.name);
            }
        }
    }
    let name = free_name(&stem(file), |candidate| {
        Ok(inventory::find(folder, candidate)?.is_some())
    })?;
    inventory::link(folder, &name, &target)?;
    Ok(name)
}

/// A template's name from what it's made of: its base's name, then each section it adds ("Devora + Review"), cut to
/// what a name can hold.
fn named_by_parts(base: &str, added: &[templates::Ref]) -> String {
    let mut name = base.to_owned();
    for section in added {
        name.push_str(" + ");
        name.push_str(&section.name);
    }
    if name.chars().count() > inventory::NAME_LIMIT - 5 {
        name = name
            .chars()
            .take(inventory::NAME_LIMIT - 6)
            .collect::<String>()
            .trim_end()
            .to_owned()
            + "…";
    }
    name
}

impl Agents {
    /// The migration to templates (the module's rules), for every profile, after the sections' migration and before
    /// any agent launches.
    pub async fn migrate_templates(
        &self,
        global_config: &Path,
        profiles: &[PathBuf],
        messages: &dyn UserMessages,
    ) -> Result<(), String> {
        let telling = Telling {
            messages,
            first_profile: profiles.first().map(PathBuf::as_path),
        };
        let migration = &telling;
        let mut global_done = true;
        // What each profile made of the global config's template file: linked, or cut where its agents' sections go.
        let mut global_bases = vec![];
        for profile in profiles {
            match self
                .migrate_profile_templates(global_config, profile, migration)
                .await
            {
                Ok(used) => global_bases.extend(used.map(|base| (profile.clone(), base))),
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
                // The config names one template for every profile: a linked one when a profile made one (the file is
                // still read), else a cut one, else, when no profile used it, one made now, so the global setting
                // isn't lost. Each profile that cut it is told, in its own inbox.
                for (profile, base) in &global_bases {
                    migration.cut(self, Some(profile), base);
                }
                let named = global_bases
                    .iter()
                    .map(|(_, base)| base)
                    .find(|base| matches!(base, Base::Template(_)))
                    .or_else(|| global_bases.first().map(|(_, base)| base))
                    .cloned();
                let base = match named {
                    Some(base) => base,
                    None => {
                        self.file_template(global_config, None, ConfigScope::Global, &file, false)?
                    }
                };
                devora_config::agent::replace_template_file(
                    global_config,
                    &written(base.template()),
                )?;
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
        let scope = section_scope(set_by);
        let root = match scope {
            SectionScope::Global => global_config.parent().unwrap_or(Path::new(".")).to_owned(),
            SectionScope::Profile => profile
                .ok_or("a profile's template file needs its profile")?
                .to_owned(),
        };
        let folder = inventory::folder(&root);
        let templates_folder = templates::folder(&root);
        let own = match scope {
            SectionScope::Global => templates::Scope::Global,
            SectionScope::Profile => templates::Scope::Profile,
        };
        if cut {
            let text = inventory::read_file(file)?;
            let (start, end) = text
                .split_once(CUSTOM_SECTIONS)
                .ok_or("only a file that says where the agents' sections go is cut")?;
            let start = SectionLink {
                scope,
                name: keep_as_entry(&folder, &format!("{} (start)", stem(file)), start)?,
            };
            let end = SectionLink {
                scope,
                name: keep_as_entry(&folder, &format!("{} (end)", stem(file)), end)?,
            };
            let text = templates::write(
                &templates::Template {
                    base: None,
                    sections: vec![section_ref(&start), section_ref(&end)],
                },
                own,
            );
            let template = template_link(
                set_by,
                keep_template(&templates_folder, &stem(file), &text)?,
            );
            return Ok(Base::Cut {
                start,
                end,
                template,
                file: file.to_owned(),
            });
        }
        let name = link_file(&folder, file)?;
        let name = keep_template(&templates_folder, &name, &format!("{name}\n"))?;
        Ok(Base::Template(template_link(set_by, name)))
    }

    /// Moves one profile's agents to templates; the template the global config's template file became, when the
    /// profile used it. An error when an agent hasn't moved, so that the template file it may use stays.
    async fn migrate_profile_templates(
        &self,
        global_config: &Path,
        profile: &Path,
        migration: &Telling<'_>,
    ) -> Result<Option<Base>, String> {
        let config = devora_config::agent::read(global_config, profile)?;
        let mut not_moved = vec![];
        let mut spaces = vec![];
        for space in Space::list(profile)? {
            match space.sections {
                Some(sections) if sections.template.is_some() => {}
                Some(sections) if sections.version >= VERSION => {
                    spaces.push((space.name, sections))
                }
                // Its sections aren't migrated yet (or its space can't be read): it may still use the template file.
                _ => not_moved.push(format!(
                    "{}: its prompt sections aren't migrated yet",
                    space.name
                )),
            }
        }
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
        let moving = Moving {
            global_config,
            profile,
            templates: templates::folder(profile),
            base: &base,
            has_file: file.is_some(),
        };
        for (name, sections) in &spaces {
            if let Err(error) = self.move_agent(&moving, name, sections, migration).await {
                not_moved.push(format!("{name}: {error}"));
            }
        }
        if !not_moved.is_empty() {
            return Err(not_moved.join("; "));
        }
        match file {
            Some((_, ConfigScope::Profile)) => {
                migration.cut(self, Some(profile), &base);
                devora_config::agent::replace_template_file(
                    &profile.join("config.json"),
                    &written(base.template()),
                )?;
                Ok(None)
            }
            Some((_, ConfigScope::Global)) => Ok(Some(base)),
            None => Ok(None),
        }
    }

    /// Moves one agent to the template its links make (the module's rules), once its text with it is checked to be
    /// the text it has.
    async fn move_agent(
        &self,
        moving: &Moving<'_>,
        name: &str,
        sections: &devora_agent_space::sections::Sections,
        migration: &Telling<'_>,
    ) -> Result<(), String> {
        let picks: Vec<templates::Ref> = sections.list.iter().map(section_ref).collect();
        let mut intro_text = None;
        let mut intro = sections.intro.as_ref().map(section_ref);
        if let (Some(link), true) = (&sections.intro, moving.has_file) {
            // A template file places its intro itself: the entry's text becomes the agent's own. One that can't be read
            // now is tried again at the next start, rather than lost.
            let folder = link.scope.folder(moving.profile, moving.global_config);
            intro_text = Some(inventory::read(&folder, &link.name)?);
            intro = None;
        } else if intro.is_some() {
            // The entry overrode an intro of the agent's own, which mustn't show beside it now.
            intro_text = Some(String::new());
        }
        let (template, new) = match (moving.base, intro, picks.is_empty()) {
            (base, None, true) => (base.template().clone(), false),
            (Base::Template(base), None, false) => {
                let named = named_by_parts(&base.name, &picks);
                let template = templates::Template {
                    base: Some(base.to_ref()),
                    sections: picks,
                };
                moving.keep(&template, &named)?
            }
            (
                Base::Cut {
                    start,
                    end,
                    template,
                    ..
                },
                None,
                false,
            ) => {
                let named = named_by_parts(&template.name, &picks);
                let mut listed = vec![section_ref(start)];
                listed.extend(picks);
                listed.push(section_ref(end));
                let template = templates::Template {
                    base: None,
                    sections: listed,
                };
                moving.keep(&template, &named)?
            }
            (_, Some(intro), _) => {
                // Only with the built-in template (see above): a copy of it, with the entry after its greeting.
                let (built_in, _) = templates::parse(
                    templates::builtin(templates::DEFAULT).ok_or("no default built-in template")?,
                    templates::Scope::BuiltIn,
                );
                let mut added = vec![intro.clone()];
                added.extend(picks.iter().cloned());
                let named = named_by_parts(templates::DEFAULT, &added);
                let mut listed = vec![];
                for section in built_in.sections {
                    let greeting = templates::key(&section.name) == templates::key(INTRODUCTION);
                    listed.push(section);
                    if greeting {
                        listed.push(intro.clone());
                    }
                }
                listed.extend(picks);
                let template = templates::Template {
                    base: None,
                    sections: listed,
                };
                moving.keep(&template, &named)?
            }
        };
        let ended_link = sections
            .intro
            .as_ref()
            .filter(|_| moving.has_file)
            .map(|link| link.name.clone());
        let change = SectionsChange::UseTemplate {
            template: template.clone(),
            intro: intro_text,
            global_config: moving.global_config.to_owned(),
        };
        let preview = Space::template_preview(moving.profile, moving.global_config, name, &change);
        let same = matches!(&preview, Ok((before, after)) if before == after);
        if new && !same {
            // A template written for it alone would be left with nothing using it.
            templates::remove(&moving.templates, &template.name)?;
        }
        preview?;
        if !same {
            let body = format!("{name} keeps its instructions as they are: with a template they would change, so it doesn't use one yet. Devora tries again at each start.");
            self.tell_of(
                moving,
                migration,
                name,
                &format!("{name} doesn't use a template yet"),
                body,
            )
            .await?;
            return Err("its instructions would change".into());
        }
        if let Some(section) = ended_link {
            let body = format!("{name}'s intro was the prompt section \"{section}\". With your template file it's now {name}'s own intro, so a later edit to the section won't reach it.");
            self.tell_of(
                moving,
                migration,
                name,
                &format!("{name}'s intro is now its own"),
                body,
            )
            .await?;
        }
        self.deliver(moving.profile, name, ForAgent::Sections(change))
            .await?;
        Ok(())
    }
}

impl Agents {
    /// Tells the user `body` of the agent `name` unless its space records it as told: recorded first, which also
    /// shows the agent can be reached, so an agent that can't be isn't told again at every start; a stop between the
    /// record and the post, two local writes, is the one way it goes untold.
    async fn tell_of(
        &self,
        moving: &Moving<'_>,
        migration: &Telling<'_>,
        name: &str,
        subject: &str,
        body: String,
    ) -> Result<(), String> {
        if Space::template_notice(moving.profile, name)?.as_deref() == Some(body.as_str()) {
            return Ok(());
        }
        let told = SectionsChange::Told {
            notice: body.clone(),
        };
        self.deliver(moving.profile, name, ForAgent::Sections(told))
            .await?;
        migration.tell(self, Some(moving.profile), subject, &body);
        Ok(())
    }
}

/// What every agent of a profile moves with.
struct Moving<'a> {
    global_config: &'a Path,
    profile: &'a Path,
    /// The profile's templates folder, where an agent's own template goes.
    templates: PathBuf,
    base: &'a Base,
    has_file: bool,
}

impl Moving<'_> {
    /// The agent's own template, kept (`keep_new_template`), and whether it was written for it now.
    fn keep(
        &self,
        template: &templates::Template,
        name: &str,
    ) -> Result<(TemplateLink, bool), String> {
        let text = templates::write(template, templates::Scope::Profile);
        let (name, new) = keep_new_template(&self.templates, name, &text)?;
        Ok((
            TemplateLink {
                scope: TemplateScope::Profile,
                name,
            },
            new,
        ))
    }
}

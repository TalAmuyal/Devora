//! An agent's prompt sections (ADR-012): its intro and the ordered sections after Devora's part, as links to entries of
//! its profile's or the global inventory (`devora_config::agent::sections`), which fill the template's `intro` and
//! `custom.sections`.
//!
//! - **Links, not copies:** the form keeps each entry's scope and name, so an edit to an entry reaches the agent as any
//!   other change to what its instructions are rendered from (`crate::refresh`). An intro written for this agent alone
//!   is its own `intro` input instead, and no entry.
//! - **The last text is kept:** each render stores the text every linked entry rendered to (`section_texts`), and an
//!   entry that can't be read (deleted, its file missing, too large, not text) renders as that text, with a problem the
//!   user is told of. One never read renders as nothing.
//! - **Version:** a form from before the inventory (version 0) still takes its intro and custom sections from the
//!   profile's config, until the migration links them; every form created or migrated since has `VERSION`, so the
//!   migration never touches it again.
use crate::db::Db;
use crate::CreationForm;
use devora_config::agent::sections as inventory;
use devora_config::agent::templates;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const VERSION: u32 = 1;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sections {
    /// 0 for a form from before the inventory, `VERSION` since.
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub intro: Option<Link>,
    #[serde(default)]
    pub list: Vec<Link>,
    /// The template the agent's instructions are made of (Template v2): when there is one, it alone says what the
    /// sections are, and `intro` and `list` are empty; none for a form from before templates, not migrated yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<TemplateLink>,
}

/// The template an agent uses, by scope and name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateLink {
    pub scope: TemplateScope,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TemplateScope {
    BuiltIn,
    Global,
    Profile,
}

impl TemplateLink {
    /// The built-in template a profile uses when it has none of its own.
    pub fn default_builtin() -> Self {
        TemplateLink {
            scope: TemplateScope::BuiltIn,
            name: templates::DEFAULT.into(),
        }
    }

    /// The template as `devora_config::agent::templates` names one.
    pub fn to_ref(&self) -> templates::Ref {
        let scope = match self.scope {
            TemplateScope::BuiltIn => templates::Scope::BuiltIn,
            TemplateScope::Global => templates::Scope::Global,
            TemplateScope::Profile => templates::Scope::Profile,
        };
        templates::Ref::new(scope, &self.name)
    }
}

impl Sections {
    /// A new agent's: no intro entry and no sections, at the current version.
    pub fn new() -> Self {
        Sections {
            version: VERSION,
            intro: None,
            list: vec![],
            template: None,
        }
    }

    pub fn links(&self) -> impl Iterator<Item = &Link> {
        self.intro.iter().chain(&self.list)
    }

    /// Renames the links to an entry; whether any did.
    pub fn rename(&mut self, scope: Scope, from: &str, to: &str) -> bool {
        let from = inventory::key(from);
        let mut renamed = false;
        for link in self.intro.iter_mut().chain(self.list.iter_mut()) {
            if link.scope == scope && inventory::key(&link.name) == from {
                link.name = to.to_owned();
                renamed = true;
            }
        }
        renamed
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub scope: Scope,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Global,
    Profile,
}

impl Scope {
    pub(crate) fn column(self) -> &'static str {
        match self {
            Scope::Global => "global",
            Scope::Profile => "profile",
        }
    }

    pub fn folder(self, profile: &Path, global_config: &Path) -> PathBuf {
        match self {
            Scope::Global => inventory::global_folder(global_config),
            Scope::Profile => inventory::folder(profile),
        }
    }
}

/// A linked entry that couldn't be read, so it rendered as its last text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub link: Link,
    pub why: String,
    /// When the entry was last read, as the text it kept (seconds since the epoch); none when it was never read, so it
    /// rendered as nothing.
    pub kept_from: Option<u64>,
}

/// What an agent's links render to.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Rendered {
    /// The intro entry's text, then each section's, in order.
    pub texts: Vec<Text>,
    pub problems: Vec<Problem>,
    /// The entries read this time, by scope and name's key, for the space to keep (`keep`).
    pub read: Vec<(Scope, String, String)>,
    /// Whether `texts` are a template's sections, the whole of the instructions, rather than the intro and sections
    /// that fill a template's text.
    pub composed: bool,
}

/// A text that goes between the template's other text: an agent's intro or one of its sections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Text {
    /// What to call it when it can't be rendered: "the intro", or `the section "Name"`.
    pub name: String,
    pub is_intro: bool,
    pub text: String,
}

impl Rendered {
    /// `form` with its `intro` and `custom.sections` filled from the links: never from the profile's config, so an
    /// agent without an intro entry has its own intro, or none.
    pub(crate) fn fill(&self, form: &CreationForm) -> CreationForm {
        let mut form = form.clone();
        let intro = self
            .texts
            .iter()
            .find(|text| text.is_intro)
            .map(|text| text.text.clone())
            .or_else(|| form.inputs.get("intro").cloned())
            .unwrap_or_default();
        form.inputs.insert("intro".into(), intro);
        let sections: Vec<&str> = self
            .texts
            .iter()
            .filter(|text| !text.is_intro)
            .map(|text| text.text.as_str())
            .collect();
        form.inputs
            .insert("custom.sections".into(), sections.join("\n\n"));
        form
    }

    /// Keeps the text of each entry read, for a later render that can't read it.
    pub(crate) fn keep(&self, db: &mut Db) -> Result<(), String> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_secs();
        for (scope, key, text) in &self.read {
            db.set_section_text(scope.column(), key, text, now)?;
        }
        Ok(())
    }
}

/// Stores `content` as an entry named `name`, or `name (2)` and so on when that name has other content: the name it
/// has. An entry already there with the same content is reused, so a migration run again adds nothing.
pub fn keep_as_entry(folder: &Path, name: &str, content: &str) -> Result<String, String> {
    for n in 1.. {
        let candidate = if n == 1 {
            name.to_owned()
        } else {
            format!("{name} ({n})")
        };
        match inventory::find(folder, &candidate)? {
            None => {
                inventory::save(folder, &candidate, content)?;
                return Ok(candidate);
            }
            Some(found) if inventory::read(folder, &found).as_deref() == Ok(content) => {
                return Ok(found)
            }
            Some(_) => {}
        }
    }
    unreachable!("an unbounded search ends with a free name")
}

/// `form` as a `Change::UseTemplate` makes it: its template set, its own links gone, and its own intro set when the
/// change gives one; `None` for any other change.
pub fn with_template(form: &CreationForm, change: &Change) -> Option<CreationForm> {
    let Change::UseTemplate {
        template, intro, ..
    } = change
    else {
        return None;
    };
    let mut form = form.clone();
    if let Some(intro) = intro {
        form.inputs.insert("intro".into(), intro.clone());
    }
    form.sections = Sections {
        version: VERSION,
        intro: None,
        list: vec![],
        template: Some(template.clone()),
    };
    Some(form)
}

/// The text an entry last rendered to, with when it was read, as the space keeps it.
pub(crate) fn kept(db: &Db, scope: Scope, key: &str) -> Result<Option<(String, u64)>, String> {
    db.section_text(scope.column(), key)
}

/// The text an entry last rendered to and when it was read, by its scope and name's key, as the space keeps it.
pub(crate) type Kept<'a> = dyn Fn(Scope, &str) -> Result<Option<(String, u64)>, String> + 'a;

/// Reads each linked entry, falling back to what `kept` has of one that can't be read.
pub(crate) fn render(
    sections: &Sections,
    profile: &Path,
    global_config: &Path,
    kept: &Kept<'_>,
) -> Result<Rendered, String> {
    let mut rendered = Rendered::default();
    let read = |link: &Link, rendered: &mut Rendered| -> Result<String, String> {
        let key = inventory::key(&link.name);
        match inventory::read(&link.scope.folder(profile, global_config), &link.name) {
            Ok(text) => {
                rendered.read.push((link.scope, key, text.clone()));
                Ok(text)
            }
            Err(why) => {
                let kept = kept(link.scope, &key)?;
                rendered.problems.push(Problem {
                    link: link.clone(),
                    why,
                    kept_from: kept.as_ref().map(|(_, at)| *at),
                });
                Ok(kept.map(|(text, _)| text).unwrap_or_default())
            }
        }
    };
    if let Some(template) = &sections.template {
        let scopes = templates::Scopes {
            global: global_config.parent().unwrap_or(Path::new(".")),
            profile: Some(profile),
        };
        let resolved = templates::resolve(scopes, &template.to_ref())?;
        for section in resolved.sections {
            let text = match section.scope {
                templates::Scope::BuiltIn => inventory::builtin(&section.name)
                    .ok_or_else(|| {
                        format!("There's no built-in section named \"{}\".", section.name)
                    })?
                    .to_owned(),
                templates::Scope::Global => read(
                    &Link {
                        scope: Scope::Global,
                        name: section.name.clone(),
                    },
                    &mut rendered,
                )?,
                templates::Scope::Profile => read(
                    &Link {
                        scope: Scope::Profile,
                        name: section.name.clone(),
                    },
                    &mut rendered,
                )?,
            };
            if !text.trim().is_empty() {
                rendered.texts.push(Text {
                    name: format!("the section {:?}", section.name),
                    is_intro: false,
                    text: text.trim_end().to_owned(),
                });
            }
        }
        rendered.composed = true;
        return Ok(rendered);
    }
    if let Some(intro) = &sections.intro {
        let text = read(intro, &mut rendered)?;
        rendered.texts.push(Text {
            name: "the intro".into(),
            is_intro: true,
            text,
        });
    }
    for link in &sections.list {
        let text = read(link, &mut rendered)?;
        if !text.trim().is_empty() {
            rendered.texts.push(Text {
                name: format!("the section {:?}", link.name),
                is_intro: false,
                text: text.trim_end().to_owned(),
            });
        }
    }
    Ok(rendered)
}

/// Refuses a form whose links aren't known yet (from before the inventory, not migrated yet): what it shows or sets
/// wouldn't be what the agent follows.
pub fn migrated(name: &str, form: &CreationForm) -> Result<(), String> {
    if form.sections.version < VERSION {
        return Err(format!(
            "{name}'s intro and custom sections haven't become prompt sections yet; Devora tries again at its next start."
        ));
    }
    Ok(())
}

/// Whether the agent `name` may use `template`: its form is migrated ([`migrated`]) and the template resolves, through
/// its bases, in `profile` (`templates::resolve`), so an agent is never set to a template that isn't there.
pub(crate) fn may_use(
    name: &str,
    form: &CreationForm,
    template: &TemplateLink,
    profile: &Path,
    global_config: &Path,
) -> Result<(), String> {
    migrated(name, form)?;
    templates::resolve(
        templates::Scopes {
            global: global_config.parent().unwrap_or(Path::new(".")),
            profile: Some(profile),
        },
        &template.to_ref(),
    )
    .map(|_| ())
}

/// `form` with the role (none: the profile's), own intro (none: no intro of its own) and links the user set; the other
/// values the agent keeps as its own stay. Refused until the form is migrated ([`migrated`]), and for a template it
/// can't use ([`may_use`]).
pub(crate) fn set(
    name: &str,
    form: &CreationForm,
    role: &Option<String>,
    intro: &Option<String>,
    links: &Sections,
    profile: &Path,
    global_config: &Path,
) -> Result<CreationForm, String> {
    migrated(name, form)?;
    if let Some(template) = &links.template {
        may_use(name, form, template, profile, global_config)?;
    }
    let mut form = form.clone();
    form.role = role.clone();
    match intro {
        Some(intro) => form.inputs.insert("intro".into(), intro.clone()),
        None => form.inputs.remove("intro"),
    };
    form.inputs.remove("custom.sections");
    form.sections = Sections {
        version: VERSION,
        ..links.clone()
    };
    Ok(form)
}

/// A change to an agent's prompt sections, which whoever holds its space applies (`Space::change_sections`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// An entry the agent may link to was renamed in its scope's inventory.
    Rename {
        scope: Scope,
        from: String,
        to: String,
    },
    /// The user set the agent's role (none: the profile's), its own intro (none: no intro of its own) and its links.
    Set {
        role: Option<String>,
        intro: Option<String>,
        sections: Sections,
        global_config: PathBuf,
    },
    /// The migration to the inventory: the entries the profile's config intro and custom sections became, which a
    /// form from before followed. A form at `VERSION` is left as it is.
    Migrate {
        intro: Option<Link>,
        sections: Option<Link>,
        global_config: PathBuf,
    },
    /// Template v2's migration: the agent uses `template`, which lists what its intro entry and sections were, and
    /// links nothing itself; `intro`, when given, becomes its own intro (an intro entry a template couldn't place). A
    /// form that already has a template is left as it is.
    UseTemplate {
        template: TemplateLink,
        intro: Option<String>,
        global_config: PathBuf,
    },
    /// Template v2's migration told the user `notice` of the agent, which it keeps so as not to tell it again
    /// (`Space::template_notice`).
    Told { notice: String },
    /// The user chose the agent's template, or the template it used was renamed. Refused for a template that doesn't
    /// resolve, and for a form from before the inventory, which its own migration moves first.
    SetTemplate {
        template: TemplateLink,
        global_config: PathBuf,
    },
}

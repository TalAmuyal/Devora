//! The template's inputs and where each comes from (ADR-012): the built-in
//! default role, the global or profile config, or the space itself. The creation form lists them with [`fields`], and
//! creation renders them with the form's values on top.
use crate::{sections, template, CreationForm};
use devora_config::agent::{self, Scope};
use std::collections::BTreeMap;
use std::path::Path;

pub(crate) const DEFAULT_ROLE: &str = "a general-purpose assistant";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Default,
    Global,
    Profile,
    /// Describes the space itself; read-only in the form.
    Derived,
}

/// One placeholder of the template, as the creation form shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub key: String,
    /// `None` until the form fills it; a derived value needs the space's name.
    pub value: Option<String>,
    /// `None` for a field only the form can fill.
    pub source: Option<Source>,
}

pub(crate) struct Inputs {
    pub template: String,
    pub values: BTreeMap<String, (String, Source)>,
    /// The profile's knowledge bases, which the derived `knowledge.*` values list.
    pub bases: Vec<crate::bases::KnowledgeBase>,
}

/// The inputs before the form: the default role, then the global and profile
/// config, each overriding the previous one per key.
pub(crate) fn prefilled(profile: &Path, global_config: &Path) -> Result<Inputs, String> {
    let config = agent::read(global_config, profile)?;
    let mut values = BTreeMap::new();
    values
        .entry("agent.role".into())
        .or_insert_with(|| (DEFAULT_ROLE.into(), Source::Default));
    for key in template::OPTIONAL {
        values
            .entry(key.into())
            .or_insert_with(|| (String::new(), Source::Default));
    }
    for (key, (value, scope)) in config.inputs {
        let source = match scope {
            Scope::Global => Source::Global,
            Scope::Profile => Source::Profile,
        };
        values.insert(key, (value, source));
    }
    let template = match config.template_file {
        Some(file) => std::fs::read_to_string(&file)
            .map_err(|e| format!("couldn't read the agent template {}: {e}", file.display()))?,
        None => template::DEFAULT.clone(),
    };
    Ok(Inputs {
        template,
        values,
        bases: crate::bases::list(profile)?,
    })
}

pub(crate) const DERIVED_KEYS: [&str; 7] = [
    "agent.name",
    "space.path",
    "memory.path",
    "space.repos",
    "memory.budget",
    "knowledge.bases",
    "knowledge.lesson",
];

/// What only the space supplies, in [`DERIVED_KEYS`] order: its name, its paths, its initial repos, its memory core's budget (`crate::memory_core`), and the knowledge bases it gets (`crate::bases`).
pub(crate) fn derived(
    space: &Path,
    form: &CreationForm,
    bases: &[crate::bases::KnowledgeBase],
) -> [String; 7] {
    let repos: Vec<_> = form
        .repos
        .iter()
        .filter_map(|repo| devora_config::config::expand_tilde(repo).ok())
        .filter_map(|repo| std::fs::canonicalize(repo).ok())
        .collect();
    let (section, lesson) = crate::bases::render(bases, &repos);
    [
        form.name.clone(),
        space.to_string_lossy().into_owned(),
        space.join("memory").to_string_lossy().into_owned(),
        form.repos.join("\n"),
        crate::memory_core::budget(),
        section,
        lesson,
    ]
}

/// Renders the instructions as creation does: the form's values over the
/// pre-filled ones, then the space's own; returns the role and the text.
/// `texts` are the intro's and the sections' as the agent's links rendered them (`sections::Rendered`), each named
/// so that an error says which one; none stands for a form that keeps the profile's intro and sections itself.
pub(crate) fn render(
    prefilled: Inputs,
    form: &CreationForm,
    space: &Path,
    texts: &[sections::Text],
) -> Result<(String, String), String> {
    let mut inputs: BTreeMap<String, String> = prefilled
        .values
        .into_iter()
        .map(|(key, (value, _))| (key, value))
        .collect();
    inputs.extend(form.inputs.clone());
    if let Some(role) = &form.role {
        inputs.insert("agent.role".into(), role.clone());
    }
    // Derived entries describe the validated on-disk identity.
    for (key, value) in DERIVED_KEYS
        .into_iter()
        .zip(derived(space, form, &prefilled.bases))
    {
        inputs.insert(key.into(), value);
    }
    let role = inputs
        .get("agent.role")
        .cloned()
        .ok_or("missing agent.role")?;
    if role.trim().is_empty() {
        return Err("agent role cannot be empty".into());
    }
    // The intro and the sections take the agent's values under the rule for text a user wrote (`template::render_section`),
    // with every value but each other: one that quotes another tool's braces isn't a placeholder. Each is rendered
    // on its own, so that an error names it.
    let others: BTreeMap<String, String> = inputs
        .iter()
        .filter(|(name, _)| !template::OPTIONAL.contains(&name.as_str()))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let own = |key: &str, name: &str| {
        inputs.get(key).map(|text| sections::Text {
            name: name.into(),
            is_intro: key == "intro",
            text: text.clone(),
        })
    };
    // What the links hold nothing of comes from the form: an intro written for this agent alone when it has no intro
    // entry, and, for a form from before the links, the profile's sections.
    let mut all = texts.to_vec();
    if !all.iter().any(|text| text.is_intro) {
        all.extend(own("intro", "the intro"));
    }
    if texts.is_empty() {
        all.extend(own("custom.sections", "the sections"));
    }
    let texts = &all[..];
    let mut intro = None;
    let mut sections = vec![];
    for text in texts {
        let rendered = template::render_section(&text.text, &others)
            .map_err(|error| format!("In {}: {error}", text.name))?;
        if text.is_intro {
            intro = Some(rendered);
        } else {
            sections.push(rendered);
        }
    }
    if let Some(intro) = intro {
        inputs.insert("intro".into(), intro);
    }
    if !sections.is_empty() {
        inputs.insert("custom.sections".into(), sections.join("\n\n"));
    }
    let text = template::tidy(&template::render(&prefilled.template, &inputs)?);
    Ok((role, text))
}

/// `form` with only the agent's own values (ADR-012): the inputs the template names that differ from `prefilled`, and
/// the role when it differs from the pre-filled one. Everything else follows the profile, so a re-render puts the
/// agent's own values over whatever the profile has then.
pub(crate) fn own(prefilled: &Inputs, mut form: CreationForm) -> Result<CreationForm, String> {
    let named = template::placeholders(&prefilled.template)?;
    let differs = |key: &str, value: &str| {
        prefilled
            .values
            .get(key)
            .is_none_or(|(prefilled, _)| prefilled != value)
    };
    // A form with prompt sections takes its intro and sections from its links and its own intro alone, never from the
    // profile's config (`crate::sections`), so its own intro is kept even when the config says the same.
    let linked = form.sections.version >= crate::sections::VERSION;
    form.inputs.retain(|key, value| {
        named.contains(key)
            && !DERIVED_KEYS.contains(&key.as_str())
            && (differs(key, value) || (linked && key == "intro"))
    });
    form.role = form.role.filter(|role| differs("agent.role", role));
    Ok(form)
}

/// The form of an agent created before it kept only its own values, which kept every value the creation form showed:
/// its own values as they compare with the profile's now ([`own`]), and the names of the inputs kept as its own. A form
/// from before the template's `intro` gets the intro its role and user details compose, as a config file does
/// (`devora_config::agent::compose_intro`).
pub(crate) fn migrate(
    prefilled: &Inputs,
    mut form: CreationForm,
) -> Result<(CreationForm, Vec<String>), String> {
    let (role_details, user_details) = (
        form.inputs.get("role.details"),
        form.inputs.get("user.details"),
    );
    if !form.inputs.contains_key("intro") && (role_details.is_some() || user_details.is_some()) {
        let intro = agent::compose_intro(
            role_details.map(String::as_str),
            user_details.map(String::as_str),
        );
        form.inputs.insert("intro".into(), intro);
    }
    let form = own(prefilled, form)?;
    let mut kept: Vec<String> = form.inputs.keys().cloned().collect();
    if form.role.is_some() && !kept.iter().any(|key| key == "agent.role") {
        kept.insert(0, "agent.role".into());
    }
    Ok((form, kept))
}

/// The instructions `form` would create, for the creation form's preview; a
/// form without a name yet previews with a stand-in.
pub fn preview(
    profile: &Path,
    global_config: &Path,
    form: &CreationForm,
) -> Result<String, String> {
    let profile = std::fs::canonicalize(profile).map_err(crate::db::storage)?;
    let mut form = form.clone();
    if form.name.trim().is_empty() {
        form.name = "<name>".into();
    }
    let space = crate::agent_spaces(&profile)?.join(&form.name);
    let mut texts = vec![];
    if form.sections.version >= crate::sections::VERSION {
        let rendered =
            crate::sections::render(&form.sections, &profile, global_config, &|_, _| Ok(None))?;
        form = rendered.fill(&form);
        texts = rendered.texts;
    }
    render(prefilled(&profile, global_config)?, &form, &space, &texts).map(|(_, text)| text)
}

/// The template's placeholders for the creation form: the ones only the form can
/// fill first, then the pre-filled ones, then the derived ones, each group in
/// template order. `form` supplies the derived values once it has a name.
pub fn fields(
    profile: &Path,
    global_config: &Path,
    form: &CreationForm,
) -> Result<Vec<Field>, String> {
    let profile = std::fs::canonicalize(profile).map_err(crate::db::storage)?;
    let inputs = prefilled(&profile, global_config)?;
    let derived = (!form.name.is_empty())
        .then(|| {
            crate::agent_spaces(&profile)
                .map(|root| derived(&root.join(&form.name), form, &inputs.bases))
        })
        .transpose()?;
    let mut fields: Vec<Field> = template::placeholders(&inputs.template)?
        .into_iter()
        .map(|key| {
            if let Some(index) = DERIVED_KEYS.iter().position(|k| *k == key) {
                let value = derived.as_ref().map(|d| d[index].clone());
                return Field {
                    key,
                    value,
                    source: Some(Source::Derived),
                };
            }
            match inputs.values.get(&key) {
                Some((value, source)) => Field {
                    value: Some(value.clone()),
                    source: Some(*source),
                    key,
                },
                None => Field {
                    key,
                    value: None,
                    source: None,
                },
            }
        })
        .collect();
    fields.sort_by_key(|field| match field.source {
        None => 0,
        Some(Source::Derived) => 2,
        Some(_) => 1,
    });
    Ok(fields)
}

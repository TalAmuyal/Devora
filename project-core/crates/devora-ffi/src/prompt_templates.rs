//! The prompt templates (Template v2), for Settings' Prompt Templates and the template pickers of the New Agent dialog
//! and the agent's instructions sheet (`devora-core`'s `agents::prompt_templates`). A scope is a profile's path, or
//! none for the global templates.
use crate::{CoreError, DevoraCore};
use devora_core::agent_config::templates;
use devora_core::agents::{TemplateLink, TemplateScope};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PromptTemplateScope {
    BuiltIn,
    Global,
    Profile,
}

/// A template or a section, as a template names it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptTemplateRef {
    pub scope: PromptTemplateScope,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptTemplate {
    pub name: String,
    /// What the name is compared by (`prompt_section_key`).
    pub key: String,
    /// Why it can't be used, when it can't.
    pub problem: Option<String>,
    /// The agents that use it: by name, or "<profile>/<name>" for a global template.
    pub used_by: Vec<String>,
    /// The templates that extend it.
    pub extended_by: Vec<String>,
}

/// What a template is: the template it extends, if any, its own sections, and every section it's made of, through
/// its bases, for showing it whole.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptTemplateContent {
    pub base: Option<PromptTemplateRef>,
    pub sections: Vec<PromptTemplateRef>,
    pub resolved: Vec<PromptTemplateRef>,
    /// Why it can't be resolved (a loop, a line that isn't a name, a base that's missing), or the sections a file edited
    /// by hand repeats; none when there's nothing to say.
    pub problem: Option<String>,
}

impl From<templates::Scope> for PromptTemplateScope {
    fn from(scope: templates::Scope) -> Self {
        match scope {
            templates::Scope::BuiltIn => PromptTemplateScope::BuiltIn,
            templates::Scope::Global => PromptTemplateScope::Global,
            templates::Scope::Profile => PromptTemplateScope::Profile,
        }
    }
}

impl From<PromptTemplateScope> for templates::Scope {
    fn from(scope: PromptTemplateScope) -> Self {
        match scope {
            PromptTemplateScope::BuiltIn => templates::Scope::BuiltIn,
            PromptTemplateScope::Global => templates::Scope::Global,
            PromptTemplateScope::Profile => templates::Scope::Profile,
        }
    }
}

impl From<templates::Ref> for PromptTemplateRef {
    fn from(found: templates::Ref) -> Self {
        PromptTemplateRef {
            scope: found.scope.into(),
            name: found.name,
        }
    }
}

impl From<PromptTemplateRef> for templates::Ref {
    fn from(given: PromptTemplateRef) -> Self {
        templates::Ref::new(given.scope.into(), &given.name)
    }
}

impl From<PromptTemplateRef> for TemplateLink {
    fn from(given: PromptTemplateRef) -> Self {
        TemplateLink {
            scope: match given.scope {
                PromptTemplateScope::BuiltIn => TemplateScope::BuiltIn,
                PromptTemplateScope::Global => TemplateScope::Global,
                PromptTemplateScope::Profile => TemplateScope::Profile,
            },
            name: given.name,
        }
    }
}

impl From<TemplateLink> for PromptTemplateRef {
    fn from(link: TemplateLink) -> Self {
        PromptTemplateRef {
            scope: match link.scope {
                TemplateScope::BuiltIn => PromptTemplateScope::BuiltIn,
                TemplateScope::Global => PromptTemplateScope::Global,
                TemplateScope::Profile => PromptTemplateScope::Profile,
            },
            name: link.name,
        }
    }
}

fn scope_root(profile_path: &Option<String>) -> Option<&Path> {
    profile_path.as_deref().map(Path::new)
}

impl DevoraCore {
    /// The template a creation that picks none uses: the profile's default; none while its config still has a
    /// template file, which the template migration hasn't replaced yet, so the new agent follows the file as the
    /// others do.
    pub(crate) fn creation_default(
        &self,
        profile_path: &str,
    ) -> Result<Option<PromptTemplateRef>, CoreError> {
        let config = devora_core::agent_config::read(&self.config_path, Path::new(profile_path))?;
        if config.template_file.is_some() {
            return Ok(None);
        }
        self.default_prompt_template(profile_path.to_owned())
            .map(Some)
    }
}

#[uniffi::export]
impl DevoraCore {
    /// The built-in templates' names, in name order.
    pub fn builtin_prompt_templates(&self) -> Vec<String> {
        templates::builtins()
            .map(|(name, _)| name.to_owned())
            .collect()
    }

    /// A scope's templates, by name, with what uses each.
    pub fn list_prompt_templates(
        &self,
        profile_path: Option<String>,
    ) -> Result<Vec<PromptTemplate>, CoreError> {
        let profiles = self.profiles()?;
        Ok(self
            .agents
            .list_templates(scope_root(&profile_path), &self.config_path, &profiles)?
            .into_iter()
            .map(|listed| PromptTemplate {
                key: templates::key(&listed.entry.name),
                name: listed.entry.name,
                problem: listed.entry.problem,
                used_by: listed.used_by,
                extended_by: listed.extended_by,
            })
            .collect())
    }

    /// What a template is, as `PromptTemplateContent` says, for one of the scope's (`profile_path`, none for the
    /// global ones) or a built-in one.
    pub fn read_prompt_template(
        &self,
        profile_path: Option<String>,
        template: PromptTemplateRef,
    ) -> Result<PromptTemplateContent, CoreError> {
        let profile = scope_root(&profile_path);
        let (parsed, problems) = match template.scope {
            PromptTemplateScope::BuiltIn => {
                let text = templates::builtin(&template.name).ok_or_else(|| {
                    format!("There's no built-in template named \"{}\".", template.name)
                })?;
                templates::parse(text, templates::Scope::BuiltIn)
            }
            PromptTemplateScope::Global => {
                self.agents
                    .read_template(None, &self.config_path, &template.name)?
            }
            PromptTemplateScope::Profile => {
                let profile =
                    profile.ok_or_else(|| "A profile's template needs its profile.".to_string())?;
                self.agents
                    .read_template(Some(profile), &self.config_path, &template.name)?
            }
        };
        let (resolved, problem) =
            match self
                .agents
                .resolve_template(profile, &self.config_path, &template.clone().into())
            {
                Ok(resolved) => {
                    let problem =
                        (!resolved.problems.is_empty()).then(|| resolved.problems.join(" "));
                    (resolved.sections, problem)
                }
                Err(error) => (vec![], Some(error)),
            };
        let problem = problem.or_else(|| (!problems.is_empty()).then(|| problems.join(" ")));
        Ok(PromptTemplateContent {
            base: parsed.base.map(Into::into),
            sections: parsed.sections.into_iter().map(Into::into).collect(),
            resolved: resolved.into_iter().map(Into::into).collect(),
            problem,
        })
    }

    /// Whether `name` can name a template.
    pub fn check_prompt_template_name(&self, name: String) -> Result<(), CoreError> {
        Ok(templates::check_name(&name)?)
    }

    /// Saves a template of the scope, creating it when there is none by that name, once checked: no loop through its
    /// bases, no section twice, nothing a global one can't name.
    pub fn save_prompt_template(
        &self,
        profile_path: Option<String>,
        name: String,
        base: Option<PromptTemplateRef>,
        sections: Vec<PromptTemplateRef>,
    ) -> Result<(), CoreError> {
        let template = templates::Template {
            base: base.map(Into::into),
            sections: sections.into_iter().map(Into::into).collect(),
        };
        let profiles = self.profiles()?;
        Ok(self.agents.save_template(
            scope_root(&profile_path),
            &self.config_path,
            &profiles,
            &name,
            &template,
        )?)
    }

    /// Removes a template, refused while an agent uses it or another template extends it.
    pub fn remove_prompt_template(
        &self,
        profile_path: Option<String>,
        name: String,
    ) -> Result<(), CoreError> {
        let profiles = self.profiles()?;
        Ok(self.agents.remove_template(
            scope_root(&profile_path),
            &self.config_path,
            &profiles,
            &name,
        )?)
    }

    /// Renames a template, what extends it and the agents that use it: the agents the change couldn't reach.
    pub async fn rename_prompt_template(
        &self,
        profile_path: Option<String>,
        from: String,
        to: String,
    ) -> Result<Vec<String>, CoreError> {
        let profiles = self.profiles()?;
        Ok(self
            .agents
            .rename_template(
                scope_root(&profile_path),
                &self.config_path,
                &profiles,
                &from,
                &to,
            )
            .await?)
    }

    /// The template a new agent of the profile uses unless it picks another: the profile's `agent.template`, or the
    /// default built-in one.
    pub fn default_prompt_template(
        &self,
        profile_path: String,
    ) -> Result<PromptTemplateRef, CoreError> {
        let config = devora_core::agent_config::read(&self.config_path, Path::new(&profile_path))?;
        let builtin = PromptTemplateRef {
            scope: PromptTemplateScope::BuiltIn,
            name: templates::DEFAULT.into(),
        };
        let Some((written, _)) = config.template else {
            return Ok(builtin);
        };
        let (template, problems) = templates::parse(&written, templates::Scope::Profile);
        Ok(
            match (template.sections.into_iter().next(), problems.is_empty()) {
                (Some(named), true) => named.into(),
                _ => builtin,
            },
        )
    }

    /// The template an agent uses; none for one from before templates, not migrated yet.
    pub fn agent_template(
        &self,
        profile_path: String,
        name: String,
    ) -> Result<Option<PromptTemplateRef>, CoreError> {
        let form = self.agents.form(Path::new(&profile_path), &name)?;
        Ok(form.sections.template.map(Into::into))
    }

    /// Sets the template an agent uses.
    pub async fn set_agent_template(
        &self,
        profile_path: String,
        name: String,
        template: PromptTemplateRef,
    ) -> Result<(), CoreError> {
        Ok(self
            .agents
            .set_agent_template(
                Path::new(&profile_path),
                &self.config_path,
                &name,
                template.into(),
            )
            .await?)
    }
}

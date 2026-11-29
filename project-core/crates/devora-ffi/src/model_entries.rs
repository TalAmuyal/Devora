//! The models the config describes (`claude.models`) at User Defaults or profile scope, for the Settings Hub's editor.

use devora_core::model_entries as models;

use crate::{CoreError, DevoraCore};

/// Where an entry listed on a scope's page is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ModelEntrySource {
    /// In the scope's own file.
    Here,
    /// In the profile's file, where it replaces the User Defaults' entry with its ID.
    HereReplacingUserDefaults,
    /// In the User Defaults, for a profile with no entry of its ID.
    UserDefaults,
}

/// An entry as typed, and as listed: the version is as it's written.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ModelEntryDraft {
    pub id: String,
    pub name: String,
    pub family: String,
    pub version: String,
    pub answers_as: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ModelEntry {
    pub entry: ModelEntryDraft,
    pub source: ModelEntrySource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ModelEntryField {
    Id,
    Name,
    Family,
    Version,
}

/// Why a draft can't be saved: the field to fix, and what it says.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ModelEntryProblem {
    pub field: ModelEntryField,
    pub message: String,
}

impl From<&ModelEntryDraft> for models::Draft {
    fn from(draft: &ModelEntryDraft) -> Self {
        Self {
            id: draft.id.clone(),
            name: draft.name.clone(),
            family: draft.family.clone(),
            version: draft.version.clone(),
            answers_as: draft.answers_as.clone(),
        }
    }
}

#[uniffi::export]
impl DevoraCore {
    /// The entries that apply to the scope, in the list's order, each with where it is written. Fails, naming the
    /// file and the entry, when a list can't be read.
    pub fn get_model_entries(
        &self,
        profile_path: Option<String>,
    ) -> Result<Vec<ModelEntry>, CoreError> {
        Ok(
            models::read_scope(&self.config_path, profile_path.as_deref())?
                .into_iter()
                .map(|scoped| ModelEntry {
                    entry: ModelEntryDraft {
                        id: scoped.entry.id,
                        name: scoped.entry.name,
                        family: scoped.entry.family,
                        version: scoped.entry.version_text,
                        answers_as: scoped.entry.answers_as,
                    },
                    source: match scoped.from {
                        models::From::Here => ModelEntrySource::Here,
                        models::From::HereReplacingGlobal => {
                            ModelEntrySource::HereReplacingUserDefaults
                        }
                        models::From::Global => ModelEntrySource::UserDefaults,
                    },
                })
                .collect(),
        )
    }

    /// What stops `draft` from being saved at the scope, if anything: the rules the config is read by, and no other
    /// entry of the scope's own file having its ID (`previous_id` is the entry being edited, which may keep its own).
    pub fn check_model_entry(
        &self,
        profile_path: Option<String>,
        previous_id: Option<String>,
        draft: ModelEntryDraft,
    ) -> Result<Option<ModelEntryProblem>, CoreError> {
        Ok(models::check_in_scope(
            &self.config_path,
            profile_path.as_deref(),
            previous_id.as_deref(),
            &(&draft).into(),
        )
        .err()
        .map(|problem| ModelEntryProblem {
            field: match problem.field() {
                models::Field::Id => ModelEntryField::Id,
                models::Field::Name => ModelEntryField::Name,
                models::Field::Family => ModelEntryField::Family,
                models::Field::Version => ModelEntryField::Version,
            },
            message: problem.message(),
        }))
    }

    /// Writes `draft` to the scope's own file, in the place of its entry `previous_id`, else after its others.
    pub fn set_model_entry(
        &self,
        profile_path: Option<String>,
        previous_id: Option<String>,
        draft: ModelEntryDraft,
    ) -> Result<(), CoreError> {
        Ok(models::write_entry(
            &self.config_path,
            profile_path.as_deref(),
            previous_id.as_deref(),
            &(&draft).into(),
        )?)
    }

    /// Removes the scope's own entry `id`.
    pub fn remove_model_entry(
        &self,
        profile_path: Option<String>,
        id: String,
    ) -> Result<(), CoreError> {
        Ok(models::remove_entry(
            &self.config_path,
            profile_path.as_deref(),
            &id,
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn draft(id: &str, name: &str, version: &str) -> ModelEntryDraft {
        ModelEntryDraft {
            id: id.into(),
            name: name.into(),
            family: "zeta".into(),
            version: version.into(),
            answers_as: vec!["zeta-serving".into()],
        }
    }

    // The editor's whole path through the exports: a draft checked as typed, saved, listed with where it is written on
    // each scope's page, replaced on a profile, and removed.
    #[test]
    fn an_entry_is_checked_saved_listed_per_scope_and_removed() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config.json");
        let profile = root.path().join("work");
        fs::create_dir(&profile).unwrap();
        fs::write(&config, r#"{"profiles":[]}"#).unwrap();
        fs::write(profile.join("config.json"), r#"{"name":"Work"}"#).unwrap();
        let core = DevoraCore::new(
            Some(config.to_string_lossy().into_owned()),
            None,
            crate::log::test_log(),
        )
        .unwrap();
        let work = Some(profile.to_string_lossy().into_owned());

        let bad = core
            .check_model_entry(None, None, draft("example.zeta-2", "Zeta 2", "two"))
            .unwrap()
            .unwrap();
        assert_eq!(
            (bad.field, bad.message.as_str()),
            (
                ModelEntryField::Version,
                "“two” isn't a version such as 2 or 2.1"
            )
        );
        assert!(core
            .set_model_entry(None, None, draft("example.zeta-2", "Zeta 2", "two"))
            .is_err());
        let zeta = draft("example.zeta-2", "Zeta 2", "2.0");
        assert_eq!(
            core.check_model_entry(None, None, zeta.clone()).unwrap(),
            None
        );
        core.set_model_entry(None, None, zeta.clone()).unwrap();
        let taken = core
            .check_model_entry(None, None, zeta.clone())
            .unwrap()
            .unwrap();
        assert_eq!(taken.field, ModelEntryField::Id);

        let listed = |scope: &Option<String>| core.get_model_entries(scope.clone()).unwrap();
        assert_eq!(
            listed(&None),
            [ModelEntry {
                entry: zeta.clone(),
                source: ModelEntrySource::Here
            }]
        );
        assert_eq!(listed(&work)[0].source, ModelEntrySource::UserDefaults);
        core.set_model_entry(
            work.clone(),
            None,
            draft("example.zeta-2", "Zeta (work)", "2"),
        )
        .unwrap();
        let replaced = listed(&work);
        assert_eq!(
            (replaced[0].entry.name.as_str(), replaced[0].source),
            ("Zeta (work)", ModelEntrySource::HereReplacingUserDefaults)
        );
        core.remove_model_entry(work.clone(), "example.zeta-2".into())
            .unwrap();
        assert_eq!(listed(&work)[0].source, ModelEntrySource::UserDefaults);
        core.remove_model_entry(None, "example.zeta-2".into())
            .unwrap();
        assert!(listed(&None).is_empty());
    }
}

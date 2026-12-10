//! A profile's knowledge bases, for its Settings card and the New Agent dialog (`devora-agent-space`'s `bases`).
use crate::{CoreError, DevoraCore};
use devora_core::knowledge_bases::{self as bases, Base, Location, Resolved};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum KnowledgeBaseLocation {
    /// A repo of the profile, by its name.
    Repo { name: String },
    /// A folder, by its absolute path.
    Folder { path: String },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KnowledgeBase {
    pub location: KnowledgeBaseLocation,
    pub purpose: String,
    pub contribute: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ListedKnowledgeBase {
    pub base: KnowledgeBase,
    /// The repo's path, for a repo base that resolves: what the New Agent dialog checks.
    pub repo_path: Option<String>,
    /// Why the base isn't listed in new agents' instructions, when it doesn't resolve.
    pub missing: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum KnowledgeBaseField {
    Location,
    Purpose,
    Contribute,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KnowledgeBaseRefusal {
    pub field: KnowledgeBaseField,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KnowledgeBaseDefaults {
    pub repo_contribute: String,
    pub folder_contribute: String,
}

impl From<KnowledgeBaseLocation> for Location {
    fn from(location: KnowledgeBaseLocation) -> Self {
        match location {
            KnowledgeBaseLocation::Repo { name } => Location::Repo(name),
            KnowledgeBaseLocation::Folder { path } => Location::Folder(PathBuf::from(path)),
        }
    }
}

impl From<Location> for KnowledgeBaseLocation {
    fn from(location: Location) -> Self {
        match location {
            Location::Repo(name) => Self::Repo { name },
            Location::Folder(path) => Self::Folder {
                path: path.to_string_lossy().into_owned(),
            },
        }
    }
}

impl From<KnowledgeBase> for Base {
    fn from(base: KnowledgeBase) -> Self {
        Base {
            location: base.location.into(),
            purpose: base.purpose,
            contribute: base.contribute,
        }
    }
}

impl From<Base> for KnowledgeBase {
    fn from(base: Base) -> Self {
        Self {
            location: base.location.into(),
            purpose: base.purpose,
            contribute: base.contribute,
        }
    }
}

#[uniffi::export]
impl DevoraCore {
    /// The profile's knowledge bases, each with whether it still resolves.
    pub fn list_knowledge_bases(
        &self,
        profile_path: String,
    ) -> Result<Vec<ListedKnowledgeBase>, CoreError> {
        Ok(bases::list(Path::new(&profile_path))?
            .into_iter()
            .map(|known| {
                let (repo_path, missing) = match known.resolved {
                    Resolved::Repo(path) => (Some(path.to_string_lossy().into_owned()), None),
                    Resolved::Folder => (None, None),
                    Resolved::Missing(why) => (None, Some(why)),
                };
                ListedKnowledgeBase {
                    base: known.base.into(),
                    repo_path,
                    missing,
                }
            })
            .collect())
    }

    /// Why `base` can't replace the base at `previous` (or be added, with none), if it can't.
    pub fn check_knowledge_base(
        &self,
        profile_path: String,
        previous: Option<KnowledgeBaseLocation>,
        base: KnowledgeBase,
    ) -> Result<Option<KnowledgeBaseRefusal>, CoreError> {
        let previous = previous.map(Location::from);
        Ok(
            bases::check(Path::new(&profile_path), previous.as_ref(), &base.into())?.map(
                |refusal| KnowledgeBaseRefusal {
                    field: match refusal.field {
                        bases::Field::Location => KnowledgeBaseField::Location,
                        bases::Field::Purpose => KnowledgeBaseField::Purpose,
                        bases::Field::Contribute => KnowledgeBaseField::Contribute,
                    },
                    message: refusal.message,
                },
            ),
        )
    }

    /// Adds `base` (no `previous`), replaces the base at `previous`, or removes it (no `base`).
    pub fn write_knowledge_base(
        &self,
        profile_path: String,
        previous: Option<KnowledgeBaseLocation>,
        base: Option<KnowledgeBase>,
    ) -> Result<(), CoreError> {
        let previous = previous.map(Location::from);
        let base = base.map(Base::from);
        bases::write(Path::new(&profile_path), previous.as_ref(), base.as_ref())?;
        self.agents
            .instructions_changed(Some(Path::new(&profile_path)));
        Ok(())
    }

    /// How to contribute, as the form offers it for each kind of base.
    pub fn knowledge_base_defaults(&self) -> Result<KnowledgeBaseDefaults, CoreError> {
        Ok(KnowledgeBaseDefaults {
            repo_contribute: bases::DEFAULT_REPO_CONTRIBUTE.into(),
            folder_contribute: bases::DEFAULT_FOLDER_CONTRIBUTE.into(),
        })
    }
}

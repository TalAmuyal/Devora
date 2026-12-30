//! The host app's owner of the artifact watch (`devora_core::artifact_watch`): started by the app as the repo updater is,
//! its store beside the app state (`artifact-watch.db`), delivering to this core's agents and user inbox.
use crate::{CoreError, DevoraCore};
use devora_core::agents::Notification;
use devora_core::artifact_watch::{AgentArtifacts, ArtifactWatch, BoxFuture, Deliveries};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

/// Where the artifact watch's store goes: beside the app state's file, or nowhere for a state in memory (tests),
/// whose watch keeps its store in memory too.
pub(crate) fn store_path(state_path: Option<&str>) -> Option<PathBuf> {
    state_path.map(|path| Path::new(path).with_file_name("artifact-watch.db"))
}

struct CoreDeliveries {
    core: Weak<DevoraCore>,
    /// The login shell is asked only for an app with its state on disk, as the user's subscriptions do.
    login_environment: bool,
}

impl CoreDeliveries {
    fn core(&self) -> Result<Arc<DevoraCore>, String> {
        self.core
            .upgrade()
            .ok_or_else(|| "the core has closed".to_owned())
    }
}

impl Deliveries for CoreDeliveries {
    fn agents(&self, profile: &Path) -> Result<Vec<String>, String> {
        Ok(self
            .core()?
            .agents
            .list(profile)?
            .into_iter()
            .filter_map(|entry| entry.identity.map(|identity| identity.name))
            .collect())
    }

    fn notify<'a>(
        &'a self,
        profile: &'a Path,
        agent: &'a str,
        event: Notification,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { self.core()?.agents.notify(profile, agent, event).await })
    }

    fn tell_user(&self, profile: &Path, key: &str, title: &str, body: &str) -> Result<(), String> {
        let core = self.core()?;
        let inbox = core.user_inbox().map_err(|error| error.to_string())?;
        inbox
            .post_from_devora_keyed(&profile.to_string_lossy(), key, title, body)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn environment(&self) -> BoxFuture<'_, BTreeMap<String, String>> {
        Box::pin(async move {
            match self.core() {
                Ok(core) if self.login_environment => {
                    devora_core::agents::user_environment(core.log.shared()).await
                }
                _ => std::env::vars().collect(),
            }
        })
    }
}

impl DevoraCore {
    /// What an agent's launch reaches the artifact watch through, once the app started it.
    pub(crate) fn agent_artifacts(&self) -> Arc<dyn devora_core::agents::Artifacts> {
        match self.artifact_watch() {
            Some(watch) => Arc::new(AgentArtifacts(watch)),
            None => Arc::new(devora_core::agents::ArtifactsUnavailable),
        }
    }

    fn artifact_watch(&self) -> Option<Arc<ArtifactWatch>> {
        self.artifact_watch
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

#[uniffi::export]
impl DevoraCore {
    /// Starts watching artifacts, once; the User Defaults' `artifact-watch.enabled` and Global Pause hold it.
    pub fn start_artifact_watch(self: Arc<Self>) -> Result<(), CoreError> {
        let mut started = self
            .artifact_watch
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if started.is_some() {
            return Ok(());
        }
        let store = match &self.artifact_watch_store {
            Some(path) => devora_core::artifact_watch::Store::open(path),
            None => devora_core::artifact_watch::Store::in_memory(),
        }
        .map_err(|error| CoreError::from(error.to_string()))?;
        let deliveries = Arc::new(CoreDeliveries {
            core: Arc::downgrade(&self),
            login_environment: self.artifact_watch_store.is_some() && !cfg!(test),
        });
        let pause: Arc<devora_core::state::Store> = self.state.clone();
        *started = Some(Arc::new(ArtifactWatch::start(
            store,
            self.config_path.clone(),
            pause,
            deliveries,
            self.log.shared(),
        )?));
        Ok(())
    }

    /// The Mac woke: what came due while it slept is read now.
    pub fn artifact_watch_woke(&self) -> Result<(), CoreError> {
        if let Some(watch) = self.artifact_watch() {
            watch.woke();
        }
        Ok(())
    }

    pub fn shutdown_artifact_watch(&self) -> Result<(), CoreError> {
        if let Some(watch) = self.artifact_watch() {
            watch.shutdown();
        }
        Ok(())
    }
}

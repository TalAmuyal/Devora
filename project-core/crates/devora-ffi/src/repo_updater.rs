//! Sapphire's owner of the shared updater. Ember binds it in its Rust adapter.
use crate::{CoreError, DevoraCore};
use devora_core::repo_update_config::{AppKind, Settings};
use devora_core::repo_updater::{AfterRound, RepoUpdater};
use devora_core::state::Store;
use std::sync::Arc;

#[uniffi::export]
impl DevoraCore {
    pub fn start_repo_updates(self: Arc<Self>) -> Result<(), CoreError> {
        let mut updater = self.updater.lock().unwrap_or_else(|e| e.into_inner());
        if updater.is_none() {
            let settings = Settings::read(&self.config_path, AppKind::Sapphire)?;
            let pause: Arc<Store> = self.state.clone();
            let core = Arc::downgrade(&self);
            let after_round: AfterRound = Arc::new(move || {
                let core = core.upgrade();
                Box::pin(async move {
                    if let Some(core) = core {
                        core.agents.tell_of_knowledge_bases(&core.config_path).await;
                    }
                })
            });
            *updater = Some(RepoUpdater::start(
                self.config_path.clone(),
                settings,
                pause,
                self.log.shared(),
                Some(after_round),
            )?);
        }
        Ok(())
    }

    pub fn run_repo_updates(self: Arc<Self>) -> Result<(), CoreError> {
        self.clone().start_repo_updates()?;
        if let Some(updater) = &*self.updater.lock().unwrap_or_else(|e| e.into_inner()) {
            updater.run_now();
        }
        Ok(())
    }

    pub fn repo_updates_woke(&self) -> Result<(), CoreError> {
        if let Some(updater) = &*self.updater.lock().unwrap_or_else(|e| e.into_inner()) {
            updater.woke();
        }
        Ok(())
    }

    pub fn shutdown_repo_updates(&self) -> Result<(), CoreError> {
        if let Some(updater) = &*self.updater.lock().unwrap_or_else(|e| e.into_inner()) {
            updater.shutdown()?;
        }
        Ok(())
    }
}

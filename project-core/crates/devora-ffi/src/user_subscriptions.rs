//! The user's own subscriptions (`devora_core::user_subscriptions`): subscribing, removing, reading them with their
//! health, and the events that say when they changed. They report into the user inbox, so they start with it and are
//! unavailable, saying why, when it couldn't be opened.
use crate::inbox::InboxWording;
use crate::{CoreError, DevoraCore};
use devora_core::inbox::{self, Inbox};
use devora_core::state::{InboxSummary, Subscription};
use devora_core::user_subscriptions::{UserSource, UserSubscriptions, UserSubscriptionsEvent};
use std::sync::Arc;

#[uniffi::remote(Enum)]
pub enum UserSource {
    Command {
        command: String,
        every_seconds: Option<u64>,
        once: bool,
        structured: bool,
    },
    PullRequest {
        pull: String,
    },
    Timer {
        at_ms: u64,
    },
}

#[uniffi::remote(Enum)]
pub enum UserSubscriptionsEvent {
    Changed { summary: InboxSummary },
}

subscription! {
    /// The user's subscriptions' events: their summary at once, then after every change of them or of their health.
    UserSubscriptionsSubscription(Subscription<UserSubscriptionsEvent>) -> UserSubscriptionsEvent;
    next_batch:
        /// The events that came since the last batch, waiting for one; an empty batch once closed.
        ;
    close:
        /// Stops the events; a pending `next_batch` returns an empty batch.
        ;
}

/// Words the user's own subscriptions at `now_ms` (Unix ms), as `inbox_wording` words an agent's.
#[uniffi::export]
pub fn user_subscriptions_wording(inbox: Inbox, now_ms: u64) -> Result<InboxWording, CoreError> {
    let worded = inbox::user_wording(&inbox, now_ms);
    let summary = inbox.summary();
    Ok(InboxWording {
        statuses: worded.statuses,
        arrivals: worded.arrivals,
        widget: inbox::widget_label(&summary),
        attention: inbox::attention_label(&summary),
    })
}

impl DevoraCore {
    fn user_subscriptions(&self) -> Result<&UserSubscriptions, CoreError> {
        match &self.user_subscriptions {
            Some(subscriptions) => Ok(subscriptions),
            None => Err(match self.user_inbox() {
                Err(error) => error,
                Ok(_) => CoreError::from("the user's subscriptions couldn't start".to_owned()),
            }),
        }
    }
}

#[uniffi::export]
impl DevoraCore {
    /// Subscribes the user to `source`, its messages under `subject` in the profile at `profile_path` (as the inbox
    /// keys profiles); returns its number. The error says what to change in the form.
    pub async fn subscribe_user(
        &self,
        profile_path: String,
        subject: String,
        source: UserSource,
    ) -> Result<i64, CoreError> {
        Ok(self
            .user_subscriptions()?
            .subscribe(profile_path, subject, source)
            .await?)
    }

    /// Removes the user's subscription `id`, once its task has stopped; what it posted stays in the inbox.
    pub async fn remove_user_subscription(&self, id: i64) -> Result<(), CoreError> {
        Ok(self.user_subscriptions()?.remove(id).await?)
    }

    /// The user's subscriptions, each with its health (an `Inbox` whose queue is always empty).
    pub async fn list_user_subscriptions(&self) -> Result<Inbox, CoreError> {
        Ok(self.user_subscriptions()?.inbox().await?)
    }

    /// The user's subscriptions' events (`UserSubscriptionsEvent`), from their summary now on.
    pub fn subscribe_user_subscriptions(
        &self,
    ) -> Result<Arc<UserSubscriptionsSubscription>, CoreError> {
        Ok(Arc::new(UserSubscriptionsSubscription {
            inner: self.user_subscriptions()?.subscribe_events(),
        }))
    }
}

/// Starts the user's subscriptions on `inbox`: with the user's login-shell environment, or the app's own for a core
/// whose state is in memory and in this crate's tests, which must not run the user's interactive login shell (slow, and
/// different on every machine), as they never touch the login keychain.
pub(crate) fn start_user_subscriptions(
    inbox: &crate::user_inbox::Opened,
    in_memory: bool,
    log: &crate::log::AppLog,
) -> Option<UserSubscriptions> {
    let inbox = inbox.as_ref().ok()?.clone();
    let shared = log.shared();
    let environment = {
        let shared = shared.clone();
        async move {
            if in_memory || cfg!(test) {
                std::env::vars().collect()
            } else {
                devora_core::agents::user_environment(shared).await
            }
        }
    };
    UserSubscriptions::start(inbox, environment, shared)
        .map_err(|error| log.report(&format!("the user's subscriptions couldn't start: {error}")))
        .ok()
}

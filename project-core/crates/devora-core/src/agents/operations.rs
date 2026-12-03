use super::*;
use devora_app::log::Level;
use devora_state::{feed, Subscription};
use devora_workspace::creation::EventSink;
use devora_workspace::operation::{Ending, ShuttingDown};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CreationEvent {
    Step { label: String },
    Log { line: String },
    Done { name: String, path: String },
    Failed { message: String },
    Cancelled,
}

pub struct Creation {
    pub id: u64,
    pub events: Subscription<CreationEvent>,
}

impl Agents {
    pub fn create(
        &self,
        profile: PathBuf,
        form: CreationForm,
        launch_inputs: BTreeMap<String, String>,
        global_config: PathBuf,
    ) -> Result<Creation, String> {
        let (feed, events) = feed();
        let operation = {
            let inner = lock(&self.inner);
            if inner.closing {
                return Err("agents are shutting down".into());
            }
            inner
                .operations
                .start(move |event| {
                    feed.push(&[event]);
                })
                .map_err(|ShuttingDown| "agents are shutting down".to_string())?
        };
        let id = operation.id;
        let log = self.log.clone();
        self.runtime.spawn_blocking(move || {
            let progress = operation.sink();
            let sink: EventSink = Arc::new(move |event| {
                use devora_workspace::creation::CreationEvent as Progress;
                let event = match event {
                    Progress::Step { label } => CreationEvent::Step { label },
                    Progress::Log { line } => CreationEvent::Log { line },
                    _ => return,
                };
                progress(event);
            });
            let mut warnings = vec![];
            let ending = Space::create(
                &profile,
                form,
                launch_inputs,
                &global_config,
                &operation.handle,
                &sink,
                &mut warnings,
            );
            for warning in warnings {
                log.write(Level::Warn, &warning);
            }
            let last = match ending {
                Ending::Done(space) => {
                    let name = space.identity().name.clone();
                    let path = space.path().to_string_lossy().into_owned();
                    drop(space);
                    CreationEvent::Done { name, path }
                }
                Ending::Cancelled => CreationEvent::Cancelled,
                Ending::Failed(message) => {
                    log.report_error(&message);
                    CreationEvent::Failed { message }
                }
            };
            operation.end(last);
        });
        Ok(Creation { id, events })
    }

    pub fn cancel_creation(&self, id: u64) {
        lock(&self.inner).operations.cancel(id);
    }
}

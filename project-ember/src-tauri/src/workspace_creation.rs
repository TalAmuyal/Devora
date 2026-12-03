//! Ember's entry points for task creation, adding a repo and cloning one: each runs the core's work on a worker thread, surfaces warnings and a failure through the error banner (ADR-002), and ends with its terminal event.
//!
//! The work itself (worktrees, prepare-command, cancellation, rollback, streamed progress) lives in the core's `devora_core::workspace_creation`, and how an operation ends in `devora_core::workspace_operation`.

use std::sync::Arc;

use tauri::ipc::Channel;

use devora_core::workspace::CreatedWorkspace;
pub use devora_core::workspace_creation::CreationEvent;
use devora_core::workspace_creation::{CreationHandle, EventSink};
use devora_core::workspace_operation::Ending;
pub use devora_core::workspace_operation::Operations;

/// Registers an operation whose events go to `on_event` (a send that fails, the frontend gone, is dropped), runs `work` on a worker thread, reports its warnings and failure, and sends its last event.
/// Returns its id, for `cancel_workspace_creation`.
pub fn start(
    app: tauri::AppHandle,
    operations: &Arc<Operations>,
    on_event: Channel<CreationEvent>,
    work: impl FnOnce(&CreationHandle, &EventSink, &mut Vec<String>) -> Ending<CreatedWorkspace>
        + Send
        + 'static,
) -> Result<u32, String> {
    let operation = operations
        .start(move |event| {
            let _ = on_event.send(event);
        })
        .map_err(|_| "Devora is quitting".to_string())?;
    // The frontend's ids are u32; a process would need four billion operations to run out.
    let id = u32::try_from(operation.id).map_err(|_| "too many operations".to_string())?;
    std::thread::spawn(move || {
        let sink: EventSink = operation.sink();
        let mut warnings = Vec::new();
        let ending = work(&operation.handle, &sink, &mut warnings);
        for warning in &warnings {
            crate::logging::report_error(&app, warning);
        }
        if let Ending::Failed(message) = &ending {
            crate::logging::report_error(&app, message);
        }
        operation.end(CreationEvent::ending(ending));
    });
    Ok(id)
}

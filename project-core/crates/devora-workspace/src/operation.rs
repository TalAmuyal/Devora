//! How a cancellable operation ends (task creation, adding a repo, cloning one, creating an Agent Space), and the registry its host cancels it through.
//!
//! [`run`] is the one rule: a cancel wins over how the work ended, and its work is rolled back; a failure is rolled back only where the operation says so.
//! [`Operations`] holds the operations in flight by id, so a host can cancel one, or all of them as it shuts down; each one's [`Operation`] sends its progress until it ends, and nothing after its last event.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::creation::CreationHandle;

/// How an operation ended.
#[derive(Debug, PartialEq)]
pub enum Ending<T> {
    Done(T),
    /// Cancelled, and its work rolled back.
    Cancelled,
    Failed(String),
}

impl<T> Ending<T> {
    /// The ending of work that failed before it started, so had nothing to roll back.
    pub fn before_start(result: Result<T, String>) -> Self {
        result.map_or_else(Ending::Failed, Ending::Done)
    }

    /// Continues a done operation with `next`, whose failure fails it; a cancelled or failed one ends as it did.
    pub fn and_then<U>(self, next: impl FnOnce(T) -> Result<U, String>) -> Ending<U> {
        match self {
            Ending::Done(value) => Ending::before_start(next(value)),
            Ending::Cancelled => Ending::Cancelled,
            Ending::Failed(message) => Ending::Failed(message),
        }
    }
}

/// For tests, as `Result`'s.
impl<T> Ending<T> {
    pub fn unwrap(self) -> T {
        match self {
            Ending::Done(value) => value,
            Ending::Cancelled => panic!("expected Done, got Cancelled"),
            Ending::Failed(message) => panic!("expected Done, got Failed: {message}"),
        }
    }

    pub fn unwrap_err(self) -> String {
        match self {
            Ending::Failed(message) => message,
            Ending::Done(_) => panic!("expected Failed, got Done"),
            Ending::Cancelled => panic!("expected Failed, got Cancelled"),
        }
    }
}

/// What a body returns to stop at a cancel; [`run`] reads the cancel from the handle, so this is never shown.
pub const STOPPED: &str = "stopped by a cancel";

/// How long a quit waits for the operations in flight to roll back.
pub const QUIT_BOUND: Duration = Duration::from_secs(10);

/// What a failure (not a cancel) does to the operation's work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnFailure {
    RollBack,
    /// Left as it is, for the user to inspect.
    Keep,
}

/// Runs `body`, then ends it by the one rule: if `handle` was cancelled, whatever the body returned, its result is dropped and `rollback` undoes the work; a failure rolls back under [`OnFailure::RollBack`].
/// A rollback that fails turns the ending into a failure that says so.
///
/// The body stops at a cancel however it likes (an error is as good as any), since the handle, not the body's result, says it was cancelled.
pub fn run<T>(
    handle: &CreationHandle,
    body: impl FnOnce() -> Result<T, String>,
    rollback: impl FnOnce() -> Result<(), String>,
    on_failure: OnFailure,
) -> Ending<T> {
    let result = body();
    if handle.is_cancelled() {
        drop(result);
        return match rollback() {
            Ok(()) => Ending::Cancelled,
            Err(error) => Ending::Failed(format!("cancelled, but the rollback failed: {error}")),
        };
    }
    match result {
        Ok(value) => Ending::Done(value),
        Err(message) if on_failure == OnFailure::RollBack => match rollback() {
            Ok(()) => Ending::Failed(message),
            Err(error) => Ending::Failed(format!("{message}; the rollback failed: {error}")),
        },
        Err(message) => Ending::Failed(message),
    }
}

/// The operations in flight, by id: what cancels each, and whether new ones are still taken.
#[derive(Default)]
pub struct Operations {
    registry: Mutex<Registry>,
    /// Signalled each time an operation ends, for [`Operations::shut_down`].
    ended: Condvar,
}

#[derive(Default)]
struct Registry {
    running: BTreeMap<u64, CreationHandle>,
    last_id: u64,
    shutting_down: bool,
}

/// [`Operations::start`] refused: the host is shutting down.
#[derive(Debug, PartialEq, Eq)]
pub struct ShuttingDown;

impl Operations {
    fn registry(&self) -> MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers a new operation whose events go to `send`.
    pub fn start<E: 'static>(
        self: &Arc<Self>,
        send: impl Fn(E) + Send + Sync + 'static,
    ) -> Result<Operation<E>, ShuttingDown> {
        let mut registry = self.registry();
        if registry.shutting_down {
            return Err(ShuttingDown);
        }
        registry.last_id += 1;
        let id = registry.last_id;
        let handle = CreationHandle::new();
        registry.running.insert(id, handle.clone());
        Ok(Operation {
            id,
            handle,
            events: Arc::new(Events {
                send: Box::new(send),
                ended: Mutex::new(false),
            }),
            operations: self.clone(),
        })
    }

    /// Asks the operation to stop; one that has ended, or never existed, is left alone.
    pub fn cancel(&self, id: u64) {
        if let Some(handle) = self.registry().running.get(&id) {
            handle.request_cancel();
        }
    }

    /// Takes no new operations, cancels those in flight, and waits until each has ended (rolled back), for at most `bound` when given.
    /// Returns how many were still running when the wait ended.
    pub fn shut_down(&self, bound: Option<Duration>) -> usize {
        let deadline = bound.map(|bound| Instant::now() + bound);
        let mut registry = self.registry();
        registry.shutting_down = true;
        for handle in registry.running.values() {
            handle.request_cancel();
        }
        while !registry.running.is_empty() {
            registry = match deadline {
                None => self
                    .ended
                    .wait(registry)
                    .unwrap_or_else(PoisonError::into_inner),
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    self.ended
                        .wait_timeout(registry, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
            };
        }
        registry.running.len()
    }

    fn remove(&self, id: u64) {
        if self.registry().running.remove(&id).is_some() {
            self.ended.notify_all();
        }
    }
}

/// One operation in flight. Dropping it ends it in the registry, so an operation that panics doesn't hold up a shutdown.
pub struct Operation<E> {
    pub id: u64,
    pub handle: CreationHandle,
    events: Arc<Events<E>>,
    operations: Arc<Operations>,
}

struct Events<E> {
    send: Box<dyn Fn(E) + Send + Sync>,
    /// Held while sending, so no event goes out after the last one.
    ended: Mutex<bool>,
}

impl<E: 'static> Operation<E> {
    /// Where the operation's progress goes until it ends; after that (a killed process's last output lines), nowhere.
    pub fn sink(&self) -> Arc<dyn Fn(E) + Send + Sync> {
        let events = self.events.clone();
        Arc::new(move |event| {
            let ended = events.ended.lock().unwrap_or_else(PoisonError::into_inner);
            if !*ended {
                (events.send)(event);
            }
        })
    }

    /// Ends the operation: it leaves the registry, so a cancel no longer reaches it, then `last` is its last event.
    pub fn end(self, last: E) {
        self.operations.remove(self.id);
        let mut ended = self
            .events
            .ended
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *ended = true;
        (self.events.send)(last);
    }
}

impl<E> Drop for Operation<E> {
    fn drop(&mut self) {
        self.operations.remove(self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;

    fn cancelled() -> CreationHandle {
        let handle = CreationHandle::new();
        handle.request_cancel();
        handle
    }

    #[test]
    fn done_work_is_kept() {
        let rolled_back = Mutex::new(false);
        let ending = run(
            &CreationHandle::new(),
            || Ok(1),
            || {
                *rolled_back.lock().unwrap() = true;
                Ok(())
            },
            OnFailure::RollBack,
        );
        assert_eq!(ending, Ending::Done(1));
        assert!(!*rolled_back.lock().unwrap());
    }

    #[test]
    fn a_cancel_wins_over_how_the_body_ended_and_rolls_it_back() {
        for body in [Ok(()), Err("killed".to_string())] {
            for on_failure in [OnFailure::RollBack, OnFailure::Keep] {
                let rolled_back = Mutex::new(false);
                let ending = run(
                    &cancelled(),
                    || body.clone(),
                    || {
                        *rolled_back.lock().unwrap() = true;
                        Ok(())
                    },
                    on_failure,
                );
                assert_eq!(ending, Ending::Cancelled);
                assert!(*rolled_back.lock().unwrap());
            }
        }
    }

    #[test]
    fn a_cancel_whose_rollback_fails_ends_as_a_failure_that_says_so() {
        let ending = run(
            &cancelled(),
            || Ok(()),
            || Err("directory busy".into()),
            OnFailure::Keep,
        );
        assert_eq!(
            ending,
            Ending::Failed("cancelled, but the rollback failed: directory busy".into())
        );
    }

    #[test]
    fn the_result_is_dropped_before_the_rollback_runs() {
        struct Held<'a>(&'a Mutex<bool>);
        impl Drop for Held<'_> {
            fn drop(&mut self) {
                *self.0.lock().unwrap() = false;
            }
        }
        let held = Mutex::new(true);
        let ending = run(
            &cancelled(),
            || Ok(Held(&held)),
            || match *held.lock().unwrap() {
                true => Err("still held".into()),
                false => Ok(()),
            },
            OnFailure::Keep,
        );
        assert!(matches!(ending, Ending::Cancelled));
    }

    #[test]
    fn a_failure_rolls_back_only_where_the_operation_says_so() {
        let rolled_back = Mutex::new(0);
        let roll_back = || {
            *rolled_back.lock().unwrap() += 1;
            Ok(())
        };
        let kept = run::<()>(
            &CreationHandle::new(),
            || Err("fetch failed".into()),
            roll_back,
            OnFailure::Keep,
        );
        assert_eq!(kept, Ending::Failed("fetch failed".into()));
        assert_eq!(*rolled_back.lock().unwrap(), 0);

        let undone = run::<()>(
            &CreationHandle::new(),
            || Err("fetch failed".into()),
            roll_back,
            OnFailure::RollBack,
        );
        assert_eq!(undone, Ending::Failed("fetch failed".into()));
        assert_eq!(*rolled_back.lock().unwrap(), 1);
    }

    #[test]
    fn a_failure_whose_rollback_fails_says_both() {
        let ending = run::<()>(
            &CreationHandle::new(),
            || Err("fetch failed".into()),
            || Err("directory busy".into()),
            OnFailure::RollBack,
        );
        assert_eq!(
            ending,
            Ending::Failed("fetch failed; the rollback failed: directory busy".into())
        );
    }

    fn collecting() -> (
        Arc<Mutex<Vec<&'static str>>>,
        impl Fn(&'static str) + Send + Sync,
    ) {
        let sent = Arc::new(Mutex::new(vec![]));
        let into = sent.clone();
        (sent, move |event| into.lock().unwrap().push(event))
    }

    #[test]
    fn nothing_is_sent_after_the_last_event() {
        let operations = Arc::new(Operations::default());
        let (sent, send) = collecting();
        let operation = operations.start(send).unwrap();
        let sink = operation.sink();

        sink("step");
        operation.end("done");
        sink("a killed process's last line");

        assert_eq!(*sent.lock().unwrap(), ["step", "done"]);
    }

    #[test]
    fn a_cancel_reaches_a_running_operation_and_not_an_ended_one() {
        let operations = Arc::new(Operations::default());
        let first = operations.start(|_: ()| {}).unwrap();
        let second = operations.start(|_: ()| {}).unwrap();
        let (first_id, first_handle, second_id) = (first.id, first.handle.clone(), second.id);
        first.end(());

        operations.cancel(first_id);
        operations.cancel(second_id);

        assert!(!first_handle.is_cancelled());
        assert!(second.handle.is_cancelled());
    }

    #[test]
    fn shutting_down_cancels_each_operation_waits_for_it_and_takes_no_new_one() {
        let operations = Arc::new(Operations::default());
        let operation = operations.start(|_: ()| {}).unwrap();
        let (rolled_back, rolling_back) = mpsc::channel();
        let worker = thread::spawn(move || {
            while !operation.handle.is_cancelled() {
                thread::sleep(Duration::from_millis(5));
            }
            thread::sleep(Duration::from_millis(50));
            rolled_back.send(()).unwrap();
            operation.end(());
        });

        assert_eq!(operations.shut_down(None), 0);

        assert_eq!(rolling_back.try_recv(), Ok(()));
        assert!(matches!(operations.start(|_: ()| {}), Err(ShuttingDown)));
        worker.join().unwrap();
    }

    #[test]
    fn an_operation_dropped_without_ending_does_not_hold_up_a_shutdown() {
        let operations = Arc::new(Operations::default());
        let operation = operations.start(|_: ()| {}).unwrap();
        drop(operation);

        assert_eq!(operations.shut_down(None), 0);
    }

    #[test]
    fn a_bounded_shutdown_gives_up_on_an_operation_that_outlasts_it() {
        let operations = Arc::new(Operations::default());
        let _stuck = operations.start(|_: ()| {}).unwrap();

        assert_eq!(operations.shut_down(Some(Duration::from_millis(50))), 1);
    }
}

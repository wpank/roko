//! Work a prompt starts and does not wait for, owned by the server.
//!
//! After a turn, ACP hands the turn's episode to roko-neuro's distillation
//! and, when `[learning.dreams] trigger_on_acp_episodes` is on, may start a
//! dream. Both call a model and can run for minutes, so the prompt answers
//! the editor without waiting for them. Their tasks are not detached: each
//! goes into the [`BackgroundWork`] its session carries, which is the
//! server's (`SessionManager` gives every session it holds the same one).
//! When the editor closes stdin, the server waits for that work, up to a
//! bound, before it returns, and aborts and logs whatever is still running
//! then. Without it the process exit would cut a distillation off in its
//! model call, its knowledge-store write or its spend record, without a
//! trace.
//!
//! The prompt's own learning records (episode, efficiency row, experiment
//! receipt) are written before the prompt returns, so they are not here.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::task::JoinHandle;
use tracing::{debug, warn};

/// How long the server waits, once stdin closes, for the background work its
/// prompts started.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(30);

/// The running tasks of the work prompts started and did not wait for.
/// Clones share the set.
#[derive(Clone, Debug, Default)]
pub struct BackgroundWork {
    tasks: Arc<Mutex<Vec<BackgroundTask>>>,
}

/// One task of [`BackgroundWork`], with what it does, for the log.
#[derive(Debug)]
struct BackgroundTask {
    what: &'static str,
    handle: JoinHandle<()>,
}

/// What [`BackgroundWork::finish`] saw.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Finished {
    /// Tasks that ended within the bound.
    pub completed: usize,
    /// What the tasks still running at the bound did; they were aborted.
    pub cut_off: Vec<&'static str>,
}

impl BackgroundWork {
    /// An empty set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep `handle`, the task of work described as `what` (such as
    /// `"episode distillation"`), until [`Self::finish`]. Tasks that already
    /// ended are dropped from the set first, so it holds only running ones.
    pub fn track(&self, what: &'static str, handle: JoinHandle<()>) {
        let mut tasks = self.lock();
        tasks.retain(|task| !task.handle.is_finished());
        tasks.push(BackgroundTask { what, handle });
    }

    /// How many tracked tasks are still running.
    #[must_use]
    pub fn running(&self) -> usize {
        self.lock()
            .iter()
            .filter(|task| !task.handle.is_finished())
            .count()
    }

    /// Wait up to `grace` for every task tracked so far to end. A task still
    /// running then is aborted, and logged as cut off. A task that panicked
    /// is logged and counted as ended.
    pub async fn finish(&self, grace: Duration) -> Finished {
        let tasks = std::mem::take(&mut *self.lock());
        let deadline = tokio::time::Instant::now() + grace;
        let mut finished = Finished::default();
        for BackgroundTask { what, mut handle } in tasks {
            match tokio::time::timeout_at(deadline, &mut handle).await {
                Ok(Ok(())) => finished.completed += 1,
                Ok(Err(error)) => {
                    warn!(what, %error, "background work ended abnormally");
                    finished.completed += 1;
                }
                Err(_) => {
                    handle.abort();
                    finished.cut_off.push(what);
                }
            }
        }
        if finished.cut_off.is_empty() {
            debug!(completed = finished.completed, "background work finished");
        } else {
            warn!(
                completed = finished.completed,
                cut_off = ?finished.cut_off,
                grace_secs = grace.as_secs(),
                "background work still running at shutdown was cut off"
            );
        }
        finished
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<BackgroundTask>> {
        self.tasks.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::Notify;

    /// `finish` waits for a tracked task that is still running, and reports
    /// it as completed once it ends.
    #[tokio::test]
    async fn finish_waits_for_running_work() {
        let work = BackgroundWork::new();
        let release = Arc::new(Notify::new());
        let done = Arc::new(AtomicBool::new(false));
        let handle = tokio::spawn({
            let (release, done) = (Arc::clone(&release), Arc::clone(&done));
            async move {
                release.notified().await;
                done.store(true, Ordering::SeqCst);
            }
        });
        work.track("held work", handle);
        assert_eq!(work.running(), 1);

        let finishing = tokio::spawn({
            let work = work.clone();
            async move { work.finish(Duration::from_secs(10)).await }
        });
        tokio::task::yield_now().await;
        assert!(!finishing.is_finished(), "finish returned while work ran");
        release.notify_one();

        let finished = finishing.await.expect("finish");
        assert!(done.load(Ordering::SeqCst), "the work ran to its end");
        assert_eq!(
            finished,
            Finished {
                completed: 1,
                cut_off: Vec::new()
            }
        );
        assert_eq!(work.running(), 0);
    }

    /// Work still running at the bound is aborted and named as cut off.
    #[tokio::test]
    async fn finish_cuts_off_work_past_the_bound() {
        let work = BackgroundWork::new();
        let handle = tokio::spawn(std::future::pending::<()>());
        let abort = handle.abort_handle();
        work.track("stuck work", handle);

        let finished = work.finish(Duration::from_millis(20)).await;

        assert_eq!(finished.cut_off, vec!["stuck work"]);
        assert_eq!(finished.completed, 0);
        for _ in 0..100 {
            if abort.is_finished() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(abort.is_finished(), "the stuck task was aborted");
    }

    /// Tasks that ended are dropped when the next one is tracked.
    #[tokio::test]
    async fn tracking_drops_ended_tasks() {
        let work = BackgroundWork::new();
        let ended = tokio::spawn(async {});
        while !ended.is_finished() {
            tokio::task::yield_now().await;
        }
        work.track("ended", ended);
        work.track("running", tokio::spawn(std::future::pending::<()>()));

        assert_eq!(work.lock().len(), 1);
        assert_eq!(work.finish(Duration::ZERO).await.cut_off, vec!["running"]);
    }
}

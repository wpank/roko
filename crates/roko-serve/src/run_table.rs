//! Serve's runs: one table of the work serve started, and of the runs waiting to start
//! (gap-52efa3).
//!
//! A run is a prompt run (`POST /api/run`, MCP `run_prompt`, or an agent's chat reply), a plan
//! run (`POST /api/plans/{id}/execute`, `POST /api/plans/execute`, MCP `plan_run`) or an
//! operation: a plan write (`POST /api/plans/generate`, a revision, MCP `plan_generate`) or a plan
//! chat. [`RunTable`] keeps each under its key with the runs that wait for the workspace's one
//! plan executor (decision 9105), behind one lock (`AppState::runs`). A start, a queue, a status
//! read and the one cancel (`routes::cancel::cancel_run`) all see the same table, so there is no
//! order of locks to keep between kinds of run.
//!
//! Keys: a prompt run and an operation go under their id; a plan run under its plan's id, or a
//! plan set's under its run id, so the plan routes find a run by the plan it runs. A plan id is a
//! slug and every other key a UUID, so the two never meet. [`RunTable::find`] resolves any id a
//! client holds (a key, a plan run's id, a member plan's id, a queued run's id) to what it names.
//!
//! [`RunTable::spawn`] starts a run's task while its caller holds the table's write lock, and
//! puts the run in before the lock is released. A task records how its run ended through the same
//! lock, so it cannot record an end before its run is in the table: no caller needs a start
//! barrier.
//!
//! Every run, whatever its kind, says how it stands in one vocabulary: a [`RunStatus`], whose
//! [`RunState`] is the word every status route reports, with its result, its error and when it
//! ended beside (find-98b6e4). The kinds differ only in what they hold beside it.
//!
//! A run that can be stopped (a plan run, a gated prompt run) holds a child of the server's
//! cancel token, so the server's shutdown stops every one of them, and waits for the ones
//! [`RunTable::runs_to_settle`] lists (ASYNC-01).
//!
//! [`RunStatus`]: crate::state::RunStatus
//! [`RunState`]: crate::state::RunState

use std::collections::{HashMap, VecDeque};
use std::future::Future;

use tokio::task::JoinHandle;

use crate::state::{
    FINISHED_PLAN_RUN_RETENTION_SECS, OperationHandle, PlanHandle, QueuedRun, RunHandle,
};

/// One run of the [`RunTable`], by its kind.
pub enum Run {
    /// A prompt run: a gated one-task plan, or an agent's chat reply.
    Prompt(RunHandle),
    /// A plan run or a plan-set run.
    Plan(PlanHandle),
    /// A background operation: a plan write or a plan chat.
    Operation(OperationHandle),
}

impl Run {
    /// The task driving the run.
    fn task(&self) -> &JoinHandle<()> {
        match self {
            Self::Prompt(run) => &run.handle,
            Self::Plan(run) => &run.handle,
            Self::Operation(run) => &run.handle,
        }
    }
}

/// What an id a client holds names in the [`RunTable`] ([`RunTable::find`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// A prompt run.
    Prompt,
    /// A plan run that is still going.
    LivePlan,
    /// A plan run that has ended, kept so its status still answers (G43).
    EndedPlan,
    /// An operation.
    Operation,
    /// A prompt run waiting in the queue.
    QueuedPrompt,
    /// A plan run waiting in the queue.
    QueuedPlan,
}

/// Every run serve holds, by key, and the runs waiting for the workspace's plan executor, oldest
/// first (decision 9105).
#[derive(Default)]
pub struct RunTable {
    runs: HashMap<String, Run>,
    queue: VecDeque<QueuedRun>,
}

impl RunTable {
    /// Start `task` and put the run `entry` makes of its handle under `key`, replacing a run
    /// that had the key. The caller holds the table's write lock, so `task` cannot record how its
    /// run ended before the run is in the table.
    pub fn spawn<F>(&mut self, key: String, task: F, entry: impl FnOnce(JoinHandle<()>) -> Run)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let handle = tokio::spawn(task);
        self.runs.insert(key, entry(handle));
    }

    /// Put `run` under `key`, replacing a run that had it.
    pub fn insert(&mut self, key: String, run: Run) {
        self.runs.insert(key, run);
    }

    /// What `id` names: the run under it as a key, a plan run whose run id or member plan is
    /// `id` (the live one, else the newest that ended), or a queued run. `None` when nothing
    /// does.
    #[must_use]
    pub fn find(&self, id: &str) -> Option<Found> {
        match self.runs.get(id) {
            Some(Run::Prompt(_)) => return Some(Found::Prompt),
            Some(Run::Operation(_)) => return Some(Found::Operation),
            Some(Run::Plan(_)) | None => {}
        }
        if self.live_plan_for(id).is_some() {
            return Some(Found::LivePlan);
        }
        if let Some(queued) = self.queue.iter().find(|queued| queued.names(id)) {
            return Some(match queued {
                QueuedRun::Prompt(_) => Found::QueuedPrompt,
                QueuedRun::Plan(_) => Found::QueuedPlan,
            });
        }
        self.ended_plan_for(id).map(|_| Found::EndedPlan)
    }

    /// The prompt run with id `id`.
    #[must_use]
    pub fn prompt(&self, id: &str) -> Option<&RunHandle> {
        match self.runs.get(id) {
            Some(Run::Prompt(run)) => Some(run),
            _ => None,
        }
    }

    /// The prompt run with id `id`, to change.
    pub fn prompt_mut(&mut self, id: &str) -> Option<&mut RunHandle> {
        match self.runs.get_mut(id) {
            Some(Run::Prompt(run)) => Some(run),
            _ => None,
        }
    }

    /// Every prompt run.
    pub fn prompts(&self) -> impl Iterator<Item = &RunHandle> {
        self.runs.values().filter_map(|run| match run {
            Run::Prompt(run) => Some(run),
            _ => None,
        })
    }

    /// The plan run under `key`.
    #[must_use]
    pub fn plan(&self, key: &str) -> Option<&PlanHandle> {
        match self.runs.get(key) {
            Some(Run::Plan(run)) => Some(run),
            _ => None,
        }
    }

    /// The plan run under `key`, to change.
    pub fn plan_mut(&mut self, key: &str) -> Option<&mut PlanHandle> {
        match self.runs.get_mut(key) {
            Some(Run::Plan(run)) => Some(run),
            _ => None,
        }
    }

    /// Every plan run, with its key.
    pub fn plans(&self) -> impl Iterator<Item = (&str, &PlanHandle)> {
        self.runs.iter().filter_map(|(key, run)| match run {
            Run::Plan(run) => Some((key.as_str(), run)),
            _ => None,
        })
    }

    /// The key of the live plan run `id` names: its key, its run id or one of its member plans.
    #[must_use]
    pub fn live_plan_for(&self, id: &str) -> Option<String> {
        self.plans()
            .find(|(key, run)| run.is_live() && run.is_named(key, id))
            .map(|(key, _)| key.to_string())
    }

    /// The key of the newest plan run `id` names that has ended, kept so its status still
    /// answers (G43).
    #[must_use]
    pub fn ended_plan_for(&self, id: &str) -> Option<String> {
        self.plans()
            .filter(|(key, run)| !run.is_live() && run.is_named(key, id))
            .max_by_key(|(_, run)| run.status.ended_at)
            .map(|(key, _)| key.to_string())
    }

    /// The operation with id `id`.
    #[must_use]
    pub fn operation(&self, id: &str) -> Option<&OperationHandle> {
        match self.runs.get(id) {
            Some(Run::Operation(run)) => Some(run),
            _ => None,
        }
    }

    /// The operation with id `id`, to change.
    pub fn operation_mut(&mut self, id: &str) -> Option<&mut OperationHandle> {
        match self.runs.get_mut(id) {
            Some(Run::Operation(run)) => Some(run),
            _ => None,
        }
    }

    /// Every operation.
    pub fn operations(&self) -> impl Iterator<Item = &OperationHandle> {
        self.runs.values().filter_map(|run| match run {
            Run::Operation(run) => Some(run),
            _ => None,
        })
    }

    /// Put `run` at the back of the queue.
    pub fn enqueue(&mut self, run: QueuedRun) {
        self.queue.push_back(run);
    }

    /// How many runs wait in the queue.
    #[must_use]
    pub fn queued(&self) -> usize {
        self.queue.len()
    }

    /// The runs waiting in the queue, oldest first.
    pub fn queue(&self) -> impl Iterator<Item = &QueuedRun> {
        self.queue.iter()
    }

    /// Run `run_id`'s place in the queue, 1 being next. `None` when no queued run has that id.
    #[must_use]
    pub fn queue_position(&self, run_id: &str) -> Option<usize> {
        self.queue
            .iter()
            .position(|queued| queued.run_id() == run_id)
            .map(|index| index + 1)
    }

    /// Take the oldest waiting run off the queue.
    pub fn pop_queued(&mut self) -> Option<QueuedRun> {
        self.queue.pop_front()
    }

    /// Take the first queued run `matches` picks off the queue.
    pub fn take_queued(&mut self, matches: impl Fn(&QueuedRun) -> bool) -> Option<QueuedRun> {
        let index = self.queue.iter().position(matches)?;
        self.queue.remove(index)
    }

    /// Drop the runs whose task has ended, but keep a plan run that ended within
    /// [`FINISHED_PLAN_RUN_RETENTION_SECS`] of `now`, so its status route still reports how it
    /// ended (G43). A finished operation's status outlives its entry in the kept record of
    /// finished operations (bug-a0f01e).
    pub fn collect_ended(&mut self, now: chrono::DateTime<chrono::Utc>) {
        self.runs.retain(|_, run| match run {
            Run::Plan(plan) => {
                plan.is_live()
                    || plan.status.ended_at.is_some_and(|ended_at| {
                        now.signed_duration_since(ended_at).num_seconds()
                            < FINISHED_PLAN_RUN_RETENTION_SECS
                    })
            }
            Run::Prompt(_) | Run::Operation(_) => !run.task().is_finished(),
        });
    }

    /// The ids of the runs a shutdown waits for (ASYNC-01): the plan runs and
    /// gated prompt runs whose task has not ended. Their work runs on a
    /// blocking thread until their cancel token, a child of the server's,
    /// stops it, and the process cannot end while it goes on. An agent's chat
    /// reply and an operation run on the server's runtime and end with it.
    #[must_use]
    pub fn runs_to_settle(&self) -> Vec<String> {
        self.runs
            .values()
            .filter_map(|run| match run {
                Run::Plan(plan) if !plan.handle.is_finished() => Some(plan.id.clone()),
                Run::Prompt(prompt) if prompt.cancel.is_some() && !prompt.handle.is_finished() => {
                    Some(prompt.id.clone())
                }
                _ => None,
            })
            .collect()
    }

    /// Take the run under `key` out of the table.
    #[cfg(test)]
    pub fn remove(&mut self, key: &str) -> Option<Run> {
        self.runs.remove(key)
    }

    /// Whether the table holds no run and no queued run.
    #[cfg(test)]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty() && self.queue.is_empty()
    }
}

//! What one task's run knows between its tries.
//!
//! roko-graph's task cell calls [`GraphTaskDispatcher::dispatch`] once per try
//! and owns the retry loop; the dispatcher lives for the whole plan run and
//! carries what one try of a task leaves for the next. That is one
//! [`TaskRunState`] per task, keyed by [`TaskRunKey`], in one map behind one
//! lock ([`TaskRuns`]), so what "a task between tries" knows reads in one
//! place, and a new incident adds a field here rather than another map.
//!
//! The lock is held for short synchronous reads and writes only, never across
//! an `.await`: the closure accessors make that impossible. Sibling tasks'
//! tries touch their own states under it at once, and each operation is a few
//! field reads or writes.
//!
//! What stays outside: state with its own type and persistence (the gate
//! feedback, [`super::retry_feedback::RetryFeedbackBook`], which a resumed run
//! reads back; the best tries; the diff bases; the baselines; the verify
//! depths), the per-task spend ledger, and the plan- and run-level books.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::path::PathBuf;

use roko_graph::cells::TaskExecutionSpec;

use super::blocked::BlockedHandBacks;
use super::ladder::{InfraRun, TryReason};
use super::turn_policy::{TurnCapRetry, timeout_resume_note, turn_cap_resume_note};
use crate::task_parser::TaskDef;

/// Which task of which plan a [`TaskRunState`] belongs to. It prints as
/// `plan/task`, the string the run's other per-task books (the spend ledger,
/// the best tries, the diff bases) and its persisted files key by.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct TaskRunKey {
    pub(super) plan_id: String,
    pub(super) task_id: String,
}

impl TaskRunKey {
    /// Task `task_id` of plan `plan_id`.
    pub(super) fn new(plan_id: &str, task_id: &str) -> Self {
        Self {
            plan_id: plan_id.to_string(),
            task_id: task_id.to_string(),
        }
    }

    /// `task` of `spec`'s plan.
    pub(super) fn of(spec: &TaskExecutionSpec, task: &TaskDef) -> Self {
        Self::new(&spec.plan_id, &task.id)
    }
}

impl fmt::Display for TaskRunKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.plan_id, self.task_id)
    }
}

/// What a task's last try left its next try's prompt. A try that stopped at
/// one of its limits with its work on disk is resumed, never rerun under the
/// same limit. Each note waits until the next try takes it, at the point that
/// try needs it (the turn cap before the try is routed, the timeout once its
/// prompt is planned, the stop as its prompt is written), and a later note of
/// one kind replaces an earlier one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ResumeNotes {
    /// The turn cap the last try stopped at, and the turns it ran; kept with
    /// the run's retry state too, so a resumed run raises the cap
    /// (gap-34b2ed).
    pub(super) turn_cap: Option<TurnCapRetry>,
    /// The timeout, in ms, the last try ran out of; kept with the run's retry
    /// state too, so a resumed run escalates from it (gap-6f77a3).
    pub(super) timeout_ms: Option<u64>,
    /// Why the last try stopped at another of its limits: its rung's spend
    /// or time, the plan's budget (gap-3e770b, bug-f0007b), or its model's
    /// output limit (bug-f6b99f).
    pub(super) stop: Option<String>,
}

impl ResumeNotes {
    /// The prompt sections the notes a try took give it, in a fixed order
    /// (the turn cap, the timeout, the stop); `max_turns` and `timeout_ms`
    /// are the try's own.
    pub(super) fn prompt_sections(&self, max_turns: u32, timeout_ms: u64) -> String {
        let mut sections = String::new();
        if let Some(previous) = self.turn_cap {
            sections.push_str(&turn_cap_resume_note(previous, max_turns));
        }
        if let Some(previous_ms) = self.timeout_ms {
            sections.push_str(&timeout_resume_note(previous_ms, timeout_ms));
        }
        if let Some(reason) = &self.stop {
            sections.push_str(&stop_resume_note(reason));
        }
        sections
    }
}

/// The prompt section of a try whose last try stopped for `reason` at one of
/// its limits other than its turns or its time.
fn stop_resume_note(reason: &str) -> String {
    format!(
        "\n\n# Resuming a partially completed task\n\n\
         Your previous attempt at this task was stopped: {reason}. Its edits are still in the \
         working tree. Inspect the current state of the files in scope (for example with \
         `git diff`), keep what is already correct, and continue from there instead of \
         starting over.\n",
        reason = reason.trim_end_matches('.'),
    )
}

/// What one task's run knows between its tries, in this process.
#[derive(Debug, Default)]
pub(super) struct TaskRunState {
    /// The task's checkout generation: its worktree is the workspace attempt
    /// `(plan, task, generation)`
    /// ([`GraphTaskDispatcher::worktree_generation`]).
    pub(super) worktree_generation: u32,
    /// Dispatch attempts this process opened
    /// ([`GraphTaskDispatcher::open_attempt`]), from which
    /// [`GraphTaskDispatcher::attempt_in_run`] counts the Graph engine's
    /// retries.
    pub(super) attempts_started: u32,
    /// What the last try left the next try's prompt.
    pub(super) resume: ResumeNotes,
    /// A failed whole-plan check was just handed back to the task
    /// ([`GraphTaskDispatcher::hand_back`], find-5bcba7). Its next attempt
    /// starts a new chain: the pre-verify screen judges what it changed from
    /// the tree it started on, even in a shared working tree whose base that
    /// attempt took itself.
    pub(super) handed_back: bool,
    /// The pre-verify screen saw the last try had changed nothing since the
    /// task's base ([`GraphTaskDispatcher::changed_nothing`]): a hand-back's
    /// try is not retried after one (bug-fc05a3).
    pub(super) unchanged_try: bool,
    /// The hand-backs the task's tries got for blockers in other tasks'
    /// files (bug-3b3bb6): its next tries run widened by them
    /// ([`super::blocked::blocked_task`]).
    pub(super) blocked: BlockedHandBacks,
    /// The last try was handed back for a blocker in another task's file: it
    /// does not count on its rung (bug-3b3bb6).
    pub(super) uncounted_try: bool,
    /// The checkout of the task's latest accepted attempt, with the order it
    /// was accepted in among the run's tasks: a task that depends on it warms
    /// its build trees from there (gap-b6b7a1).
    pub(super) accepted_checkout: Option<(u64, PathBuf)>,
    /// The ladder step of the task's last routed try (gap-aaaaae).
    pub(super) last_step: Option<u32>,
    /// The task's run of infra-blamed failures of one class on one rung
    /// (bug-9b65dc).
    pub(super) infra_run: Option<InfraRun>,
    /// The paths of the person's checkout that changed while the task's
    /// checks ran, for the end of the plan run (bug-b7d9ad); `None` until a
    /// change is reported.
    pub(super) checkout_writes: Option<BTreeSet<String>>,
    /// Why the gaming screen left the task `unverified`, while its last
    /// settled try stands so, for the end of the plan run (find-2ba86d,
    /// gap-0af587).
    pub(super) gaming_flag: Option<String>,
}

/// Every task's [`TaskRunState`], and why each routed, unsettled try runs
/// where it does, behind one lock.
#[derive(Debug, Default)]
pub(super) struct TaskRuns {
    inner: parking_lot::Mutex<TaskRunsInner>,
}

#[derive(Debug, Default)]
struct TaskRunsInner {
    tasks: HashMap<TaskRunKey, TaskRunState>,
    /// Why each routed try not yet settled runs where it does, by attempt key
    /// (gap-aaaaae); routing records it and settlement takes it.
    try_reasons: HashMap<String, TryReason>,
}

impl TaskRuns {
    /// `f` over the state of `key`'s task, a fresh one when it has none yet.
    pub(super) fn with<R>(&self, key: &TaskRunKey, f: impl FnOnce(&mut TaskRunState) -> R) -> R {
        let mut inner = self.inner.lock();
        if let Some(state) = inner.tasks.get_mut(key) {
            return f(state);
        }
        f(inner.tasks.entry(key.clone()).or_default())
    }

    /// `f` over every task's state, for what one task reads of the others.
    pub(super) fn all<R>(&self, f: impl FnOnce(&mut HashMap<TaskRunKey, TaskRunState>) -> R) -> R {
        f(&mut self.inner.lock().tasks)
    }

    /// Note why the try keyed `attempt_key` runs where it does.
    pub(super) fn note_try_reason(&self, attempt_key: String, reason: TryReason) {
        self.inner.lock().try_reasons.insert(attempt_key, reason);
    }

    /// Why the try keyed `attempt_key` runs where it does, as routing noted
    /// it; `None` before it is routed and once it is settled.
    pub(super) fn try_reason(&self, attempt_key: &str) -> Option<TryReason> {
        self.inner.lock().try_reasons.get(attempt_key).copied()
    }

    /// Why the try keyed `attempt_key` ran where it did, which its
    /// settlement takes.
    pub(super) fn take_try_reason(&self, attempt_key: &str) -> Option<TryReason> {
        self.inner.lock().try_reasons.remove(attempt_key)
    }

    /// One value of each task of plan `plan_id` that `pick` finds one in, by
    /// task id.
    pub(super) fn by_task<T>(
        &self,
        plan_id: &str,
        pick: impl Fn(&TaskRunState) -> Option<T>,
    ) -> BTreeMap<String, T> {
        self.inner
            .lock()
            .tasks
            .iter()
            .filter(|(key, _)| key.plan_id == plan_id)
            .filter_map(|(key, state)| pick(state).map(|value| (key.task_id.clone(), value)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_run_key_prints_as_plan_slash_task() {
        assert_eq!(TaskRunKey::new("plan-a", "T1").to_string(), "plan-a/T1");
    }

    /// The notes a try took reach its prompt in one order whatever order
    /// they were kept in, each section as the note's own text says it.
    #[test]
    fn resume_notes_reach_the_prompt_turn_cap_then_timeout_then_stop() {
        let turn_cap = TurnCapRetry {
            cap: 20,
            num_turns: Some(20),
        };
        let notes = ResumeNotes {
            stop: Some("its rung's spend allowance ran out.".to_string()),
            timeout_ms: Some(600_000),
            turn_cap: Some(turn_cap),
        };

        let sections = notes.prompt_sections(30, 900_000);

        let expected = [
            turn_cap_resume_note(turn_cap, 30),
            timeout_resume_note(600_000, 900_000),
            stop_resume_note("its rung's spend allowance ran out."),
        ]
        .concat();
        assert_eq!(sections, expected);
        assert!(
            sections.contains("was stopped: its rung's spend allowance ran out. Its edits"),
            "{sections}"
        );
        assert_eq!(ResumeNotes::default().prompt_sections(30, 900_000), "");
    }

    /// Plan-wide reads see only the plan's tasks, by task id.
    #[test]
    fn by_task_reads_one_plan_in_task_order() {
        let runs = TaskRuns::default();
        for (plan, task, flag) in [("p", "T2", "b"), ("p", "T1", "a"), ("q", "T1", "c")] {
            runs.with(&TaskRunKey::new(plan, task), |state| {
                state.gaming_flag = Some(flag.to_string());
            });
        }
        runs.with(&TaskRunKey::new("p", "T3"), |_| ());

        let flags = runs.by_task("p", |state| state.gaming_flag.clone());

        assert_eq!(
            flags.into_iter().collect::<Vec<_>>(),
            [
                ("T1".to_string(), "a".to_string()),
                ("T2".to_string(), "b".to_string())
            ]
        );
    }
}

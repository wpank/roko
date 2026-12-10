//! Gate feedback carried from a failed verify to a task's next attempt.
//!
//! A failed verify leaves [`GateFeedback`] (the failing steps' output and a
//! cheap model's diagnosis) for the task's next attempt prompt. The book keeps
//! it per plan in `retry-feedback.json` beside the plan's Graph checkpoint,
//! rewritten atomically on every change, so it outlives the process: the
//! attempt a `--resume-plan` run starts, after an interrupt or after the retry
//! budget ran out, still gets it. A passing verify clears it. Feedback left
//! under another checkpoint run (`--fresh` starts one) is ignored.
//!
//! Attempt numbers count a task's dispatches from 0. Within a process they
//! follow the Graph engine's retry counter (attempt `k` is retry `k` of the
//! task's `max_retries`, whatever failed before it); a resumed run continues
//! from the attempt the persisted feedback was left for.
//!
//! The same file keeps each task's [`LadderStanding`] (gap-460230): the rungs
//! it climbed on the model ladder and its agent-blamed failures on the
//! current rung, so a resumed run routes where the last one stopped. It also
//! keeps each task's spend and a turn-cap retry its next attempt is owed
//! (gap-34b2ed), so a resumed run neither restarts the task's spend from zero
//! nor reruns a turn cap that already ran out, and the timeout of an attempt
//! that ran out of time (gap-6f77a3), so a resumed run escalates from it
//! rather than from the base timeout. And it keeps the verify steps each task
//! passed on its earlier attempts (gap-6dba88), so a step that passed before
//! and fails now reads as a regression in a resumed run too, and each task's
//! best try so far (gap-fefdf5), so a resumed run starts the task from it, not
//! from the last try's tree its kept checkout holds (gap-586507).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::turn_policy::TurnCapRetry;
use crate::dispatch::GateFeedback;

/// On-disk schema of `retry-feedback.json`.
const SCHEMA_VERSION: u32 = 1;

/// Feedback left for a task's next attempt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PendingFeedback {
    /// Attempt number of the dispatch that receives the feedback.
    pub(crate) next_attempt: u32,
    /// When the failed verify left it (RFC 3339).
    pub(crate) recorded_at: String,
    pub(crate) feedback: GateFeedback,
}

/// A task's standing on the model ladder (gap-460230): the rungs it climbed
/// above its start rung, and its agent-blamed failures on the current one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LadderStanding {
    /// Rungs climbed above the start rung.
    pub(crate) escalations: u32,
    /// Agent-blamed failures on the current rung.
    pub(crate) failures_on_rung: u32,
}

/// A task's best try so far (gap-fefdf5): the tree its checkout held after
/// its checks, with the verify steps it passed. A resumed run starts the task
/// from it (gap-586507).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BestTry {
    /// The try's ordinal, from 1.
    pub(crate) attempt: u32,
    /// The checkout's tree after the try.
    pub(crate) tree: String,
    /// The checkout the try ran in.
    pub(crate) workdir: PathBuf,
    /// The labels of the verify steps it passed.
    pub(crate) passed: Vec<String>,
    /// How far it got in the first verify step it failed (gap-54089d), which
    /// ranks it against a try that passed the same steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) progress: Option<StepProgress>,
}

/// How far a try got in the first verify step it failed, by that step's
/// runner's own summary lines (gap-54089d): the step, and the test cases and
/// assertions that passed in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StepProgress {
    /// The step's label.
    pub(crate) step: String,
    /// Test cases that passed in it.
    pub(crate) cases: u64,
    /// Assertions that passed in it; 0 where its runner counts none.
    pub(crate) assertions: u64,
}

/// `retry-feedback.json`: one plan's pending feedback and ladder standings,
/// keyed by task id.
#[derive(Debug, Serialize, Deserialize)]
struct RetryFeedbackFile {
    schema_version: u32,
    plan_id: String,
    /// Graph checkpoint run the feedback belongs to.
    run_id: String,
    tasks: BTreeMap<String, PendingFeedback>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    ladder: BTreeMap<String, LadderStanding>,
    /// Each task's spend over the run's attempts, in micro-USD.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    spend: BTreeMap<String, u64>,
    /// Tasks whose last attempt stopped at its turn cap.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    turn_caps: BTreeMap<String, TurnCapRetry>,
    /// Tasks whose last attempt ran out of time, with its timeout in ms.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    timeouts: BTreeMap<String, u64>,
    /// Identities of the verify steps each task passed on an earlier attempt
    /// ([`super::step_ratchet::step_identity`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    passed_steps: BTreeMap<String, BTreeSet<String>>,
    /// Each task's best try so far ([`BestTry`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    best_tries: BTreeMap<String, BestTry>,
}

/// What `retry-feedback.json` holds for one plan's checkpoint run, keyed by
/// task id.
#[derive(Debug, Default)]
struct KeptState {
    tasks: BTreeMap<String, PendingFeedback>,
    ladder: BTreeMap<String, LadderStanding>,
    spend: BTreeMap<String, u64>,
    turn_caps: BTreeMap<String, TurnCapRetry>,
    timeouts: BTreeMap<String, u64>,
    passed_steps: BTreeMap<String, BTreeSet<String>>,
    best_tries: BTreeMap<String, BestTry>,
}

/// A task's next dispatch: its attempt number and the feedback it starts with.
#[derive(Debug)]
pub(crate) struct NextAttempt {
    pub(crate) attempt: u32,
    pub(crate) feedback: Option<GateFeedback>,
}

/// `(plan_id, task_id)`.
type TaskKey = (String, String);

#[derive(Debug, Default)]
struct BookState {
    pending: HashMap<TaskKey, PendingFeedback>,
    /// Attempts earlier processes of a resumed run made.
    earlier_attempts: HashMap<TaskKey, u32>,
    /// Standings on the model ladder.
    ladder: HashMap<TaskKey, LadderStanding>,
    /// Spend over the run's attempts, in micro-USD.
    spend: HashMap<TaskKey, u64>,
    /// Turn-cap retries owed to next attempts.
    turn_caps: HashMap<TaskKey, TurnCapRetry>,
    /// Timeouts, in ms, of last attempts that ran out of time.
    timeouts: HashMap<TaskKey, u64>,
    /// Verify steps passed on earlier attempts, by step identity.
    passed_steps: HashMap<TaskKey, BTreeSet<String>>,
    /// Each task's best try so far.
    best_tries: HashMap<TaskKey, BestTry>,
    /// Per plan: the file its feedback is kept in, and the checkpoint run.
    files: HashMap<String, (PathBuf, String)>,
}

/// Pending gate feedback of every task one dispatcher runs.
#[derive(Debug, Default)]
pub(crate) struct RetryFeedbackBook {
    state: parking_lot::Mutex<BookState>,
}

impl RetryFeedbackBook {
    /// Keep `plan_id`'s feedback in `path` for Graph checkpoint run `run_id`,
    /// restoring what an earlier process of that run left there. Returns the
    /// ids of the tasks whose feedback was restored.
    pub(crate) fn attach(&self, plan_id: &str, path: PathBuf, run_id: &str) -> Vec<String> {
        let kept = read_feedback_file(&path, plan_id, run_id);
        let mut state = self.state.lock();
        state.pending.retain(|(plan, _), _| plan != plan_id);
        state
            .earlier_attempts
            .retain(|(plan, _), _| plan != plan_id);
        state.ladder.retain(|(plan, _), _| plan != plan_id);
        state.spend.retain(|(plan, _), _| plan != plan_id);
        state.turn_caps.retain(|(plan, _), _| plan != plan_id);
        state.timeouts.retain(|(plan, _), _| plan != plan_id);
        state.passed_steps.retain(|(plan, _), _| plan != plan_id);
        state.best_tries.retain(|(plan, _), _| plan != plan_id);
        for (task_id, best) in kept.best_tries {
            state
                .best_tries
                .insert((plan_id.to_string(), task_id), best);
        }
        for (task_id, standing) in kept.ladder {
            state
                .ladder
                .insert((plan_id.to_string(), task_id), standing);
        }
        for (task_id, micro_usd) in kept.spend {
            state
                .spend
                .insert((plan_id.to_string(), task_id), micro_usd);
        }
        for (task_id, retry) in kept.turn_caps {
            state
                .turn_caps
                .insert((plan_id.to_string(), task_id), retry);
        }
        for (task_id, timeout_ms) in kept.timeouts {
            state
                .timeouts
                .insert((plan_id.to_string(), task_id), timeout_ms);
        }
        for (task_id, steps) in kept.passed_steps {
            state
                .passed_steps
                .insert((plan_id.to_string(), task_id), steps);
        }
        let mut task_ids = Vec::with_capacity(kept.tasks.len());
        for (task_id, entry) in kept.tasks {
            let key = (plan_id.to_string(), task_id.clone());
            state
                .earlier_attempts
                .insert(key.clone(), entry.next_attempt);
            state.pending.insert(key, entry);
            task_ids.push(task_id);
        }
        state
            .files
            .insert(plan_id.to_string(), (path, run_id.to_string()));
        task_ids
    }

    /// The Graph checkpoint run `plan_id`'s feedback is attached to.
    pub(crate) fn run_id(&self, plan_id: &str) -> Option<String> {
        let state = self.state.lock();
        state.files.get(plan_id).map(|(_, run_id)| run_id.clone())
    }

    /// Number the dispatch of `task_id` that is attempt `attempt_in_run` of
    /// this process, and return the feedback it starts with. A dispatch that
    /// starts with feedback is a retry, at least the attempt the feedback was
    /// left for, though this process may not have dispatched the task before:
    /// a plan-check hand-back's try after a resume (bug-eff5fa). The prompt
    /// carries the feedback of a retry only.
    pub(crate) fn next_attempt(
        &self,
        plan_id: &str,
        task_id: &str,
        attempt_in_run: u32,
    ) -> NextAttempt {
        let key = (plan_id.to_string(), task_id.to_string());
        let state = self.state.lock();
        let earlier = state.earlier_attempts.get(&key).copied().unwrap_or(0);
        let counted = earlier.saturating_add(attempt_in_run);
        let pending = state.pending.get(&key);
        NextAttempt {
            attempt: pending.map_or(counted, |entry| counted.max(entry.next_attempt).max(1)),
            feedback: pending.map(|entry| entry.feedback.clone()),
        }
    }

    /// Leave `feedback` for attempt `next_attempt` of `task_id`. Returns the
    /// file it is kept in, or `None` when it is kept in memory only (the plan
    /// has no checkpoint, or the write failed).
    pub(crate) fn record(
        &self,
        plan_id: &str,
        task_id: &str,
        feedback: GateFeedback,
        next_attempt: u32,
    ) -> Option<PathBuf> {
        let mut state = self.state.lock();
        state.pending.insert(
            (plan_id.to_string(), task_id.to_string()),
            PendingFeedback {
                next_attempt,
                recorded_at: chrono::Utc::now().to_rfc3339(),
                feedback,
            },
        );
        persist(&state, plan_id)
    }

    /// Put `note` first in the diagnosis of the feedback left for
    /// `task_id`'s next attempt, when there is one (bug-3b3bb6): what the
    /// last try's own hand-off said, which the gate's output does not.
    pub(crate) fn note_pending(&self, plan_id: &str, task_id: &str, note: &str) {
        let mut state = self.state.lock();
        let key = (plan_id.to_string(), task_id.to_string());
        let Some(entry) = state.pending.get_mut(&key) else {
            return;
        };
        let diagnosis = match entry.feedback.diagnosis.as_deref() {
            Some(said) if !said.trim().is_empty() => format!("{note}\n\n{said}"),
            _ => note.to_string(),
        };
        entry.feedback = entry.feedback.clone().with_diagnosis(&diagnosis);
        persist(&state, plan_id);
    }

    /// `task_id`'s standing on the model ladder.
    pub(crate) fn ladder_standing(&self, plan_id: &str, task_id: &str) -> LadderStanding {
        let key = (plan_id.to_string(), task_id.to_string());
        self.state
            .lock()
            .ladder
            .get(&key)
            .copied()
            .unwrap_or_default()
    }

    /// Keep `standing` for `task_id`, on disk as well when the plan has a
    /// checkpoint, so a resumed run climbs from where this one stopped.
    pub(crate) fn set_ladder_standing(
        &self,
        plan_id: &str,
        task_id: &str,
        standing: LadderStanding,
    ) {
        let mut state = self.state.lock();
        state
            .ladder
            .insert((plan_id.to_string(), task_id.to_string()), standing);
        persist(&state, plan_id);
    }

    /// Drop `task_id`'s ladder standing once it passes.
    pub(crate) fn clear_ladder(&self, plan_id: &str, task_id: &str) {
        let key = (plan_id.to_string(), task_id.to_string());
        let mut state = self.state.lock();
        if state.ladder.remove(&key).is_some() {
            persist(&state, plan_id);
        }
    }

    /// Identities of the verify steps `task_id` passed on its earlier
    /// attempts of this checkpoint run (gap-6dba88).
    pub(crate) fn passed_steps(&self, plan_id: &str, task_id: &str) -> BTreeSet<String> {
        let key = (plan_id.to_string(), task_id.to_string());
        let state = self.state.lock();
        state.passed_steps.get(&key).cloned().unwrap_or_default()
    }

    /// Add `steps` to the verify steps `task_id` has passed, on disk as well
    /// when the plan has a checkpoint.
    pub(crate) fn record_passed_steps(
        &self,
        plan_id: &str,
        task_id: &str,
        steps: impl IntoIterator<Item = String>,
    ) {
        let key = (plan_id.to_string(), task_id.to_string());
        let mut state = self.state.lock();
        let passed = state.passed_steps.entry(key).or_default();
        let before = passed.len();
        passed.extend(steps);
        if passed.len() > before {
            persist(&state, plan_id);
        }
    }

    /// `task_id`'s best try so far, which a resumed run starts it from
    /// (gap-586507).
    pub(crate) fn best_try(&self, plan_id: &str, task_id: &str) -> Option<BestTry> {
        let key = (plan_id.to_string(), task_id.to_string());
        self.state.lock().best_tries.get(&key).cloned()
    }

    /// Keep `best` as `task_id`'s best try so far, on disk as well when the
    /// plan has a checkpoint.
    pub(crate) fn record_best_try(&self, plan_id: &str, task_id: &str, best: BestTry) {
        let key = (plan_id.to_string(), task_id.to_string());
        let mut state = self.state.lock();
        if state.best_tries.get(&key) != Some(&best) {
            state.best_tries.insert(key, best);
            persist(&state, plan_id);
        }
    }

    /// The attempts of `task_id` that earlier processes of a resumed run made
    /// and left feedback for: 0 in a run's first process.
    pub(crate) fn earlier_attempts(&self, plan_id: &str, task_id: &str) -> u32 {
        let key = (plan_id.to_string(), task_id.to_string());
        self.state
            .lock()
            .earlier_attempts
            .get(&key)
            .copied()
            .unwrap_or(0)
    }

    /// Drop `task_id`'s feedback once it passes, with its spend, any
    /// turn-cap or timeout retry, the steps it passed and its best try.
    pub(crate) fn clear(&self, plan_id: &str, task_id: &str) {
        let key = (plan_id.to_string(), task_id.to_string());
        let mut state = self.state.lock();
        state.earlier_attempts.remove(&key);
        let pending = state.pending.remove(&key).is_some();
        let spend = state.spend.remove(&key).is_some();
        let turn_cap = state.turn_caps.remove(&key).is_some();
        let timeout = state.timeouts.remove(&key).is_some();
        let steps = state.passed_steps.remove(&key).is_some();
        let best = state.best_tries.remove(&key).is_some();
        if pending || spend || turn_cap || timeout || steps || best {
            persist(&state, plan_id);
        }
    }

    /// The spend over the attempts of `plan_id`'s tasks that an earlier
    /// process of the run kept, in micro-USD, by task id.
    pub(crate) fn kept_task_spend(&self, plan_id: &str) -> Vec<(String, u64)> {
        let state = self.state.lock();
        state
            .spend
            .iter()
            .filter(|((plan, _), _)| plan == plan_id)
            .map(|((_, task_id), micro_usd)| (task_id.clone(), *micro_usd))
            .collect()
    }

    /// Keep `micro_usd` as `task_id`'s spend over the run's attempts, on disk
    /// when the plan has a checkpoint, so a resumed run counts it toward the
    /// task's ceiling (gap-34b2ed).
    pub(crate) fn set_task_spend(&self, plan_id: &str, task_id: &str, micro_usd: u64) {
        let key = (plan_id.to_string(), task_id.to_string());
        let mut state = self.state.lock();
        if !state.files.contains_key(plan_id) || state.spend.get(&key) == Some(&micro_usd) {
            return;
        }
        state.spend.insert(key, micro_usd);
        persist(&state, plan_id);
    }

    /// The turn-cap retries owed to the next attempts of `plan_id`'s tasks
    /// that an earlier process of the run kept, by task id.
    pub(crate) fn kept_turn_caps(&self, plan_id: &str) -> Vec<(String, TurnCapRetry)> {
        let state = self.state.lock();
        state
            .turn_caps
            .iter()
            .filter(|((plan, _), _)| plan == plan_id)
            .map(|((_, task_id), retry)| (task_id.clone(), *retry))
            .collect()
    }

    /// Keep, or with `None` drop, the turn-cap retry owed to `task_id`'s
    /// next attempt, on disk when the plan has a checkpoint (gap-34b2ed).
    pub(crate) fn set_turn_cap(&self, plan_id: &str, task_id: &str, retry: Option<TurnCapRetry>) {
        let key = (plan_id.to_string(), task_id.to_string());
        let mut state = self.state.lock();
        if !state.files.contains_key(plan_id) {
            return;
        }
        let changed = match retry {
            Some(retry) => state.turn_caps.insert(key, retry) != Some(retry),
            None => state.turn_caps.remove(&key).is_some(),
        };
        if changed {
            persist(&state, plan_id);
        }
    }

    /// The timeouts, in ms, of the last attempts of `plan_id`'s tasks that
    /// ran out of time, which an earlier process of the run kept, by task id.
    pub(crate) fn kept_timeouts(&self, plan_id: &str) -> Vec<(String, u64)> {
        let state = self.state.lock();
        state
            .timeouts
            .iter()
            .filter(|((plan, _), _)| plan == plan_id)
            .map(|((_, task_id), timeout_ms)| (task_id.clone(), *timeout_ms))
            .collect()
    }

    /// Keep, or with `None` drop, the timeout in ms of `task_id`'s last
    /// attempt, which ran out of time, on disk when the plan has a checkpoint
    /// (gap-6f77a3).
    pub(crate) fn set_timeout(&self, plan_id: &str, task_id: &str, timeout_ms: Option<u64>) {
        let key = (plan_id.to_string(), task_id.to_string());
        let mut state = self.state.lock();
        if !state.files.contains_key(plan_id) {
            return;
        }
        let changed = match timeout_ms {
            Some(timeout_ms) => state.timeouts.insert(key, timeout_ms) != Some(timeout_ms),
            None => state.timeouts.remove(&key).is_some(),
        };
        if changed {
            persist(&state, plan_id);
        }
    }
}

/// Rewrite `plan_id`'s file from `state`, removing it once it would keep
/// nothing: no feedback, ladder standing, spend, turn cap, timeout, step
/// history or best try.
/// Returns the file on success. Gate output and diagnoses can quote a
/// secret, so the process's secrets are redacted from the file; a resumed
/// attempt sees the redaction.
fn persist(state: &BookState, plan_id: &str) -> Option<PathBuf> {
    let (path, run_id) = state.files.get(plan_id)?;
    let tasks: BTreeMap<String, PendingFeedback> = state
        .pending
        .iter()
        .filter(|((plan, _), _)| plan == plan_id)
        .map(|((_, task_id), entry)| (task_id.clone(), entry.clone()))
        .collect();
    let ladder: BTreeMap<String, LadderStanding> = state
        .ladder
        .iter()
        .filter(|((plan, _), _)| plan == plan_id)
        .map(|((_, task_id), standing)| (task_id.clone(), *standing))
        .collect();
    let spend: BTreeMap<String, u64> = state
        .spend
        .iter()
        .filter(|((plan, _), _)| plan == plan_id)
        .map(|((_, task_id), micro_usd)| (task_id.clone(), *micro_usd))
        .collect();
    let turn_caps: BTreeMap<String, TurnCapRetry> = state
        .turn_caps
        .iter()
        .filter(|((plan, _), _)| plan == plan_id)
        .map(|((_, task_id), retry)| (task_id.clone(), *retry))
        .collect();
    let timeouts: BTreeMap<String, u64> = state
        .timeouts
        .iter()
        .filter(|((plan, _), _)| plan == plan_id)
        .map(|((_, task_id), timeout_ms)| (task_id.clone(), *timeout_ms))
        .collect();
    let passed_steps: BTreeMap<String, BTreeSet<String>> = state
        .passed_steps
        .iter()
        .filter(|((plan, _), steps)| plan == plan_id && !steps.is_empty())
        .map(|((_, task_id), steps)| (task_id.clone(), steps.clone()))
        .collect();
    let best_tries: BTreeMap<String, BestTry> = state
        .best_tries
        .iter()
        .filter(|((plan, _), _)| plan == plan_id)
        .map(|((_, task_id), best)| (task_id.clone(), best.clone()))
        .collect();
    let written = if tasks.is_empty()
        && ladder.is_empty()
        && spend.is_empty()
        && turn_caps.is_empty()
        && timeouts.is_empty()
        && passed_steps.is_empty()
        && best_tries.is_empty()
    {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    } else {
        let file = RetryFeedbackFile {
            schema_version: SCHEMA_VERSION,
            plan_id: plan_id.to_string(),
            run_id: run_id.clone(),
            tasks,
            ladder,
            spend,
            turn_caps,
            timeouts,
            passed_steps,
            best_tries,
        };
        serde_json::to_string_pretty(&file)
            .map_err(std::io::Error::other)
            .and_then(|text| {
                let text = roko_core::obs::scrub_secrets_in_json(&text);
                roko_core::io::atomic_write_bytes(path, text.as_bytes())
            })
    };
    match written {
        Ok(()) => Some(path.clone()),
        Err(error) => {
            tracing::warn!(
                plan_id,
                path = %path.display(),
                %error,
                "retry feedback write failed; the next attempt of this run still gets it, \
                 a resumed run does not"
            );
            None
        }
    }
}

/// What `path` keeps for `plan_id`'s checkpoint run `run_id`. A missing,
/// unreadable, or foreign file keeps nothing.
fn read_feedback_file(path: &Path, plan_id: &str, run_id: &str) -> KeptState {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(path = %path.display(), %error, "retry feedback unreadable; ignored");
            }
            return KeptState::default();
        }
    };
    let file: RetryFeedbackFile = match serde_json::from_slice(&bytes) {
        Ok(file) => file,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "retry feedback unparsable; ignored");
            return KeptState::default();
        }
    };
    if file.schema_version != SCHEMA_VERSION || file.plan_id != plan_id {
        tracing::warn!(
            path = %path.display(),
            schema_version = file.schema_version,
            file_plan_id = %file.plan_id,
            plan_id,
            "retry feedback has another schema or plan; ignored"
        );
        return KeptState::default();
    }
    if file.run_id != run_id {
        tracing::debug!(
            path = %path.display(),
            file_run_id = %file.run_id,
            run_id,
            "retry feedback belongs to an earlier checkpoint run; ignored"
        );
        return KeptState::default();
    }
    KeptState {
        tasks: file.tasks,
        ladder: file.ladder,
        spend: file.spend,
        turn_caps: file.turn_caps,
        timeouts: file.timeouts,
        passed_steps: file.passed_steps,
        best_tries: file.best_tries,
    }
}

/// What failed, as the `retry_feedback` event of the feedback it leaves
/// names it (gap-655ea5).
pub(super) struct RetryNotice<'a> {
    /// The attempt that failed, from 1.
    pub(super) attempt: u32,
    /// The check that failed: `verify`, `pre_verify:<check>`,
    /// `plan-branch`, `scratch-copy-back`, `review`, or `plan-check` (the
    /// plan's whole-plan check, handed back to the task).
    pub(super) check: &'a str,
    /// The failing steps; the event keeps the first line of each.
    pub(super) failing_steps: &'a [String],
}

/// Most lines of each list a `retry_feedback` event carries.
const RETRY_EVENT_LINES: usize = 5;

/// Most characters of each of those lines.
const RETRY_EVENT_LINE_CHARS: usize = 300;

/// `feedback`, left for the attempt after the one `notice` names, as the
/// [`DashboardEvent::RetryFeedback`] a host follows (gap-655ea5): the
/// diagnosis the next prompt leads with, the failing steps and the key
/// error lines it lists, a line each. The errors lead with each failing
/// step's key line, a plain assertion included (bug-1e272c), then the
/// compile, test and clippy lines.
///
/// [`DashboardEvent::RetryFeedback`]: roko_core::DashboardEvent::RetryFeedback
pub(super) fn retry_feedback_event(
    plan_id: &str,
    task_id: &str,
    notice: &RetryNotice<'_>,
    feedback: &GateFeedback,
) -> roko_core::DashboardEvent {
    let mut errors: Vec<String> = notice
        .failing_steps
        .iter()
        .filter_map(|step| super::verification::step_key_line(step))
        .map(str::to_string)
        .collect();
    for line in feedback
        .compile_errors
        .iter()
        .chain(&feedback.test_failures)
        .chain(&feedback.clippy_warnings)
    {
        if !errors.contains(line) {
            errors.push(line.clone());
        }
    }
    roko_core::DashboardEvent::RetryFeedback {
        plan_id: plan_id.to_string(),
        task_id: task_id.to_string(),
        attempt: notice.attempt,
        next_attempt: notice.attempt.saturating_add(1),
        check: notice.check.to_string(),
        failing_steps: first_lines(notice.failing_steps),
        diagnosis: feedback.diagnosis.clone(),
        errors: first_lines(&errors),
    }
}

/// The first non-empty line of each of `texts`, cut to
/// [`RETRY_EVENT_LINE_CHARS`] characters, at most [`RETRY_EVENT_LINES`] of them.
fn first_lines<'a>(texts: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    texts
        .into_iter()
        .filter_map(|text| text.lines().map(str::trim).find(|line| !line.is_empty()))
        .map(|line| line.chars().take(RETRY_EVENT_LINE_CHARS).collect())
        .take(RETRY_EVENT_LINES)
        .collect()
}

impl super::GraphTaskDispatcher {
    /// Leave `feedback` for attempt `next_attempt` of `task_id`, as
    /// [`RetryFeedbackBook::record`] does, and publish it as
    /// `retry_feedback` (gap-655ea5): what failed in the attempt `notice`
    /// names, and what the next attempt's prompt gets.
    pub(super) fn leave_retry_feedback(
        &self,
        plan_id: &str,
        task_id: &str,
        notice: &RetryNotice<'_>,
        feedback: GateFeedback,
        next_attempt: u32,
    ) -> Option<PathBuf> {
        if let Some(tui) = &self.tui_bridge {
            tui.publish_event(retry_feedback_event(plan_id, task_id, notice, &feedback));
        }
        self.gate_retry_context
            .record(plan_id, task_id, feedback, next_attempt)
    }

    /// Hand task `task_id` of plan `plan_id`, which passed, back for one
    /// more attempt, because the plan's whole-plan check then failed on files
    /// it changed (find-5bcba7). Its next attempt starts from the plan's
    /// accepted work in a fresh checkout, as after a plan-branch conflict,
    /// with `feedback`, which quotes the failed step `check`. The run's
    /// hand-back runs that attempt.
    pub fn hand_back(&self, plan_id: &str, task_id: &str, check: &str, feedback: GateFeedback) {
        self.restart_from_plan_tip(plan_id, task_id, "plan-check hand-back");
        let key = format!("{plan_id}/{task_id}");
        self.handed_back.lock().insert(key.clone());
        self.unchanged_tries.lock().remove(&key);
        let started = self
            .task_attempts
            .lock()
            .get(&key)
            .copied()
            .unwrap_or_default();
        let failing = [check.to_string()];
        let notice = RetryNotice {
            attempt: started,
            check: "plan-check",
            failing_steps: &failing,
        };
        self.leave_retry_feedback(plan_id, task_id, &notice, feedback, started);
    }

    /// Whether the last attempt of task `task_id` of plan `plan_id` that
    /// reached the pre-verify screen had changed nothing since the task's
    /// base, which for a hand-back's try is the plan's accepted work
    /// (bug-fc05a3). An attempt whose changes the screen could not read
    /// counts as one that changed something.
    #[must_use]
    pub fn changed_nothing(&self, plan_id: &str, task_id: &str) -> bool {
        self.unchanged_tries
            .lock()
            .contains(&format!("{plan_id}/{task_id}"))
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    fn feedback(text: &str) -> GateFeedback {
        GateFeedback::from_raw(text)
            .expect("non-empty gate output")
            .with_diagnosis("the fixture file is missing")
    }

    #[test]
    fn a_later_process_of_the_same_run_restores_feedback_and_attempt_numbers() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("plan-a/retry-feedback.json");

        let first = RetryFeedbackBook::default();
        assert!(first.attach("plan-a", path.clone(), "run-1").is_empty());
        // Two provider failures, then the third dispatch fails its verify.
        assert_eq!(first.next_attempt("plan-a", "T05", 2).attempt, 2);
        let kept_in = first.record("plan-a", "T05", feedback("verify[0:test]: boom"), 3);
        assert_eq!(kept_in.as_deref(), Some(path.as_path()));

        let resumed = RetryFeedbackBook::default();
        assert_eq!(
            resumed.attach("plan-a", path.clone(), "run-1"),
            ["T05".to_string()]
        );
        let next = resumed.next_attempt("plan-a", "T05", 0);
        assert_eq!(next.attempt, 3, "a resumed run continues the numbering");
        let restored = next.feedback.expect("restored feedback");
        assert_eq!(restored.raw_output, "verify[0:test]: boom");
        assert_eq!(
            restored.diagnosis.as_deref(),
            Some("the fixture file is missing")
        );
        // The engine retries within the resumed run: numbering keeps going.
        assert_eq!(resumed.next_attempt("plan-a", "T05", 1).attempt, 4);
    }

    /// bug-eff5fa: a plan-check hand-back after a resume leaves feedback for a
    /// task this process never dispatched. Its next dispatch is a retry
    /// (attempt 1 or more, since the prompt carries the feedback of a retry
    /// only), and it starts with the feedback.
    #[test]
    fn feedback_left_before_a_tasks_first_dispatch_makes_it_a_retry() {
        let book = RetryFeedbackBook::default();
        book.record(
            "plan-a",
            "T4",
            feedback("steps_test.cpp:111: ERROR: CHECK( lit ) is NOT correct!"),
            0,
        );

        let next = book.next_attempt("plan-a", "T4", 0);
        assert!(next.feedback.is_some());
        assert_eq!(next.attempt, 1);
    }

    #[test]
    fn feedback_of_another_checkpoint_run_is_ignored() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("retry-feedback.json");
        let first = RetryFeedbackBook::default();
        first.attach("plan-a", path.clone(), "run-1");
        first.record("plan-a", "T01", feedback("error: boom"), 1);

        let fresh = RetryFeedbackBook::default();
        assert!(fresh.attach("plan-a", path, "run-2").is_empty());
        let next = fresh.next_attempt("plan-a", "T01", 0);
        assert_eq!(next.attempt, 0);
        assert!(next.feedback.is_none());
    }

    #[test]
    fn a_pass_clears_the_feedback_and_its_file() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("retry-feedback.json");
        let book = RetryFeedbackBook::default();
        book.attach("plan-a", path.clone(), "run-1");
        book.record("plan-a", "T01", feedback("error: one"), 1);
        book.record("plan-a", "T02", feedback("error: two"), 1);

        book.clear("plan-a", "T01");
        assert!(book.next_attempt("plan-a", "T01", 1).feedback.is_none());
        let later = RetryFeedbackBook::default();
        assert_eq!(
            later.attach("plan-a", path.clone(), "run-1"),
            ["T02".to_string()]
        );

        book.clear("plan-a", "T02");
        assert!(!path.exists(), "nothing pending leaves no file");
    }

    #[test]
    fn plans_keep_separate_files() {
        let dir = tempdir().expect("tempdir");
        let (a, b) = (dir.path().join("a.json"), dir.path().join("b.json"));
        let book = RetryFeedbackBook::default();
        book.attach("plan-a", a.clone(), "run-a");
        book.attach("plan-b", b.clone(), "run-b");
        book.record("plan-a", "T01", feedback("error: a"), 1);
        book.record("plan-b", "T01", feedback("error: b"), 1);
        book.clear("plan-a", "T01");

        assert!(!a.exists());
        let later = RetryFeedbackBook::default();
        assert_eq!(later.attach("plan-b", b, "run-b"), ["T01".to_string()]);
    }

    #[test]
    fn an_unreadable_file_is_ignored_then_replaced() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("retry-feedback.json");
        std::fs::write(&path, "{not json").expect("write garbage");
        let book = RetryFeedbackBook::default();
        assert!(book.attach("plan-a", path.clone(), "run-1").is_empty());

        book.record("plan-a", "T01", feedback("error: boom"), 1);
        let later = RetryFeedbackBook::default();
        assert_eq!(later.attach("plan-a", path, "run-1"), ["T01".to_string()]);
    }

    /// gap-460230: a task's ladder standing outlives the process like its
    /// feedback does. A resumed run of the same checkpoint climbs from where
    /// the last one stopped, a fresh run starts over, and a pass forgets it.
    #[test]
    fn escalation_rung_survives_resume() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("plan-a/retry-feedback.json");
        let first = RetryFeedbackBook::default();
        first.attach("plan-a", path.clone(), "run-1");
        let climbed = LadderStanding {
            escalations: 1,
            failures_on_rung: 1,
        };
        first.set_ladder_standing("plan-a", "T01", climbed);
        assert!(path.is_file(), "a standing alone keeps the file");

        let resumed = RetryFeedbackBook::default();
        assert!(
            resumed.attach("plan-a", path.clone(), "run-1").is_empty(),
            "no feedback is pending"
        );
        assert_eq!(resumed.ladder_standing("plan-a", "T01"), climbed);
        assert_eq!(
            resumed.ladder_standing("plan-a", "T02"),
            LadderStanding::default()
        );

        let fresh = RetryFeedbackBook::default();
        fresh.attach("plan-a", path.clone(), "run-2");
        assert_eq!(
            fresh.ladder_standing("plan-a", "T01"),
            LadderStanding::default()
        );

        resumed.clear_ladder("plan-a", "T01");
        assert!(!path.exists(), "nothing is left to keep");
    }

    #[test]
    fn without_a_checkpoint_feedback_stays_in_memory() {
        let book = RetryFeedbackBook::default();
        assert!(
            book.record("plan-a", "T01", feedback("error: boom"), 1)
                .is_none()
        );
        let next = book.next_attempt("plan-a", "T01", 1);
        assert_eq!(next.attempt, 1);
        assert!(next.feedback.is_some());
    }
}

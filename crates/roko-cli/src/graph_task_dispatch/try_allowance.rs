//! A bounded try per rung (gap-3e770b).
//!
//! A try on the rung the model ladder put a task on is bounded: at most the
//! rung's turns ([`LadderConfig::try_turns`]: fewer below the highest rung
//! the task can reach, unless `[routing.ladder] max_turns` says otherwise),
//! at most its time ([`LadderConfig::try_secs`], the same way, unless
//! `max_secs` says otherwise; bug-f0007b) and, when `[routing.ladder]
//! max_usd` names the rung, at most its spend. A try that uses any of them
//! up is judged by the task's checks on the work it left, as a finished try
//! is (gap-2c9412): it passes when they pass, and otherwise fails on its
//! check, blamed on the agent, so two such tries climb the ladder as two
//! failed checks do. The run's spend caps (the plan's budget, the day's and
//! the task's ceiling) still bound every try and are asked first, and a stop
//! for one stays the harness's. The task's checks judge the
//! work such a try left too, with no model call (bug-3e04a6): it passes when
//! they pass, and otherwise ends budget-exhausted, never the agent's failure.
//! A pass that skipped the task's checks that call a model is unverified, its
//! record naming them (bug-b364d9).
//!
//! A try's time runs while its provider call does, less any wait for the
//! provider's concurrency permit. Once it has run its time, the watchdog
//! ([`GraphTaskDispatcher::run_watched`]) marks the bound reached: roko's own
//! tool loop then makes no further model call, and an agent that runs its
//! own loop is stopped at once. A call of roko's loop still running
//! [`TRY_TIME_GRACE`] past the bound is stopped too.
//!
//! [`LadderConfig::try_turns`]: roko_core::config::routing::LadderConfig::try_turns
//! [`LadderConfig::try_secs`]: roko_core::config::routing::LadderConfig::try_secs

use std::time::Duration;

use super::budget::AttemptAllowance;
use super::call_failure::{CallFailure, FailedCall};
use super::failover::FailoverChain;
use super::watchdog::{AttemptInterrupted, AttemptProgress};
use super::*;
use crate::dispatch::CallAllowance;
use roko_core::error::HarnessStop;

/// The failure class of a try its rung's spend allowance or time bound
/// stopped, which its failure reason leads with: the name of its error's
/// [`HarnessStop`].
pub(super) const RUNG_ALLOWANCE: &str = HarnessStop::RungAllowance.as_str();

/// How long a provider call of roko's own tool loop may run past its try's
/// time bound before the watchdog stops it: the loop makes no model call
/// after the bound, so this lets the turn in flight end (bug-f0007b). A call
/// whose provider's `timeout_ms` is longer gets that instead (bug-5e597a).
pub(super) const TRY_TIME_GRACE: Duration = Duration::from_secs(120);

/// What one try may use on the rung the ladder put it on.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct RungAllowance {
    /// The rung.
    pub(super) rung: String,
    /// Turns the try may take; `None` leaves the tier's cap.
    pub(super) turns: Option<u32>,
    /// What the try may spend, in USD; `None` leaves the plan's budget alone
    /// to bound it.
    pub(super) usd: Option<f64>,
    /// How long the try may run, in seconds; `None` leaves the attempt's
    /// timeout alone to bound it (bug-f0007b).
    pub(super) secs: Option<u64>,
}

/// A bound a try ended at: one of its rung's (turns, spend, time) or the
/// plan's budget. The allowance ([`TryAllowance::stop`]) and the watchdog
/// ([`AttemptInterrupted::Bound`]) say which; the turn bound is read from the
/// call's end ([`GraphTaskDispatcher::call_bound`]).
///
/// A try at a bound is judged by the task's checks on the work it left
/// ([`Self::judged_by_checks`]): a pass passes the task, and a failure
/// carries the stop to the next try as a resume note
/// ([`GraphTaskDispatcher::keep_bounded_stop`]). A plan-budget stop the
/// checks cannot judge settles budget-exhausted and is not retried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TryBound {
    /// It used up the turns its rung gave it (gap-2c9412).
    Turns(TurnCapRetry),
    /// It spent its rung's allowance, for this reason (gap-3e770b): the
    /// agent's failure on the rung.
    RungSpend(String),
    /// It ran its rung's time, `secs` seconds, for this reason (bug-f0007b):
    /// the agent's failure on the rung.
    RungTime { secs: u64, reason: String },
    /// The run's spend caps cannot pay for its next model call, for this
    /// reason (bug-4fabd0): the plan's budget, the day's or the task's
    /// ceiling (SL-02). The harness's stop, which no retry can pay for
    /// either, and whose checks run with no model call (bug-3e04a6).
    PlanBudget(String),
}

impl TryBound {
    /// The bound's kind, as a verdict records it (gap-3217a0).
    pub(super) const fn kind(&self) -> &'static str {
        match self {
            Self::Turns(_) => roko_learn::telemetry::records::BOUND_TURNS,
            Self::RungSpend(_) => roko_learn::telemetry::records::BOUND_SPEND,
            Self::RungTime { .. } => roko_learn::telemetry::records::BOUND_TIME,
            Self::PlanBudget(_) => roko_learn::telemetry::records::BOUND_BUDGET,
        }
    }

    /// The bound it reached, in words.
    pub(super) fn describe(&self) -> String {
        match self {
            Self::Turns(stop) => format!("its {}-turn bound", stop.cap),
            Self::RungSpend(_) => "its spend allowance".to_string(),
            Self::RungTime { secs, .. } => format!("its {secs} s time bound"),
            Self::PlanBudget(_) => "its spend cap".to_string(),
        }
    }

    /// Why the plan's budget stopped the try, when it did (bug-3e04a6).
    pub(super) fn budget_reason(&self) -> Option<&str> {
        match self {
            Self::PlanBudget(reason) => Some(reason),
            _ => None,
        }
    }

    /// Whether the task's checks judge the work a try that ended at this
    /// bound left, as they judge a finished try's (gap-2c9412): always for
    /// a rung's bound; for the plan's budget only when the task has checks
    /// (`has_checks`) to judge it by (bug-3e04a6).
    pub(super) const fn judged_by_checks(&self, has_checks: bool) -> bool {
        has_checks || !matches!(self, Self::PlanBudget(_))
    }

    /// The error a try that ended at this bound unjudged fails with on
    /// `backend`: a plan-budget stop is not retried (bug-4fabd0), a rung's
    /// spend or time stop is the try's failure on its rung, which the task
    /// retries (gap-3e770b, bug-f0007b) at once: it is the harness's stop,
    /// not a provider's failure, so the Graph engine waits no provider
    /// backoff before the retry (gap-4f5adb).
    pub(super) fn error(&self, backend: &str) -> RokoError {
        match self {
            Self::PlanBudget(reason) => RokoError::gateway("budget", false, reason.clone()),
            Self::RungSpend(reason) | Self::RungTime { reason, .. } => {
                RokoError::harness(HarnessStop::RungAllowance, reason.clone())
            }
            Self::Turns(stop) => RokoError::TurnLimitReached {
                backend: backend.to_string(),
                limit: stop.cap,
                num_turns: stop.num_turns.unwrap_or(stop.cap),
            },
        }
    }
}

/// What one try's model calls may spend: its plan's hold, asked first, so
/// the run's cap has the last word, then its rung's time bound and spend
/// allowance. A try failover moved to a substitute on a rung above runs
/// under that rung's ([`Self::rebind`], bug-62ae1e).
#[derive(Debug)]
pub(super) struct TryAllowance {
    plan: Option<Arc<AttemptAllowance>>,
    rung: parking_lot::RwLock<Option<Arc<RungSpend>>>,
    time: parking_lot::RwLock<Option<Arc<RungTime>>>,
}

/// What a try that failover moved up the ladder may use on the rung its
/// substitute runs on (bug-62ae1e): what a try the ladder routed there would
/// get.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct RungBounds {
    /// Index of the rung among the role's rungs, cheapest first.
    pub(super) index: usize,
    /// What the try may use there; `None` on a rung with no bound of its
    /// own, such as the highest one the task can reach.
    pub(super) allowance: Option<RungAllowance>,
    /// The turns the try may take there.
    pub(super) max_turns: u32,
}

/// A rung's time bound for one try (bug-f0007b), which the watchdog marks
/// reached.
#[derive(Debug)]
struct RungTime {
    rung: String,
    limit: Duration,
    /// Why the try must stop, once it reached the bound.
    reached: parking_lot::Mutex<Option<String>>,
}

impl RungTime {
    /// `rung`'s time bound, when it bounds time.
    fn of(rung: &RungAllowance) -> Option<Arc<Self>> {
        rung.secs.map(|secs| {
            Arc::new(Self {
                rung: rung.rung.clone(),
                limit: Duration::from_secs(secs),
                reached: parking_lot::Mutex::default(),
            })
        })
    }
}

/// A rung's spend allowance for one try, and what the try spent of it.
#[derive(Debug)]
struct RungSpend {
    rung: String,
    limit_usd: f64,
    spent: parking_lot::Mutex<RungSpent>,
}

#[derive(Debug, Default)]
struct RungSpent {
    usd: f64,
    /// What the last model call cost: the try stops before one more like it
    /// would pass its allowance, as the plan's hold does.
    last_call_usd: f64,
    /// Whether the spend limit an agent that keeps its own was handed is the
    /// rung's, not the plan's (gap-e14344).
    own_limit_is_rung: bool,
    /// Why the allowance refused a call, once it did.
    refusal: Option<String>,
}

impl TryAllowance {
    /// The allowance of a try that holds `plan` of its plan's budget and may
    /// spend `rung`'s allowance on its rung; `None` when neither bounds it,
    /// nor the time or spend of any rung `above` that failover may move it
    /// to (bug-62ae1e).
    pub(super) fn new(
        plan: Option<Arc<AttemptAllowance>>,
        rung: Option<&RungAllowance>,
        above: &[RungBounds],
    ) -> Option<Arc<Self>> {
        let time = rung.and_then(RungTime::of);
        let spend = rung.and_then(|rung| RungSpend::of(rung, RungSpent::default()));
        let bounded_above = above
            .iter()
            .filter_map(|bounds| bounds.allowance.as_ref())
            .any(|rung| rung.usd.is_some() || rung.secs.is_some());
        (plan.is_some() || spend.is_some() || time.is_some() || bounded_above).then(|| {
            Arc::new(Self {
                plan,
                rung: parking_lot::RwLock::new(spend),
                time: parking_lot::RwLock::new(time),
            })
        })
    }

    /// The calls the try recorded so far are on the plan's books: failover
    /// settled their dispatch as refused (bug-8bcd98), so a resume after a
    /// crash does not charge them again (bug-b7f6a8).
    pub(super) fn book_recorded_calls(&self) {
        if let Some(plan) = &self.plan {
            plan.book_recorded_calls();
        }
    }

    /// Bound the rest of the try by `rung`'s spend allowance and time in
    /// place of the rung's it was routed to, once failover moved it to a
    /// substitute on that rung (bug-62ae1e); `None` leaves it no bound of a
    /// rung's own. What it spent so far still counts.
    pub(super) fn rebind(&self, rung: Option<&RungAllowance>) {
        let spent = self.rung_spend().map_or_else(RungSpent::default, |spend| {
            let spent = spend.spent.lock();
            RungSpent {
                usd: spent.usd,
                last_call_usd: spent.last_call_usd,
                ..RungSpent::default()
            }
        });
        *self.rung.write() = rung.and_then(|rung| RungSpend::of(rung, spent));
        *self.time.write() = rung.and_then(RungTime::of);
    }

    fn rung_spend(&self) -> Option<Arc<RungSpend>> {
        self.rung.read().clone()
    }

    fn rung_time(&self) -> Option<Arc<RungTime>> {
        self.time.read().clone()
    }

    /// How long the try may run on its rung, if its rung bounds its time.
    pub(super) fn time_limit(&self) -> Option<Duration> {
        self.rung_time().map(|time| time.limit)
    }

    /// The rung whose time bounds the try.
    pub(super) fn time_rung(&self) -> Option<String> {
        self.rung_time().map(|time| time.rung.clone())
    }

    /// The try has run its rung's time (bug-f0007b): it makes no further
    /// model call, and [`Self::stop`] says so. The reason it stops, the same
    /// each time this is asked; `None` when its rung bounds no time.
    pub(super) fn reach_time_bound(&self) -> Option<TryBound> {
        let time = self.rung_time()?;
        let secs = time.limit.as_secs();
        let reason = time
            .reached
            .lock()
            .get_or_insert_with(|| {
                format!(
                    "the try reached its time bound on rung `{}`: {secs} s ([routing.ladder] \
                     max_secs)",
                    time.rung
                )
            })
            .clone();
        Some(TryBound::RungTime { secs, reason })
    }

    /// The stop for the try's time, once it ran it.
    pub(super) fn time_stop(&self) -> Option<TryBound> {
        let time = self.rung_time()?;
        let reason = time.reached.lock().clone()?;
        Some(TryBound::RungTime {
            secs: time.limit.as_secs(),
            reason,
        })
    }

    /// Why the try stopped for its allowance, if it did. `own_stop` is why an
    /// agent that keeps its own spend limit stopped there (the Claude CLI at
    /// `--max-budget-usd`): the limit it was handed says whose stop it was.
    pub(super) fn stop(&self, own_stop: Option<String>) -> Option<TryBound> {
        if let Some(reason) = self.plan.as_deref().and_then(AttemptAllowance::refusal) {
            return Some(TryBound::PlanBudget(reason));
        }
        let rung = self.rung_spend();
        if let Some(reason) = rung
            .as_ref()
            .and_then(|rung| rung.spent.lock().refusal.clone())
        {
            return Some(TryBound::RungSpend(reason));
        }
        if let Some(stop) = self.time_stop() {
            return Some(stop);
        }
        let own_stop = own_stop?;
        match rung {
            Some(rung) if rung.spent.lock().own_limit_is_rung => {
                Some(TryBound::RungSpend(rung.spent_reason(&own_stop)))
            }
            _ => Some(TryBound::PlanBudget(own_stop)),
        }
    }
}

impl RungSpend {
    /// `rung`'s spend allowance, when it has one, of which the try spent
    /// `spent` so far.
    fn of(rung: &RungAllowance, spent: RungSpent) -> Option<Arc<Self>> {
        rung.usd.map(|limit_usd| {
            Arc::new(Self {
                rung: rung.rung.clone(),
                limit_usd,
                spent: parking_lot::Mutex::new(spent),
            })
        })
    }

    /// Why the try must stop: it spent its allowance (`detail` says how the
    /// agent put it, when it stopped itself). What it spent is said when it
    /// is known: an agent that keeps its own limit reports it only at the
    /// end, which the plan's budget settles.
    fn spent_reason(&self, detail: &str) -> String {
        let spent = self.spent.lock().usd;
        let amount = if spent > 0.0 {
            format!("${spent:.4} of ${:.4}", self.limit_usd)
        } else {
            format!("${:.4}", self.limit_usd)
        };
        let detail = detail.trim();
        let detail = if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        };
        format!(
            "the try spent its allowance on rung `{}`: {amount} ([routing.ladder] max_usd){detail}",
            self.rung
        )
    }
}

impl CallAllowance for TryAllowance {
    fn refuse_call(&self) -> Option<String> {
        if let Some(reason) = self.plan.as_deref().and_then(CallAllowance::refuse_call) {
            return Some(reason);
        }
        if let Some(TryBound::RungTime { reason, .. }) = self.time_stop() {
            return Some(reason);
        }
        let rung = self.rung_spend()?;
        let spent = rung.spent.lock();
        if spent.usd + spent.last_call_usd <= rung.limit_usd && spent.usd < rung.limit_usd {
            return None;
        }
        drop(spent);
        let reason = rung.spent_reason("");
        rung.spent.lock().refusal = Some(reason.clone());
        Some(reason)
    }

    fn record_call(&self, cost_usd: f64, priced: bool) {
        if let Some(plan) = &self.plan {
            plan.record_call(cost_usd, priced);
        }
        // An unpriced call's cost is unknown: the plan refuses the next call
        // (bug-4fabd0), and the rung counts nothing.
        if let Some(rung) = self.rung_spend()
            && priced
            && cost_usd.is_finite()
            && cost_usd > 0.0
        {
            let mut spent = rung.spent.lock();
            spent.usd += cost_usd;
            spent.last_call_usd = cost_usd;
        }
    }

    fn spend_limit_usd(&self) -> Option<f64> {
        let plan = self
            .plan
            .as_deref()
            .and_then(CallAllowance::spend_limit_usd);
        let Some(rung) = self.rung_spend() else {
            return plan;
        };
        let mut spent = rung.spent.lock();
        let left = (rung.limit_usd - spent.usd).max(0.0);
        spent.own_limit_is_rung = plan.is_none_or(|plan| left < plan);
        Some(plan.map_or(left, |plan| plan.min(left)))
    }
}

impl GraphTaskDispatcher {
    /// The bound `dispatch`, an unsuccessful try of `task_id` that ran with
    /// `max_turns` turns and failed as `failed` says, ended at (gap-2c9412):
    /// the plan's budget could not pay for its next call (bug-4fabd0,
    /// bug-3e04a6), its rung's spend `allowance` or time bound stopped it
    /// (gap-3e770b, bug-f0007b), or it used up the turns `rung` gave it.
    /// `None` for any other end: the run stopping, a provider failure, or a
    /// turn cap that was the tier's, as on the highest rung.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn call_bound(
        &self,
        plan_id: &str,
        task_id: &str,
        dispatch: &crate::dispatch::AgentResultDispatch,
        failed: &FailedCall,
        allowance: Option<&TryAllowance>,
        rung: Option<&RungAllowance>,
        max_turns: u32,
    ) -> Option<TryBound> {
        let message = dispatch.result.output.body.as_text().unwrap_or_default();
        if self.stopped_call(plan_id, task_id, message).is_some() {
            return None;
        }
        let stop = match allowance {
            Some(allowance) => allowance.stop(own_budget_stop(dispatch)),
            None => own_budget_stop(dispatch).map(TryBound::PlanBudget),
        };
        if stop.is_some() {
            return stop;
        }
        let CallFailure::TurnCap { num_turns } = &failed.failure else {
            return None;
        };
        (rung.and_then(|rung| rung.turns) == Some(max_turns)).then_some(TryBound::Turns(
            TurnCapRetry {
                cap: max_turns,
                num_turns: *num_turns,
            },
        ))
    }

    /// The call the watchdog stopped at its try's bound, when the task's
    /// checks judge a try at that bound (`has_checks`,
    /// [`TryBound::judged_by_checks`]): an agent that runs its own loop once
    /// it spent its rung's allowance (gap-2c9412) or once the plan's budget
    /// could not pay for more (bug-3e04a6), or any call once its try ran its
    /// rung's time (bug-f0007b). The call, with the usage it streamed, as a
    /// try that ended at a bound, for the task's checks to judge the work it
    /// left. `None` for any other interruption, for a call that never
    /// started, and once the run is stopping.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn interrupted_at_bound(
        &self,
        plan_id: &str,
        task_id: &str,
        error: &RokoError,
        ended_by: Option<&AttemptInterrupted>,
        has_checks: bool,
        progress: &AttemptProgress,
        wall_ms: u64,
    ) -> Option<(
        (crate::dispatch::AgentResultDispatch, FailoverChain),
        TryBound,
    )> {
        let bound = ended_by?
            .bound()
            .filter(|bound| bound.judged_by_checks(has_checks))?;
        let message = error.to_string();
        if self.stopped_call(plan_id, task_id, &message).is_some() {
            return None;
        }
        let call = progress.interrupted_call()?;
        let dispatched = call.into_dispatch(&message, wall_ms, self.pricing_snapshot().as_deref());
        Some((dispatched, bound.clone()))
    }

    /// Owe `plan_id/task_id`'s next attempt the resume note of a try that
    /// ended at `bound` and did not pass: its turn cap and the work it left,
    /// or the allowance, time or budget it used up.
    pub(super) fn keep_bounded_stop(&self, plan_id: &str, task_id: &str, bound: &TryBound) {
        match bound {
            TryBound::Turns(retry) => self.keep_turn_cap_retry(plan_id, task_id, *retry),
            TryBound::RungSpend(reason)
            | TryBound::RungTime { reason, .. }
            | TryBound::PlanBudget(reason) => {
                self.keep_allowance_stop(plan_id, task_id, reason);
            }
        }
    }

    /// Owe `plan_id/task_id`'s next attempt a note that its last try
    /// stopped at one of its limits, for `reason`: its rung's spend
    /// allowance, or its model's output limit (bug-f6b99f). Its work is on
    /// disk.
    pub(super) fn keep_allowance_stop(&self, plan_id: &str, task_id: &str, reason: &str) {
        let key = TaskRunKey::new(plan_id, task_id);
        self.task_runs
            .with(&key, |state| state.resume.stop = Some(reason.to_string()));
    }

    /// Why `plan_id/task_id`'s last try stopped at one of its limits other
    /// than its turns or its time ([`Self::keep_allowance_stop`]), which its
    /// next try takes for its prompt ([`ResumeNotes::prompt_sections`]).
    pub(super) fn take_resume_stop(&self, plan_id: &str, task_id: &str) -> Option<String> {
        let key = TaskRunKey::new(plan_id, task_id);
        self.task_runs.with(&key, |state| state.resume.stop.take())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule the retry ladder turns on (gap-2c9412, bug-3e04a6): a try at
    /// a rung's bound is judged by the task's checks whether it has any or
    /// not; one the plan's budget stopped only when it has checks. A try
    /// that is not judged fails as its bound says: the plan's budget is not
    /// retried, a rung's spend or time is the try's failure on the rung, and
    /// each settles as its bound's kind.
    #[test]
    fn a_bounded_try_is_judged_by_its_checks_unless_the_plan_budget_stopped_it_unchecked() {
        let turns = TryBound::Turns(TurnCapRetry {
            cap: 30,
            num_turns: Some(30),
        });
        let spend = TryBound::RungSpend("spent".to_string());
        let time = TryBound::RungTime {
            secs: 2,
            reason: "ran".to_string(),
        };
        let budget = TryBound::PlanBudget("broke".to_string());
        for bound in [&turns, &spend, &time] {
            assert!(bound.judged_by_checks(true), "{bound:?}");
            assert!(bound.judged_by_checks(false), "{bound:?}");
        }
        assert!(budget.judged_by_checks(true));
        assert!(!budget.judged_by_checks(false));

        assert!(matches!(
            budget.error("cli"),
            RokoError::Gateway {
                category: "budget",
                retryable: false,
                ..
            }
        ));
        for (bound, reason) in [(&spend, "spent"), (&time, "ran")] {
            let RokoError::Harness {
                stop: HarnessStop::RungAllowance,
                message,
            } = bound.error("cli")
            else {
                panic!("{bound:?} fails on its rung");
            };
            assert_eq!(message, reason);
        }
        assert!(matches!(
            turns.error("cli"),
            RokoError::TurnLimitReached {
                limit: 30,
                num_turns: 30,
                ..
            }
        ));
        assert_eq!(
            [&turns, &spend, &time, &budget].map(TryBound::kind),
            ["turns", "spend", "time", "budget"]
        );
    }

    /// The rung's allowance stops a try once one more call like the last
    /// would pass it; an unpriced call counts nothing.
    /// With no plan hold, a stop is the rung's, and so is an agent's own stop
    /// at the limit the rung handed it.
    #[test]
    fn a_rung_allowance_refuses_the_call_that_would_pass_it() {
        let rung = RungAllowance {
            rung: "cheap".to_string(),
            turns: None,
            usd: Some(0.25),
            secs: None,
        };
        let allowance = TryAllowance::new(None, Some(&rung), &[]).expect("an allowance");
        assert_eq!(allowance.refuse_call(), None);
        allowance.record_call(0.125, true);
        allowance.record_call(1.0, false);
        assert_eq!(allowance.refuse_call(), None);
        assert_eq!(allowance.spend_limit_usd(), Some(0.125));
        allowance.record_call(0.125, true);
        let reason = allowance.refuse_call().expect("the allowance is spent");
        assert!(reason.contains("rung `cheap`"), "{reason}");
        assert!(reason.contains("$0.2500 of $0.2500"), "{reason}");
        assert_eq!(allowance.stop(None), Some(TryBound::RungSpend(reason)));

        let fresh = TryAllowance::new(None, Some(&rung), &[]).expect("an allowance");
        assert_eq!(fresh.spend_limit_usd(), Some(0.25));
        let own = fresh.stop(Some("budget exhausted".to_string()));
        assert!(
            matches!(&own, Some(TryBound::RungSpend(reason)) if reason.ends_with(": budget exhausted")),
            "{own:?}"
        );

        assert!(TryAllowance::new(None, None, &[]).is_none());
        let turns_only = RungAllowance { usd: None, ..rung };
        assert!(TryAllowance::new(None, Some(&turns_only), &[]).is_none());
    }

    /// bug-f0007b: a try whose rung bounds its time makes no model call once
    /// the bound is reached, and its stop says so, the spend allowance
    /// still asked first.
    #[test]
    fn a_rung_time_bound_refuses_the_next_call() {
        let rung = RungAllowance {
            rung: "mid".to_string(),
            turns: None,
            usd: None,
            secs: Some(450),
        };
        let allowance = TryAllowance::new(None, Some(&rung), &[]).expect("a time bound");
        assert_eq!(allowance.time_limit(), Some(Duration::from_secs(450)));
        assert_eq!(allowance.refuse_call(), None);
        assert_eq!(allowance.stop(None), None);

        let reached = allowance.reach_time_bound().expect("the rung bounds time");
        let TryBound::RungTime { secs, reason } = &reached else {
            panic!("{reached:?}");
        };
        assert_eq!(*secs, 450);
        assert!(reason.contains("rung `mid`: 450 s"), "{reason}");
        assert_eq!(allowance.refuse_call().as_ref(), Some(reason));
        assert_eq!(allowance.stop(None), Some(reached.clone()));
        assert_eq!(allowance.reach_time_bound(), Some(reached));

        let untimed = TryAllowance::new(None, Some(&RungAllowance { secs: None, ..rung }), &[]);
        assert!(untimed.is_none());
    }

    /// bug-62ae1e: a try failover moved to a substitute on a rung above runs
    /// under that rung's time and spend, its spend so far still counted; a
    /// rung with no bound of its own leaves it none. A try its own rung
    /// leaves unbounded still gets an allowance when a rung above has one.
    #[test]
    fn a_rebound_try_runs_under_its_substitutes_rung() {
        let mid = RungAllowance {
            rung: "mid".to_string(),
            turns: Some(7),
            usd: Some(0.25),
            secs: Some(450),
        };
        let strong = RungAllowance {
            rung: "strong".to_string(),
            turns: Some(13),
            usd: Some(1.0),
            secs: Some(900),
        };
        let allowance = TryAllowance::new(None, Some(&mid), &[]).expect("an allowance");
        allowance.record_call(0.125, true);
        allowance.rebind(Some(&strong));
        assert_eq!(allowance.time_limit(), Some(Duration::from_secs(900)));
        assert_eq!(allowance.time_rung().as_deref(), Some("strong"));
        assert_eq!(allowance.spend_limit_usd(), Some(0.875));
        allowance.rebind(None);
        assert_eq!(allowance.time_limit(), None);
        assert_eq!(allowance.spend_limit_usd(), None);
        assert_eq!(allowance.refuse_call(), None);

        let above = [RungBounds {
            index: 2,
            allowance: Some(strong.clone()),
            max_turns: 13,
        }];
        let unbounded = TryAllowance::new(None, None, &above).expect("a rung above bounds it");
        assert_eq!(unbounded.time_limit(), None);
        unbounded.rebind(Some(&strong));
        assert_eq!(unbounded.time_limit(), Some(Duration::from_secs(900)));
    }
}

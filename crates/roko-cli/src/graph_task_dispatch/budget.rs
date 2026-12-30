//! Spend accounting at the Graph dispatch boundary: the per-plan budget ledger
//! and its reservations and alerts, the per-task spend ledger, the daily
//! ceiling, and S5's in-run budget cut (8135).
//!
//! The plan ceiling holds inside an attempt too (bug-4fabd0). An attempt's
//! reservation is a hold on the plan budget that its agent's tool loop asks
//! before each model call ([`AttemptAllowance`]): the hold must cover what the
//! attempt's calls spent plus one more call like its last, growing into the
//! plan's unreserved budget as far as that reaches, and a call it cannot cover
//! is not made. After each call the hold gives back what it no longer needs,
//! so the plan's other attempts can grow into it and attempts waiting to start
//! can take it. An attempt in flight still comes first (bug-2110e8): when the
//! unreserved budget cannot cover its next call, it takes back what it needs
//! from the attempts that started after it and have made no call yet, down to
//! what an attempt starts with. An attempt starts only with room for a few
//! calls left; below that the plan stops as budget-exhausted.
//! An agent that runs its own loop (a CLI agent) cannot be asked before a
//! call: what its call streams is told to the hold as it streams instead, and
//! the attempt is stopped once the hold cannot cover one more message like
//! its last (gap-ca1c92).
//!
//! The task's ceiling holds inside an attempt the same way (SL-02): a plan
//! with no ceiling of its own, as a new workspace's is, still has the task's
//! (`budget.max_task_retry_usd`, $5 by default). The attempt's allowance
//! carries what the task's earlier attempts spent ([`TaskCeiling`]), and its
//! next model call is not made once the task's spend, or that and one more
//! call like the attempt's last, would pass it. A Claude CLI attempt keeps
//! the smallest of the task's, the plan's and the day's remainders as its
//! own spend limit (`--max-budget-usd`).

use roko_core::dashboard_snapshot::{InboxCategory, inbox_routing};
use roko_core::disturbance::{
    CeilingOverlay, DisturbanceEvent, DisturbanceSpec, GroundTruthWriter, Origin,
};
use roko_learn::spend_ceilings::{DailyCeiling, SpendStop, Unlogged};

use super::*;
use crate::dispatch::CallAllowance;
use crate::graph_checkpoint::CommittedHold;

const MICRO_USD_PER_USD: f64 = 1_000_000.0;

/// An attempt starts only with room left for this many model calls at the
/// costliest one its plan has made so far (bug-4fabd0).
const MIN_ATTEMPT_CALLS: u64 = 3;

/// The least an attempt starts with, in micro-USD ($0.01), unless the plan's
/// whole ceiling is less.
const MIN_ATTEMPT_MICRO_USD: u64 = 10_000;

/// Per-plan cost policy applied at the Graph task-dispatch boundary.
///
/// A non-positive or non-finite ceiling means unlimited. When
/// `continue_on_exhaustion` is enabled, spend is still recorded and exposed
/// for observability, but new dispatches are not blocked. Only `--no-budget`
/// enables it, with an unlimited ceiling, which also turns off the per-task
/// and daily checks; `--budget-override` is a hard ceiling (gap-d31457).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphPlanBudgetPolicy {
    pub(super) ceiling_micro_usd: Option<u64>,
    /// `[budget] max_turn_usd`: what one provider call reserves, never more
    /// than the ceiling. `None` without a turn cap.
    turn_cap_micro_usd: Option<u64>,
    /// How many provider calls of a plan can be in flight at once
    /// (`[conductor] max_agents`). Without a turn cap a call reserves this
    /// share of the ceiling, so that many fit beside each other (backlog
    /// 3102). At least 1.
    pub(super) concurrent_calls: usize,
    pub(super) continue_on_exhaustion: bool,
}

impl GraphPlanBudgetPolicy {
    /// Construct a policy from a USD ceiling.
    #[must_use]
    pub fn from_ceiling(ceiling_usd: f64, continue_on_exhaustion: bool) -> Self {
        Self::from_limits(ceiling_usd, 0.0, continue_on_exhaustion)
    }

    /// Construct a policy with a per-call reservation upper bound.
    ///
    /// Without a turn cap, a call reserves the whole remaining budget until
    /// [`Self::with_concurrent_calls`] says how many calls run at once, so
    /// only one unknown-cost call is in flight and the others wait for it to
    /// settle (bug-0bc2b4).
    #[must_use]
    pub fn from_limits(ceiling_usd: f64, max_turn_usd: f64, continue_on_exhaustion: bool) -> Self {
        let ceiling_micro_usd = (ceiling_usd.is_finite() && ceiling_usd > 0.0)
            .then(|| usd_to_micro_usd(ceiling_usd).max(1));
        let turn_cap_micro_usd = (max_turn_usd.is_finite() && max_turn_usd > 0.0)
            .then(|| usd_to_micro_usd(max_turn_usd).max(1));
        Self {
            ceiling_micro_usd,
            turn_cap_micro_usd,
            concurrent_calls: 1,
            continue_on_exhaustion,
        }
    }

    /// Construct an unlimited policy.
    #[must_use]
    pub const fn unlimited() -> Self {
        Self {
            ceiling_micro_usd: None,
            turn_cap_micro_usd: None,
            concurrent_calls: 1,
            continue_on_exhaustion: false,
        }
    }

    /// This policy for a run with up to `calls` provider calls of a plan in
    /// flight at once (`[conductor] max_agents`). Without a turn cap each
    /// call then reserves its share of the ceiling, so `calls` of them fit
    /// beside each other instead of each holding the whole remaining budget
    /// (backlog 3102).
    #[must_use]
    pub fn with_concurrent_calls(mut self, calls: usize) -> Self {
        self.concurrent_calls = calls.max(1);
        self
    }

    /// What one provider call reserves in USD: the turn cap, else its share
    /// of the ceiling; `None` without a ceiling.
    #[must_use]
    pub fn call_reservation_usd(self) -> Option<f64> {
        self.reservation_micro_usd().map(micro_usd_to_usd)
    }

    /// [`Self::call_reservation_usd`] in micro-USD, never more than the
    /// ceiling.
    fn reservation_micro_usd(self) -> Option<u64> {
        let ceiling = self.ceiling_micro_usd?;
        let share = ceiling / self.concurrent_calls.max(1) as u64;
        let reservation = self.turn_cap_micro_usd.unwrap_or(share);
        Some(reservation.max(1).min(ceiling))
    }

    /// This policy with its ceiling raised to `ceiling_micro_usd` (backlog
    /// 2118). A call reserves its turn cap, else its share of the raised
    /// ceiling.
    const fn with_ceiling(self, ceiling_micro_usd: u64) -> Self {
        Self {
            ceiling_micro_usd: Some(ceiling_micro_usd),
            ..self
        }
    }
}

impl Default for GraphPlanBudgetPolicy {
    fn default() -> Self {
        Self::unlimited()
    }
}

/// Current cost state for one Graph plan.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GraphPlanBudgetSnapshot {
    /// Provider-reported or locally priced spend recorded for the plan.
    pub spent_usd: f64,
    /// Of it, what earlier processes of a resumed run spent, which the plan
    /// took over from its checkpoint (bug-b7f6a8).
    pub carried_usd: f64,
    /// Capacity currently reserved by admitted provider calls.
    pub reserved_usd: f64,
    /// Configured ceiling, or `None` when plan cost is unlimited.
    pub ceiling_usd: Option<f64>,
    /// Whether actual spend plus in-flight reservations consume the ceiling.
    pub exhausted: bool,
    /// Whether another dispatch must be rejected under the active policy.
    pub dispatch_blocked: bool,
}

impl GraphPlanBudgetSnapshot {
    #[allow(dead_code)] // budget enforcement helper; production caller deferred
    fn remaining_usd(self) -> f64 {
        self.ceiling_usd.map_or(f64::INFINITY, |ceiling| {
            (ceiling - self.spent_usd - self.reserved_usd).max(0.0)
        })
    }
}

#[derive(Debug, Default)]
struct PlanBudgetState {
    spent_micro_usd: u64,
    reserved_micro_usd: u64,
    /// Calls of the plan whose cost was never priced (backlog 2111).
    unpriced_calls: usize,
    /// The spend a resumed run restored from the plan's checkpoint: an
    /// earlier process of the run announced the alerts it passed.
    restored_micro_usd: u64,
    /// The same spend, which a raised ceiling keeps: what earlier processes
    /// of the run spent, as the run's report says it (bug-b7f6a8).
    carried_micro_usd: u64,
    /// The `budget.alert_at_percent` thresholds announced so far (backlog
    /// 2116).
    alerted_percent: Vec<u8>,
    /// The ceiling the operator raised the plan's to during its run (`roko
    /// plan budget raise`, backlog 2118), kept in its checkpoint.
    raised_ceiling_micro_usd: Option<u64>,
    /// The attempts in flight, by hold id: what each holds of
    /// `reserved_micro_usd` under a ceiling (bug-4fabd0), nothing without
    /// one, and what its model calls cost so far (bug-80c642).
    holds: HashMap<u64, AttemptHold>,
    /// The attempt key of each hold whose attempt has opened (bug-b7f6a8).
    hold_attempts: HashMap<u64, String>,
    /// The most one priced model call of the plan has cost so far.
    costliest_call_micro_usd: u64,
    checkpoint: Option<GraphCostLedgerCheckpoint>,
    persistence_error: Option<String>,
}

impl PlanBudgetState {
    /// `policy`, with the ceiling the operator raised this plan's to when
    /// that is above the policy's (backlog 2118). A raise never lowers a
    /// ceiling, and a plan without one (`--no-budget`) keeps none.
    fn policy(&self, policy: GraphPlanBudgetPolicy) -> GraphPlanBudgetPolicy {
        match (policy.ceiling_micro_usd, self.raised_ceiling_micro_usd) {
            (Some(ceiling), Some(raised)) if raised > ceiling => policy.with_ceiling(raised),
            _ => policy,
        }
    }

    /// The least an attempt must find left under `ceiling` to start: room
    /// for [`MIN_ATTEMPT_CALLS`] calls at the costliest call so far, at least
    /// [`MIN_ATTEMPT_MICRO_USD`], never more than the ceiling (bug-4fabd0).
    fn attempt_floor(&self, ceiling: u64) -> u64 {
        self.costliest_call_micro_usd
            .saturating_mul(MIN_ATTEMPT_CALLS)
            .max(MIN_ATTEMPT_MICRO_USD)
            .min(ceiling)
    }

    /// Why the plan starts no further attempt under `ceiling`: its settled
    /// spend reached the ceiling, or what is left is less than an attempt
    /// needs ([`Self::attempt_floor`]). `None` while it has room for one.
    /// What attempts in flight hold does not count: they may still settle
    /// below it.
    fn exhaustion(&self, ceiling: u64) -> Option<String> {
        let spent = self.spent_micro_usd;
        let spent_of = format!(
            "plan budget exhausted: ${:.4} spent of ${:.4}",
            micro_usd_to_usd(spent),
            micro_usd_to_usd(ceiling)
        );
        if spent >= ceiling {
            return Some(spent_of);
        }
        let left = ceiling - spent;
        let floor = self.attempt_floor(ceiling);
        if left >= floor {
            return None;
        }
        let calls = self
            .costliest_call_micro_usd
            .saturating_mul(MIN_ATTEMPT_CALLS);
        let why = if calls >= floor {
            format!(
                "room for {MIN_ATTEMPT_CALLS} model calls like its costliest so far (${:.4})",
                micro_usd_to_usd(self.costliest_call_micro_usd)
            )
        } else {
            "the least an attempt starts with".to_string()
        };
        Some(format!(
            "{spent_of}, and the ${:.4} left is less than an attempt needs: ${:.4}, {why}",
            micro_usd_to_usd(left),
            micro_usd_to_usd(floor)
        ))
    }

    /// What the attempts that started after hold `hold` can give back to it
    /// (bug-2110e8): what each holds beyond `floor`, the least an attempt
    /// starts with, while it has made no call. Their reservations may hold
    /// what `hold`'s calls gave back. An attempt that has made a call keeps
    /// only its spend and room for its next call, and gave the rest back.
    fn reclaimable_after(&self, hold: u64, floor: u64) -> u64 {
        self.holds
            .iter()
            .filter(|(id, held)| **id > hold && !held.called)
            .fold(0, |total, (_, held)| {
                total.saturating_add(held.reserved_micro_usd.saturating_sub(floor))
            })
    }

    /// Take `amount` back for hold `hold` from the attempts that started
    /// after it, newest first, as far as [`Self::reclaimable_after`] allows.
    /// The plan's reservations shrink by what is taken.
    fn reclaim_after(&mut self, hold: u64, mut amount: u64, floor: u64) {
        let mut later = self
            .holds
            .iter()
            .filter(|(id, held)| **id > hold && !held.called && held.reserved_micro_usd > floor)
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        later.sort_unstable_by(|left, right| right.cmp(left));
        for id in later {
            if amount == 0 {
                break;
            }
            if let Some(held) = self.holds.get_mut(&id) {
                let taken = held.reserved_micro_usd.saturating_sub(floor).min(amount);
                held.reserved_micro_usd -= taken;
                self.reserved_micro_usd = self.reserved_micro_usd.saturating_sub(taken);
                amount -= taken;
            }
        }
    }

    /// Whether hold `hold` may make its next model call, which is expected
    /// to cost as much as its last (bug-4fabd0); see
    /// [`GraphPlanBudgetLedger::admit_call`]. Grows the hold when it may.
    fn admit_call(
        &mut self,
        hold: u64,
        policy: GraphPlanBudgetPolicy,
    ) -> std::result::Result<(), String> {
        let policy = self.policy(policy);
        let Some(ceiling) = policy
            .ceiling_micro_usd
            .filter(|_| !policy.continue_on_exhaustion)
        else {
            return Ok(());
        };
        let Some(held) = self.holds.get(&hold).copied() else {
            return Ok(());
        };
        if held.unpriced {
            return Err(format!(
                "plan budget cannot be enforced: a model call of this attempt has no price \
                 against max_plan_usd = ${:.4}; give its model a price in [models], or run with \
                 --no-budget",
                micro_usd_to_usd(ceiling)
            ));
        }
        let expected = held.last_call_micro_usd;
        let grow = held
            .spent_micro_usd
            .saturating_add(expected)
            .saturating_sub(held.reserved_micro_usd);
        if grow == 0 {
            return Ok(());
        }
        let committed = self.spent_micro_usd.saturating_add(self.reserved_micro_usd);
        let available = ceiling.saturating_sub(committed);
        if grow > available {
            // The attempts that started after this one may hold what its
            // calls gave back: its call comes first, and takes back what it
            // needs while they have made no call (bug-2110e8).
            let floor = self.attempt_floor(ceiling);
            let reclaimable = self.reclaimable_after(hold, floor);
            let shortfall = grow - available;
            if shortfall > reclaimable {
                let left = held
                    .reserved_micro_usd
                    .saturating_add(available)
                    .saturating_add(reclaimable)
                    .saturating_sub(held.spent_micro_usd);
                return Err(format!(
                    "plan budget exhausted: the attempt's next model call would cost about \
                     ${:.4}, as much as its last, and only ${:.4} of the plan's ${:.4} cap is left",
                    micro_usd_to_usd(expected),
                    micro_usd_to_usd(left),
                    micro_usd_to_usd(ceiling)
                ));
            }
            self.reclaim_after(hold, shortfall, floor);
        }
        if let Some(held) = self.holds.get_mut(&hold) {
            held.reserved_micro_usd = held.reserved_micro_usd.saturating_add(grow);
        }
        self.reserved_micro_usd = self.reserved_micro_usd.saturating_add(grow);
        Ok(())
    }

    /// Give back what hold `hold` holds of the plan's reservations.
    fn release_hold(&mut self, hold: Option<u64>) {
        if let Some(hold) = hold {
            self.hold_attempts.remove(&hold);
        }
        if let Some(held) = hold.and_then(|hold| self.holds.remove(&hold)) {
            self.reserved_micro_usd = self
                .reserved_micro_usd
                .saturating_sub(held.reserved_micro_usd);
        }
    }

    /// The holds of the attempts in flight as the checkpoint commits them,
    /// oldest first (bug-b7f6a8): what each spent, and the call it has in
    /// flight, so a resume after a crash can settle them.
    fn committed_holds(&self) -> Vec<CommittedHold> {
        let mut ids: Vec<u64> = self.holds.keys().copied().collect();
        ids.sort_unstable();
        ids.into_iter()
            .filter_map(|id| {
                let held = self.holds.get(&id)?;
                Some(CommittedHold {
                    attempt_key: self.hold_attempts.get(&id).cloned(),
                    spent_micro_usd: held.spent_micro_usd,
                    booked_micro_usd: held.booked_micro_usd,
                    in_flight: held.in_flight,
                    in_flight_micro_usd: if held.in_flight {
                        held.in_flight_micro_usd
                    } else {
                        0
                    },
                    unpriced: held.unpriced,
                })
            })
            .collect()
    }

    /// Commit the plan's spend, reservations and holds to its checkpoint,
    /// when it has one. A failure leaves the ledger unavailable, as every
    /// other write it cannot persist does; `what` says which write it was.
    fn persist(&mut self, what: &str) -> Result<()> {
        let holds = self.committed_holds();
        let Some(checkpoint) = &self.checkpoint else {
            return Ok(());
        };
        if let Err(error) = checkpoint.persist(self.spent_micro_usd, self.reserved_micro_usd, holds)
        {
            let message = format!("persist {what}: {error:#}");
            self.persistence_error = Some(message.clone());
            return Err(RokoError::Store(message));
        }
        Ok(())
    }
}

/// What an attempt in flight holds of its plan's budget (bug-4fabd0).
#[derive(Debug, Clone, Copy, Default)]
struct AttemptHold {
    /// Its part of the plan's `reserved_micro_usd`.
    reserved_micro_usd: u64,
    /// What its model calls cost so far.
    spent_micro_usd: u64,
    /// What its last model call cost: its next is expected to cost as much.
    last_call_micro_usd: u64,
    /// One of its calls had no price, so what it spent is unknown.
    unpriced: bool,
    /// It has made a model call. Until it does, it holds what it started
    /// with for a first call whose cost nobody knows yet (bug-2110e8).
    called: bool,
    /// It admitted a model call and has not recorded it yet: the call is in
    /// flight, expected to cost `in_flight_micro_usd` (bug-b7f6a8).
    in_flight: bool,
    /// What the call in flight is expected to cost: the hold's last call,
    /// else the plan's costliest so far.
    in_flight_micro_usd: u64,
    /// Of `spent_micro_usd`, what the plan's books hold already: the calls of
    /// the dispatches failover settled as refused (bug-8bcd98). A resume after
    /// a crash charges the attempt only for the rest (bug-b7f6a8).
    booked_micro_usd: u64,
    /// Its plan has no ceiling to enforce: it holds nothing back and only
    /// keeps what its calls cost, which the checkpoint commits with each
    /// call (bug-80c642).
    tracks_only: bool,
}

/// A raise of a plan's budget ceiling that the plan ledger applied (backlog
/// 2118).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanBudgetRaise {
    /// The ceiling before the raise, in USD.
    pub from_usd: f64,
    /// The ceiling from now on, in USD.
    pub to_usd: f64,
    /// What the plan had spent when it was raised, in USD.
    pub spent_usd: f64,
}

/// The handle through which the operator raises a running plan's budget
/// ceiling (`roko plan budget raise`, backlog 2118). It shares the plan
/// ledger and budget policy of the dispatcher that made it
/// ([`GraphTaskDispatcher::plan_budget_control`]).
#[derive(Debug, Clone, Default)]
pub struct PlanBudgetControl {
    ledger: Arc<GraphPlanBudgetLedger>,
    policy: GraphPlanBudgetPolicy,
}

impl PlanBudgetControl {
    /// Raise `plan_id`'s ceiling to `ceiling_micro_usd` for the rest of its
    /// run, and keep it in the plan's checkpoint, so a resume keeps it.
    /// The plan's alerts are armed again against the new ceiling.
    ///
    /// # Errors
    ///
    /// The reason, when the plan runs without a ceiling, has not started,
    /// or the new ceiling is not above both its ceiling and its spend, or
    /// cannot be kept in the plan's cost ledger.
    pub fn raise(
        &self,
        plan_id: &str,
        ceiling_micro_usd: u64,
    ) -> std::result::Result<PlanBudgetRaise, String> {
        self.ledger
            .raise_ceiling(plan_id, self.policy, ceiling_micro_usd)
    }
}

#[cfg(test)]
impl PlanBudgetControl {
    /// A control under a ceiling of `ceiling_usd`, over a ledger in which
    /// `plan_id` has spent `spent_usd`.
    pub(crate) fn spent_for_test(plan_id: &str, ceiling_usd: f64, spent_usd: f64) -> Self {
        let ledger = GraphPlanBudgetLedger::default();
        ledger.record_cost(plan_id, spent_usd);
        Self {
            ledger: Arc::new(ledger),
            policy: GraphPlanBudgetPolicy::from_ceiling(ceiling_usd, false),
        }
    }
}

/// `usd` as a plan ceiling in millionths of one USD, or `None` when it is
/// not a positive, finite amount (backlog 2118).
#[must_use]
pub fn plan_ceiling_micro_usd(usd: f64) -> Option<u64> {
    (usd.is_finite() && usd > 0.0).then(|| usd_to_micro_usd(usd).max(1))
}

/// A `budget.alert_at_percent` threshold of a plan's ceiling that its
/// settled spend crossed (backlog 2116).
#[derive(Debug, Clone, Copy, PartialEq)]
struct PlanBudgetAlert {
    /// The threshold, in percent of the ceiling.
    percent: u8,
    spent_usd: f64,
    ceiling_usd: f64,
}

impl PlanBudgetAlert {
    /// The Inbox item id: one per plan and threshold.
    fn item_id(self, plan_id: &str) -> String {
        format!("budget:{plan_id}:{}", self.percent)
    }

    fn summary(self, plan_id: &str) -> String {
        let Self {
            percent,
            spent_usd,
            ceiling_usd,
        } = self;
        format!("plan {plan_id} has spent ${spent_usd:.4} of ${ceiling_usd:.4} ({percent}%)")
    }
}

#[derive(Debug, Default)]
pub(super) struct GraphPlanBudgetLedger {
    plans: parking_lot::Mutex<HashMap<String, PlanBudgetState>>,
    /// Woken whenever a reservation settles or is released, so a reservation
    /// waiting for capacity tries again (bug-0bc2b4).
    capacity: tokio::sync::Notify,
    /// The id of the next attempt's hold (bug-4fabd0).
    next_hold: std::sync::atomic::AtomicU64,
}

/// How often a reservation waiting for capacity checks again without a
/// wake-up, and whether its run stopped.
const RESERVE_RECHECK_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

/// Why [`GraphPlanBudgetLedger::try_reserve`] refused a reservation.
struct ReserveRefusal {
    error: RokoError,
    /// Only reservations in flight hold the plan's remaining budget: it has
    /// capacity again once they settle. Otherwise settled spend reached the
    /// ceiling, or the ledger cannot be persisted.
    blocked: bool,
}

impl ReserveRefusal {
    const fn failed(error: RokoError) -> Self {
        Self {
            error,
            blocked: false,
        }
    }
}

impl GraphPlanBudgetLedger {
    pub(super) fn attach_checkpoint(
        &self,
        plan_id: &str,
        checkpoint: GraphCostLedgerCheckpoint,
    ) -> Result<()> {
        let mut plans = self.plans.lock();
        match plans.entry(plan_id.to_string()) {
            Entry::Vacant(entry) => {
                entry.insert(PlanBudgetState {
                    spent_micro_usd: checkpoint.spent_micro_usd(),
                    restored_micro_usd: checkpoint.spent_micro_usd(),
                    carried_micro_usd: checkpoint.spent_micro_usd(),
                    raised_ceiling_micro_usd: checkpoint.raised_ceiling_micro_usd(),
                    checkpoint: Some(checkpoint),
                    ..PlanBudgetState::default()
                });
                Ok(())
            }
            Entry::Occupied(_) => Err(RokoError::Store(format!(
                "Graph cost ledger for plan `{plan_id}` was attached more than once"
            ))),
        }
    }

    pub(super) fn snapshot(
        &self,
        plan_id: &str,
        policy: GraphPlanBudgetPolicy,
    ) -> GraphPlanBudgetSnapshot {
        let plans = self.plans.lock();
        let state = plans.get(plan_id);
        let policy = state.map_or(policy, |state| state.policy(policy));
        let spent_micro_usd = state.map_or(0, |state| state.spent_micro_usd);
        let reserved_micro_usd = state.map_or(0, |state| state.reserved_micro_usd);
        let persistence_failed = state.is_some_and(|state| state.persistence_error.is_some());
        let committed_micro_usd = spent_micro_usd.saturating_add(reserved_micro_usd);
        let exhausted = policy
            .ceiling_micro_usd
            .is_some_and(|ceiling| committed_micro_usd >= ceiling);

        GraphPlanBudgetSnapshot {
            spent_usd: micro_usd_to_usd(spent_micro_usd),
            carried_usd: micro_usd_to_usd(state.map_or(0, |state| state.carried_micro_usd)),
            reserved_usd: micro_usd_to_usd(reserved_micro_usd),
            ceiling_usd: policy.ceiling_micro_usd.map(micro_usd_to_usd),
            exhausted,
            dispatch_blocked: persistence_failed || (exhausted && !policy.continue_on_exhaustion),
        }
    }

    /// Why no further dispatch of `plan_id` can run: settled spend reached
    /// the ceiling, or left less than an attempt needs (bug-4fabd0), with no
    /// override to continue; a call of the plan settled unpriced so its spend
    /// is unknown (decision 2110); or the cost ledger cannot be persisted.
    /// In-flight reservations alone never stop a plan.
    pub(super) fn dispatch_stop(
        &self,
        plan_id: &str,
        policy: GraphPlanBudgetPolicy,
    ) -> Option<String> {
        let plans = self.plans.lock();
        let state = plans.get(plan_id)?;
        if let Some(error) = &state.persistence_error {
            return Some(format!("plan cost ledger unavailable: {error}"));
        }
        let policy = state.policy(policy);
        let ceiling = policy
            .ceiling_micro_usd
            .filter(|_| !policy.continue_on_exhaustion)?;
        if state.unpriced_calls > 0 {
            return Some(unpriced_plan_stop(state.unpriced_calls, ceiling));
        }
        state.exhaustion(ceiling)
    }

    /// Reserve capacity for one provider call of `plan_id`, failing at once
    /// when there is none.
    #[cfg(test)]
    pub(super) fn reserve(
        &self,
        plan_id: &str,
        policy: GraphPlanBudgetPolicy,
    ) -> Result<GraphPlanBudgetReservation<'_>> {
        self.try_reserve(plan_id, policy)
            .map_err(|refusal| refusal.error)
    }

    /// [`Self::reserve`], waiting while only reservations in flight leave the
    /// plan no capacity (bug-0bc2b4): a task that starts beside them waits
    /// for one to settle instead of failing. It fails once settled spend
    /// reaches the ceiling, and ends with a cancellation once `stopped`. The
    /// wait is logged when it starts and when the call proceeds (backlog
    /// 3102), never on each recheck.
    pub(super) async fn reserve_waiting(
        &self,
        plan_id: &str,
        policy: GraphPlanBudgetPolicy,
        stopped: impl Fn() -> bool,
    ) -> Result<GraphPlanBudgetReservation<'_>> {
        let mut waiting_since: Option<std::time::Instant> = None;
        loop {
            let capacity = self.capacity.notified();
            match self.try_reserve(plan_id, policy) {
                Ok(reservation) => {
                    if let Some(since) = waiting_since {
                        tracing::info!(
                            plan_id,
                            waited_ms = since.elapsed().as_millis() as u64,
                            "plan budget has room again: the waiting provider call proceeds"
                        );
                    }
                    return Ok(reservation);
                }
                Err(refusal) if !refusal.blocked => return Err(refusal.error),
                Err(_) if stopped() => {
                    return Err(RokoError::cancelled(format!(
                        "the run stopped while a task of plan `{plan_id}` waited for its budget"
                    )));
                }
                Err(_) => {
                    if waiting_since.is_none() {
                        let snapshot = self.snapshot(plan_id, policy);
                        tracing::info!(
                            plan_id,
                            spent_usd = snapshot.spent_usd,
                            reserved_usd = snapshot.reserved_usd,
                            ceiling_usd = snapshot.ceiling_usd.unwrap_or_default(),
                            "a provider call waits for plan budget that calls in flight hold"
                        );
                        waiting_since = Some(std::time::Instant::now());
                    }
                    let _ = tokio::time::timeout(RESERVE_RECHECK_INTERVAL, capacity).await;
                }
            }
        }
    }

    fn try_reserve(
        &self,
        plan_id: &str,
        policy: GraphPlanBudgetPolicy,
    ) -> std::result::Result<GraphPlanBudgetReservation<'_>, ReserveRefusal> {
        let mut plans = self.plans.lock();
        let state = plans.entry(plan_id.to_string()).or_default();
        if let Some(error) = &state.persistence_error {
            return Err(ReserveRefusal::failed(RokoError::Store(format!(
                "Graph cost ledger for plan `{plan_id}` is unavailable: {error}"
            ))));
        }
        let policy = state.policy(policy);

        let mut hold = None;
        let routing_budget_micro_usd = match policy.ceiling_micro_usd {
            None => None,
            Some(ceiling) if policy.continue_on_exhaustion => {
                Some(ceiling.saturating_sub(state.spent_micro_usd))
            }
            Some(ceiling) => {
                // A plan whose spend is unknown admits no further call
                // (decision 2110), as the daily ceiling does (bug-ae28ac).
                if state.unpriced_calls > 0 {
                    let stop = unpriced_plan_stop(state.unpriced_calls, ceiling);
                    return Err(ReserveRefusal::failed(RokoError::Config(stop)));
                }
                let committed = state
                    .spent_micro_usd
                    .saturating_add(state.reserved_micro_usd);
                let available = ceiling.saturating_sub(committed);
                // An attempt starts only with room for a few model calls
                // (bug-4fabd0). While attempts in flight hold what is left,
                // the plan may have room again once they settle, unless what
                // it has not spent is too little anyway.
                if available < state.attempt_floor(ceiling) {
                    return Err(match state.exhaustion(ceiling) {
                        None => ReserveRefusal {
                            error: RokoError::BudgetExceeded {
                                dimension: "plan_cost_micro_usd",
                                used: micro_usd_to_usize(committed),
                                limit: micro_usd_to_usize(ceiling),
                            },
                            blocked: true,
                        },
                        Some(exhausted) => {
                            ReserveRefusal::failed(RokoError::gateway("budget", false, exhausted))
                        }
                    });
                }
                let reserved_micro_usd = policy
                    .reservation_micro_usd()
                    .unwrap_or(available)
                    .min(available);
                let id = self
                    .next_hold
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                state.holds.insert(
                    id,
                    AttemptHold {
                        reserved_micro_usd,
                        ..AttemptHold::default()
                    },
                );
                state.reserved_micro_usd =
                    state.reserved_micro_usd.saturating_add(reserved_micro_usd);
                if let Some(checkpoint) = &state.checkpoint
                    && let Err(error) = checkpoint.persist(
                        state.spent_micro_usd,
                        state.reserved_micro_usd,
                        state.committed_holds(),
                    )
                {
                    state.release_hold(Some(id));
                    let message = format!("persist provider-cost reservation: {error:#}");
                    state.persistence_error = Some(message.clone());
                    return Err(ReserveRefusal::failed(RokoError::Store(message)));
                }
                hold = Some(id);
                Some(reserved_micro_usd)
            }
        };
        // Without a ceiling to enforce, the attempt's hold reserves nothing:
        // it keeps what its calls cost, so the checkpoint commits that with
        // each call and then the settled spend in its place, in one commit.
        // A reader of the checkpoint then counts each call once, whether or
        // not the attempt has settled (bug-80c642), and a resume after a
        // crash settles what the attempt spent (bug-b7f6a8).
        if hold.is_none() {
            let id = self
                .next_hold
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            state.holds.insert(
                id,
                AttemptHold {
                    tracks_only: true,
                    ..AttemptHold::default()
                },
            );
            hold = Some(id);
        }
        drop(plans);

        Ok(GraphPlanBudgetReservation {
            ledger: self,
            plan_id: plan_id.to_string(),
            hold,
            policy,
            routing_budget_micro_usd,
            settled: false,
        })
    }

    /// Settle a provider call of `plan_id` that cost `cost_usd`: add it to
    /// the plan's spend, and give back what the attempt's `hold` held. A call
    /// outside any attempt's hold (a failover refusal, a helper call) has no
    /// hold.
    pub(super) fn settle(&self, plan_id: &str, hold: Option<u64>, cost_usd: f64) -> Result<()> {
        if !cost_usd.is_finite() || cost_usd < 0.0 {
            self.release(plan_id, hold);
            let mut plans = self.plans.lock();
            let state = plans.entry(plan_id.to_string()).or_default();
            let message = format!("provider reported invalid cost {cost_usd:?}");
            state.persistence_error = Some(message.clone());
            return Err(RokoError::Store(message));
        }
        let cost_micro_usd = usd_to_micro_usd(cost_usd);
        let mut plans = self.plans.lock();
        let state = plans.entry(plan_id.to_string()).or_default();
        state.release_hold(hold);
        state.spent_micro_usd = state.spent_micro_usd.saturating_add(cost_micro_usd);
        let persisted = state.persist("actual provider cost");
        drop(plans);
        self.capacity.notify_waiters();
        persisted
    }

    /// The thresholds of `alert_at_percent` that `plan_id`'s settled spend
    /// crossed since the last call, against the policy's ceiling, lowest
    /// first (backlog 2116). Each threshold is returned once. One that the
    /// spend a resumed run restored had passed is not returned: the earlier
    /// process of the run announced it.
    fn take_threshold_alerts(
        &self,
        plan_id: &str,
        policy: GraphPlanBudgetPolicy,
        alert_at_percent: &[u8],
    ) -> Vec<PlanBudgetAlert> {
        let mut plans = self.plans.lock();
        let Some(state) = plans.get_mut(plan_id) else {
            return Vec::new();
        };
        let Some(ceiling) = state.policy(policy).ceiling_micro_usd else {
            return Vec::new();
        };
        let reached = |micro_usd: u64, percent: u8| {
            u128::from(micro_usd) * 100 >= u128::from(ceiling) * u128::from(percent)
        };
        let mut percents = alert_at_percent
            .iter()
            .copied()
            .filter(|percent| *percent > 0)
            .collect::<Vec<_>>();
        percents.sort_unstable();
        percents.dedup();
        let mut alerts = Vec::new();
        for percent in percents {
            let announced = state.alerted_percent.contains(&percent);
            if announced || !reached(state.spent_micro_usd, percent) {
                continue;
            }
            state.alerted_percent.push(percent);
            if !reached(state.restored_micro_usd, percent) {
                alerts.push(PlanBudgetAlert {
                    percent,
                    spent_usd: micro_usd_to_usd(state.spent_micro_usd),
                    ceiling_usd: micro_usd_to_usd(ceiling),
                });
            }
        }
        alerts
    }

    /// Raise `plan_id`'s ceiling under `policy` to `ceiling_micro_usd` for
    /// the rest of its run, keeping it in the plan's checkpoint, so a
    /// resume keeps it, and arm the plan's alerts again against it (backlog
    /// 2118). See [`PlanBudgetControl::raise`]. A raise that cannot be kept
    /// leaves the ledger unavailable, as any write it cannot persist does.
    fn raise_ceiling(
        &self,
        plan_id: &str,
        policy: GraphPlanBudgetPolicy,
        ceiling_micro_usd: u64,
    ) -> std::result::Result<PlanBudgetRaise, String> {
        if policy.continue_on_exhaustion {
            return Err(format!(
                "plan '{plan_id}' runs with --no-budget: it has no ceiling to raise"
            ));
        }
        let mut plans = self.plans.lock();
        let Some(state) = plans.get_mut(plan_id) else {
            return Err(format!("plan '{plan_id}' has not started"));
        };
        let Some(current) = state.policy(policy).ceiling_micro_usd else {
            return Err(format!("plan '{plan_id}' has no budget ceiling to raise"));
        };
        if ceiling_micro_usd <= current.max(state.spent_micro_usd) {
            return Err(format!(
                "${:.4} does not raise plan '{plan_id}': its ceiling is ${:.4} and it has \
                 spent ${:.4}",
                micro_usd_to_usd(ceiling_micro_usd),
                micro_usd_to_usd(current),
                micro_usd_to_usd(state.spent_micro_usd)
            ));
        }
        let holds = state.committed_holds();
        if let Some(checkpoint) = &mut state.checkpoint
            && let Err(error) = checkpoint.persist_raised_ceiling(
                ceiling_micro_usd,
                state.spent_micro_usd,
                state.reserved_micro_usd,
                holds,
            )
        {
            let message = format!("persist the raised plan ceiling: {error:#}");
            state.persistence_error = Some(message.clone());
            return Err(message);
        }
        state.raised_ceiling_micro_usd = Some(ceiling_micro_usd);
        state.alerted_percent.clear();
        state.restored_micro_usd = 0;
        let raise = PlanBudgetRaise {
            from_usd: micro_usd_to_usd(current),
            to_usd: micro_usd_to_usd(ceiling_micro_usd),
            spent_usd: micro_usd_to_usd(state.spent_micro_usd),
        };
        drop(plans);
        // A reservation waiting for capacity tries again.
        self.capacity.notify_waiters();
        Ok(raise)
    }

    /// Count a call of `plan_id` whose cost was never priced (backlog 2111).
    /// Under a plan ceiling the plan then admits no further call: its spend
    /// is unknown, so the ceiling cannot be enforced.
    pub(super) fn record_unpriced(&self, plan_id: &str) {
        let mut plans = self.plans.lock();
        let state = plans.entry(plan_id.to_string()).or_default();
        state.unpriced_calls = state.unpriced_calls.saturating_add(1);
    }

    /// Whether hold `hold` of `plan_id` may make its next model call, which
    /// is expected to cost as much as its last (bug-4fabd0). The hold must
    /// cover what its calls spent plus that call; it grows into the plan's
    /// unreserved budget as far as that reaches, then takes back what the
    /// attempts that started after it hold before their first call, beyond
    /// what an attempt starts with (bug-2110e8). `Err` says why not: the
    /// plan cannot pay for the call, or a call of the hold had no price.
    fn admit_call(
        &self,
        plan_id: &str,
        hold: u64,
        policy: GraphPlanBudgetPolicy,
    ) -> std::result::Result<(), String> {
        let mut plans = self.plans.lock();
        let Some(state) = plans.get_mut(plan_id) else {
            return Ok(());
        };
        state.admit_call(hold, policy)?;
        // The call goes ahead: the checkpoint records it in flight, at what
        // it is expected to cost, so that a crash during it is charged
        // (bug-b7f6a8). Without a ceiling to enforce, a crash is charged for
        // the calls that finished alone (bug-80c642).
        let costliest = state.costliest_call_micro_usd;
        let Some(held) = state.holds.get_mut(&hold).filter(|held| !held.tracks_only) else {
            return Ok(());
        };
        held.in_flight = true;
        held.in_flight_micro_usd = if held.last_call_micro_usd > 0 {
            held.last_call_micro_usd
        } else {
            costliest
        };
        state
            .persist("a model call in flight")
            .map_err(|error| error.to_string())
    }

    /// Record a model call of hold `hold` of `plan_id` that cost `cost_usd`,
    /// unknown when it was not `priced` (bug-4fabd0). The hold then keeps
    /// what its calls spent, a call that cost more than it held included,
    /// and room for one more call like this one; the rest goes back to the
    /// plan, for its other attempts.
    fn record_call(&self, plan_id: &str, hold: u64, cost_usd: f64, priced: bool) {
        let cost_micro_usd = usd_to_micro_usd(cost_usd);
        let mut plans = self.plans.lock();
        let Some(state) = plans.get_mut(plan_id) else {
            return;
        };
        let Some(held) = state.holds.get_mut(&hold) else {
            return;
        };
        held.spent_micro_usd = held.spent_micro_usd.saturating_add(cost_micro_usd);
        held.last_call_micro_usd = cost_micro_usd;
        held.unpriced |= !priced;
        held.called = true;
        held.in_flight = false;
        held.in_flight_micro_usd = 0;
        // A hold without a ceiling to enforce holds nothing back (bug-80c642).
        let kept = if held.tracks_only {
            0
        } else {
            held.reserved_micro_usd.clamp(
                held.spent_micro_usd,
                held.spent_micro_usd.saturating_add(cost_micro_usd),
            )
        };
        let before = std::mem::replace(&mut held.reserved_micro_usd, kept);
        state.reserved_micro_usd = state
            .reserved_micro_usd
            .saturating_sub(before)
            .saturating_add(kept);
        state.costliest_call_micro_usd = state.costliest_call_micro_usd.max(cost_micro_usd);
        // The checkpoint keeps what the attempt spent (bug-b7f6a8); a failure
        // is kept as the ledger's persistence error.
        let _ = state.persist("a model call's cost");
        drop(plans);
        if kept < before {
            self.capacity.notify_waiters();
        }
    }

    /// Mark the calls hold `hold` of `plan_id` recorded so far as on the
    /// plan's books: failover settled their dispatch as refused (bug-8bcd98).
    /// The checkpoint keeps the mark, so a resume after a crash charges the
    /// attempt only for its calls since, and never one of them twice
    /// (bug-b7f6a8). A failure is kept as the ledger's persistence error.
    fn book_recorded_calls(&self, plan_id: &str, hold: u64) {
        let mut plans = self.plans.lock();
        let Some(state) = plans.get_mut(plan_id) else {
            return;
        };
        let Some(held) = state.holds.get_mut(&hold) else {
            return;
        };
        held.booked_micro_usd = held.spent_micro_usd;
        let _ = state.persist("a refused dispatch's calls");
    }

    /// Name the attempt hold `hold` of `plan_id` belongs to, once it opens,
    /// and commit it, so a resume after a crash settles that attempt
    /// (bug-b7f6a8). A failure is kept as the ledger's persistence error.
    fn bind_attempt(&self, plan_id: &str, hold: u64, attempt_key: &str) {
        let mut plans = self.plans.lock();
        let Some(state) = plans.get_mut(plan_id) else {
            return;
        };
        if !state.holds.contains_key(&hold) {
            return;
        }
        state.hold_attempts.insert(hold, attempt_key.to_string());
        let _ = state.persist("the attempt of a budget hold");
    }

    /// The most hold `hold` of `plan_id` can still spend under `policy`: what
    /// it holds beyond its spend, and the plan's unreserved budget it could
    /// grow into (gap-e14344). `None` without a ceiling to hold against. It
    /// leaves out what the hold could take back from attempts that start
    /// after it (bug-2110e8): read as its agent starts, the hold is nearly
    /// always the newest.
    fn headroom(&self, plan_id: &str, hold: u64, policy: GraphPlanBudgetPolicy) -> Option<u64> {
        let plans = self.plans.lock();
        let state = plans.get(plan_id)?;
        let policy = state.policy(policy);
        let ceiling = policy
            .ceiling_micro_usd
            .filter(|_| !policy.continue_on_exhaustion)?;
        let held = state.holds.get(&hold)?;
        let unreserved = ceiling.saturating_sub(
            state
                .spent_micro_usd
                .saturating_add(state.reserved_micro_usd),
        );
        Some(
            held.reserved_micro_usd
                .saturating_sub(held.spent_micro_usd)
                .saturating_add(unreserved),
        )
    }

    /// What hold `hold` of `plan_id`'s model calls cost so far, and what its
    /// last one cost, in micro-USD: `(0, 0)` before its first call, or once it
    /// settled.
    fn hold_calls(&self, plan_id: &str, hold: u64) -> (u64, u64) {
        let plans = self.plans.lock();
        plans
            .get(plan_id)
            .and_then(|state| state.holds.get(&hold))
            .map_or((0, 0), |held| {
                (held.spent_micro_usd, held.last_call_micro_usd)
            })
    }

    /// What the attempts in flight spent on calls the plans' books do not
    /// hold yet, across every plan this ledger runs: the daily ceiling counts
    /// it (bug-219ca7). An attempt one of whose calls had no price makes it
    /// unknown.
    fn in_flight(&self) -> Unlogged {
        let plans = self.plans.lock();
        plans.values().flat_map(|state| state.holds.values()).fold(
            Unlogged::default(),
            |total, held| {
                total.plus(Unlogged {
                    micro_usd: held.spent_micro_usd.saturating_sub(held.booked_micro_usd),
                    unpriced_calls: usize::from(held.unpriced),
                })
            },
        )
    }

    fn release(&self, plan_id: &str, hold: Option<u64>) {
        if hold.is_none() {
            return;
        }
        let mut plans = self.plans.lock();
        if let Some(state) = plans.get_mut(plan_id) {
            state.release_hold(hold);
            // A failure is kept as the ledger's persistence error.
            let _ = state.persist("released provider-cost reservation");
        }
        drop(plans);
        self.capacity.notify_waiters();
    }

    #[cfg(test)]
    fn record_cost(&self, plan_id: &str, cost_usd: f64) {
        self.settle(plan_id, None, cost_usd)
            .expect("record test cost");
    }
}

pub(super) struct GraphPlanBudgetReservation<'a> {
    ledger: &'a GraphPlanBudgetLedger,
    plan_id: String,
    /// The attempt's hold on the plan budget, which holds nothing back
    /// without a ceiling to enforce (bug-80c642).
    hold: Option<u64>,
    policy: GraphPlanBudgetPolicy,
    routing_budget_micro_usd: Option<u64>,
    settled: bool,
}

impl GraphPlanBudgetReservation<'_> {
    pub(super) fn routing_budget_usd(&self) -> f64 {
        self.routing_budget_micro_usd
            .map_or(f64::INFINITY, micro_usd_to_usd)
    }

    /// What the attempt may spend on its model calls, which its agent's tool
    /// loop asks before each one (bug-4fabd0): the plan's budget, the day's
    /// when `daily` holds it to one (bug-219ca7), and its task's ceiling when
    /// `task` gives one (SL-02). Without a ceiling it refuses no call and sets
    /// no limit, and keeps what the calls cost (bug-80c642). `ledger` is the
    /// ledger this reservation was made in.
    pub(super) fn allowance(
        &self,
        ledger: &Arc<GraphPlanBudgetLedger>,
        daily: Option<Arc<GraphDailyView>>,
        task: Option<TaskCeiling>,
    ) -> Option<Arc<AttemptAllowance>> {
        debug_assert!(std::ptr::eq(Arc::as_ptr(ledger), self.ledger));
        let hold = self.hold?;
        Some(Arc::new(AttemptAllowance {
            ledger: Arc::clone(ledger),
            plan_id: self.plan_id.clone(),
            hold,
            policy: self.policy,
            daily,
            task,
            refusal: parking_lot::Mutex::new(None),
        }))
    }

    pub(super) fn settle(mut self, cost_usd: f64) -> Result<()> {
        let result = self.ledger.settle(&self.plan_id, self.hold, cost_usd);
        self.settled = true;
        result
    }

    /// Name the attempt this reservation holds the budget for, once it
    /// opens (bug-b7f6a8): a resume after a crash then settles that attempt
    /// with what its calls spent.
    pub(super) fn bind_attempt(&self, attempt_key: &str) {
        if let Some(hold) = self.hold {
            self.ledger.bind_attempt(&self.plan_id, hold, attempt_key);
        }
    }
}

impl Drop for GraphPlanBudgetReservation<'_> {
    fn drop(&mut self) {
        if !self.settled {
            self.ledger.release(&self.plan_id, self.hold);
        }
    }
}

/// What one attempt may spend on its model calls: its hold on the plan
/// budget (bug-4fabd0), within what the day has left (bug-219ca7) and its
/// task's ceiling (SL-02). Its agent's tool loop asks it before each model
/// call, and a call the plan, the day or the task cannot pay for is not made.
/// For an agent that runs its own loop, the attempt's watch tells it what the
/// call streamed and stops the call it refuses (gap-ca1c92).
#[derive(Debug)]
pub(super) struct AttemptAllowance {
    ledger: Arc<GraphPlanBudgetLedger>,
    plan_id: String,
    hold: u64,
    policy: GraphPlanBudgetPolicy,
    /// The day's ceiling, read again before each call; `None` without one.
    daily: Option<Arc<GraphDailyView>>,
    /// The task's ceiling; `None` without one.
    task: Option<TaskCeiling>,
    /// Why it refused a call, once it did.
    refusal: parking_lot::Mutex<Option<String>>,
}

impl AttemptAllowance {
    /// Why the allowance refused a model call of the attempt, once it did:
    /// the attempt then stopped for its plan's budget, the day's or its
    /// task's.
    pub(super) fn refusal(&self) -> Option<String> {
        self.refusal.lock().clone()
    }

    /// The calls the attempt recorded so far are on the plan's books:
    /// failover settled their dispatch as refused (bug-8bcd98), so a resume
    /// after a crash does not charge them again (bug-b7f6a8).
    pub(super) fn book_recorded_calls(&self) {
        self.ledger.book_recorded_calls(&self.plan_id, self.hold);
    }

    /// Why the task's ceiling admits no further model call of the attempt.
    fn task_refusal(&self) -> Option<String> {
        let task = self.task?;
        let (spent, last) = self.ledger.hold_calls(&self.plan_id, self.hold);
        task.refusal(spent, last)
    }
}

impl CallAllowance for AttemptAllowance {
    fn refuse_call(&self) -> Option<String> {
        // The day and the task first: a call the plan admits is marked in
        // flight.
        let refusal = match self.daily.as_deref().and_then(GraphDailyView::stop) {
            Some(stop) => daily_stop_text(&stop),
            None => match self.task_refusal() {
                Some(refusal) => refusal,
                None => self
                    .ledger
                    .admit_call(&self.plan_id, self.hold, self.policy)
                    .err()?,
            },
        };
        *self.refusal.lock() = Some(refusal.clone());
        Some(refusal)
    }

    fn record_call(&self, cost_usd: f64, priced: bool) {
        self.ledger
            .record_call(&self.plan_id, self.hold, cost_usd, priced);
    }

    /// The least the plan, the task and the day have left for the attempt.
    fn spend_limit_usd(&self) -> Option<f64> {
        let plan = self
            .ledger
            .headroom(&self.plan_id, self.hold, self.policy)
            .map(micro_usd_to_usd);
        let task = self.task.map(|task| {
            let (spent, _) = self.ledger.hold_calls(&self.plan_id, self.hold);
            micro_usd_to_usd(task.left_micro_usd(spent))
        });
        let day = self.daily.as_deref().and_then(GraphDailyView::left_usd);
        [plan, task, day].into_iter().flatten().reduce(f64::min)
    }
}

/// The task's ceiling ([`task_budget_ceiling_usd`], with S5's cut and M1's
/// scale) as one of its attempts holds it (SL-02), with what the task's
/// earlier attempts spent when this one was admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TaskCeiling {
    ceiling_micro_usd: u64,
    earlier_micro_usd: u64,
}

/// The keys that set a task's ceiling.
const TASK_CEILING_KEYS: &str = "budget.max_task_retry_usd, budget.max_task_usd";

impl TaskCeiling {
    /// A ceiling of `ceiling_usd` for an attempt of a task whose earlier
    /// attempts spent `earlier_micro_usd`; `None` when it is not a positive,
    /// finite amount (unlimited).
    pub(super) fn of(ceiling_usd: f64, earlier_micro_usd: u64) -> Option<Self> {
        (ceiling_usd.is_finite() && ceiling_usd > 0.0).then(|| Self {
            ceiling_micro_usd: usd_to_micro_usd(ceiling_usd).max(1),
            earlier_micro_usd,
        })
    }

    /// Why the attempt's next model call must not be made, once its calls
    /// spent `spent_micro_usd`, the last `last_micro_usd`: the task's spend
    /// reached the ceiling, or one more call like the last would pass it.
    fn refusal(self, spent_micro_usd: u64, last_micro_usd: u64) -> Option<String> {
        let ceiling = self.ceiling_micro_usd;
        let spent = self.earlier_micro_usd.saturating_add(spent_micro_usd);
        if spent >= ceiling {
            return Some(format!(
                "task budget exhausted: ${:.4} spent of the task's ${:.4} ceiling \
                 ({TASK_CEILING_KEYS})",
                micro_usd_to_usd(spent),
                micro_usd_to_usd(ceiling)
            ));
        }
        (spent.saturating_add(last_micro_usd) > ceiling).then(|| {
            format!(
                "task budget exhausted: the attempt's next model call would cost about ${:.4}, \
                 as much as its last, and only ${:.4} of the task's ${:.4} ceiling is left \
                 ({TASK_CEILING_KEYS})",
                micro_usd_to_usd(last_micro_usd),
                micro_usd_to_usd(ceiling - spent),
                micro_usd_to_usd(ceiling)
            )
        })
    }

    /// What is left of the ceiling once the attempt's calls spent
    /// `spent_micro_usd`.
    fn left_micro_usd(self, spent_micro_usd: u64) -> u64 {
        self.ceiling_micro_usd
            .saturating_sub(self.earlier_micro_usd.saturating_add(spent_micro_usd))
    }
}

/// Why an agent that keeps a spend limit of its own stopped there, as the
/// Claude CLI does at the `--max-budget-usd` its attempt gave it
/// (gap-e14344): its run ended `budget_exhausted`, in its own words. `None`
/// for any other end.
pub(super) fn own_budget_stop(dispatch: &crate::dispatch::AgentResultDispatch) -> Option<String> {
    let output = &dispatch.result.output;
    (output.tag("stop_reason") == Some("budget_exhausted")).then(|| {
        output
            .body
            .as_text()
            .unwrap_or("budget exhausted")
            .to_string()
    })
}

/// Effective per-task spend ceiling in USD (`0.0` = unlimited): the tighter
/// of `budget.max_task_usd` scaled by the tier multiplier and
/// `budget.max_task_retry_usd`.
pub(super) fn task_budget_ceiling_usd(
    budget: &roko_core::config::BudgetConfig,
    task: &TaskDef,
) -> f64 {
    [
        budget.task_limit_usd(&task.tier, task.model_hint.as_deref()),
        f64::from(budget.max_task_retry_usd),
    ]
    .into_iter()
    .filter(|limit| limit.is_finite() && *limit > 0.0)
    .reduce(f64::min)
    .unwrap_or(0.0)
}

/// The ground truth of S5's in-run budget cuts (8135): each cut's
/// `disturbance.inject` row in its run's `disturbances.jsonl`, whose
/// `start_resolution` is the task position the cut took effect at. The
/// controller never reads it (8119).
#[derive(Debug, Default)]
pub(super) struct CutGroundTruth {
    rows: parking_lot::Mutex<CutRows>,
}

#[derive(Debug, Default)]
struct CutRows {
    /// The cut whose row is written.
    recorded: Option<Arc<DisturbanceSpec>>,
    /// Cuts written so far, which number the next one's id.
    written: u64,
    /// Each run's writer, which numbers the run's rows.
    writers: HashMap<String, GroundTruthWriter>,
}

impl CutGroundTruth {
    /// Write the row of `cut`, which took effect at task position
    /// `position` of run `run_id`, unless it has one. Without a runs
    /// directory nothing is written; a failed write is logged.
    pub(super) fn record(
        &self,
        runs_dir: Option<&Path>,
        run_id: &str,
        cut: &Arc<DisturbanceSpec>,
        position: u64,
    ) {
        let mut rows = self.rows.lock();
        if let Some(recorded) = &rows.recorded
            && Arc::ptr_eq(recorded, cut)
        {
            return;
        }
        rows.recorded = Some(Arc::clone(cut));
        let Some(runs_dir) = runs_dir else {
            return;
        };
        rows.written += 1;
        let id = format!("dist-{}", rows.written);
        let effective = DisturbanceSpec {
            start_at: position,
            ..cut.as_ref().clone()
        };
        let ts = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let writer = rows
            .writers
            .entry(run_id.to_string())
            .or_insert_with(|| GroundTruthWriter::new(&runs_dir.join(run_id), run_id));
        let row = writer.record(
            DisturbanceEvent::Inject,
            &id,
            &effective,
            Origin::AdminRoute,
            &ts,
        );
        if let Err(error) = row {
            tracing::warn!(%error, run_id, "S5's budget cut has no ground-truth row");
        }
    }
}

/// Provider spend per task (`"{plan_id}/{task_id}"`), summed across every
/// attempt of the run, for per-task ceiling admission, and the process's
/// spend across all tasks, for the daily ceiling.
///
/// The run's retry state keeps each task's spend beside its Graph checkpoint
/// ([`GraphTaskDispatcher::record_task_spend`]), and a resumed run restores
/// it, so the ceiling counts every attempt of the run (gap-34b2ed).
#[derive(Debug, Default)]
pub(super) struct GraphTaskSpendLedger {
    /// This process's spend per task.
    tasks: parking_lot::Mutex<HashMap<String, u64>>,
    /// Calls roko could not price: they used tokens at $0, and no rate
    /// applies to their model.
    unpriced_calls: std::sync::atomic::AtomicUsize,
    /// Spend per task that earlier processes of a resumed run recorded. It
    /// counts toward the task's ceiling, not toward this process's spend.
    earlier: parking_lot::Mutex<HashMap<String, u64>>,
    /// Of this process's spend, what the rows it wrote to the costs log hold
    /// so far (bug-219ca7): an attempt's row is written when its feedback
    /// settles, after its checks, so until then the daily ceiling counts its
    /// spend from here.
    logged: parking_lot::Mutex<ProcessSpend>,
}

/// What this process has spent on provider calls so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ProcessSpend {
    micro_usd: u64,
    /// Calls whose cost was never priced.
    unpriced_calls: usize,
}

impl GraphTaskSpendLedger {
    /// Record one provider call of `task_key`, at the cost its usage
    /// reports. Unless `priced`, the call ran and reported no usage, and its
    /// $0 is an unknown cost; a call at a rate of 0 is priced, and free, and
    /// one on a model with no rate is counted at the fallback rate
    /// ([`GraphTaskDispatcher::dispatch_cost`], bug-1bc222, SL-02).
    pub(super) fn record(&self, task_key: &str, usage: &roko_core::Usage, priced: bool) {
        if !priced {
            self.unpriced_calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        self.record_usd(task_key, f64::from(usage.cost_usd));
    }

    fn record_usd(&self, task_key: &str, cost_usd: f64) {
        let cost_micro_usd = usd_to_micro_usd(cost_usd);
        if cost_micro_usd == 0 {
            return;
        }
        let mut tasks = self.tasks.lock();
        let spent = tasks.entry(task_key.to_string()).or_default();
        *spent = spent.saturating_add(cost_micro_usd);
    }

    /// Reject another attempt once the task's spend reaches `ceiling_usd`.
    /// A non-positive or non-finite ceiling means unlimited.
    pub(super) fn admit(&self, task_key: &str, ceiling_usd: f64) -> Result<()> {
        if !(ceiling_usd.is_finite() && ceiling_usd > 0.0) {
            return Ok(());
        }
        let ceiling_micro_usd = usd_to_micro_usd(ceiling_usd).max(1);
        let spent_micro_usd = self.task_total(task_key);
        if spent_micro_usd >= ceiling_micro_usd {
            return Err(RokoError::BudgetExceeded {
                dimension: "task_cost_micro_usd",
                used: micro_usd_to_usize(spent_micro_usd),
                limit: micro_usd_to_usize(ceiling_micro_usd),
            });
        }
        Ok(())
    }

    /// `task_key`'s spend over the run's attempts: this process's, and what
    /// earlier processes of a resumed run recorded.
    pub(super) fn task_total(&self, task_key: &str) -> u64 {
        let own = self.tasks.lock().get(task_key).copied().unwrap_or(0);
        let earlier = self.earlier.lock().get(task_key).copied().unwrap_or(0);
        own.saturating_add(earlier)
    }

    /// Count `micro_usd`, which an earlier process of a resumed run recorded
    /// for `task_key`, toward the task's ceiling (gap-34b2ed).
    pub(super) fn restore(&self, task_key: &str, micro_usd: u64) {
        self.earlier.lock().insert(task_key.to_string(), micro_usd);
    }

    /// Everything this process has recorded, across all tasks.
    pub(super) fn process_spend(&self) -> ProcessSpend {
        ProcessSpend {
            micro_usd: self
                .tasks
                .lock()
                .values()
                .fold(0, |total, spent| total.saturating_add(*spent)),
            unpriced_calls: self
                .unpriced_calls
                .load(std::sync::atomic::Ordering::Relaxed),
        }
    }

    /// A row of this process reached the costs log, for a call this ledger
    /// recorded at `cost_usd`, `priced` as it recorded it: the daily ceiling
    /// reads that spend from the log from now on.
    pub(super) fn record_logged(&self, cost_usd: f64, priced: bool) {
        let mut logged = self.logged.lock();
        logged.micro_usd = logged.micro_usd.saturating_add(usd_to_micro_usd(cost_usd));
        if !priced {
            logged.unpriced_calls = logged.unpriced_calls.saturating_add(1);
        }
    }

    /// What this process recorded that its rows in the costs log do not
    /// hold yet (bug-219ca7).
    pub(super) fn unlogged(&self) -> Unlogged {
        let spent = self.process_spend();
        let logged = *self.logged.lock();
        Unlogged {
            micro_usd: spent.micro_usd.saturating_sub(logged.micro_usd),
            unpriced_calls: spent.unpriced_calls.saturating_sub(logged.unpriced_calls),
        }
    }
}

/// `budget.max_daily_usd` at the Graph dispatch boundary and before every
/// model call of an attempt (bug-ae28ac, bug-219ca7).
///
/// Today's spend (the UTC calendar day, across every run and command that
/// records to `.roko/learn/costs.jsonl`) is read again from that log before
/// each dispatch and each model call ([`DailyCeiling`]), so what other
/// processes record meanwhile counts. To it the run adds what this process
/// spent that its own rows do not hold yet: settled calls whose attempt's
/// row is written once its feedback settles ([`GraphTaskSpendLedger::unlogged`]),
/// and the calls of attempts in flight ([`GraphPlanBudgetLedger::in_flight`]).
/// Another process's calls count once its rows land, so the day can
/// overshoot its ceiling by the calls running when it is reached.
///
/// A call whose cost was never priced, or a costs log that cannot be read,
/// makes the day's spend unknown, and an unknown spend counts as over the
/// ceiling: a money control fails closed.
#[derive(Debug)]
pub(super) struct GraphDailyBudget {
    /// The ceiling over the log the run writes, with the costs log and the
    /// `max_daily_usd` bits it was made for: made again when the dispatcher's
    /// config or feedback paths change ([`GraphTaskDispatcher::daily_view`]).
    ceiling: parking_lot::Mutex<Option<(Option<PathBuf>, u32, Arc<DailyCeiling>)>>,
    /// Which UTC calendar day it is: the clock's. A test fixes the day, so
    /// that the day it stamps the costs log with is the day the budget
    /// reads, even when the test runs across midnight UTC.
    today: fn() -> chrono::NaiveDate,
}

impl Default for GraphDailyBudget {
    fn default() -> Self {
        Self {
            ceiling: parking_lot::Mutex::new(None),
            today: || chrono::Utc::now().date_naive(),
        }
    }
}

/// What a run's dispatches and model calls are held to under
/// `budget.max_daily_usd` (see [`GraphDailyBudget`]).
#[derive(Debug)]
pub(super) struct GraphDailyView {
    ceiling: Arc<DailyCeiling>,
    task_spend: Arc<GraphTaskSpendLedger>,
    ledger: Arc<GraphPlanBudgetLedger>,
}

impl GraphDailyView {
    /// What this process spent that the log does not hold yet.
    fn unlogged(&self) -> Unlogged {
        self.task_spend.unlogged().plus(self.ledger.in_flight())
    }

    /// Why today admits no further model call, the log read again.
    fn stop(&self) -> Option<SpendStop> {
        self.ceiling.admit(self.unlogged()).err()
    }

    /// What today has left, in USD, the log read again; `None` once it
    /// admits no further call.
    fn left_usd(&self) -> Option<f64> {
        self.ceiling.admit(self.unlogged()).ok().flatten()
    }

    /// [`Self::stop`], reading the log off the runtime's threads.
    async fn stop_async(&self) -> Option<SpendStop> {
        self.ceiling.admit_async(self.unlogged()).await.err()
    }
}

/// What a dispatch the day refuses fails with: a spent day as a
/// `BudgetExceeded`, an unknown spend or a malformed ceiling as a config
/// error that says how to go on.
fn daily_stop_error(stop: &SpendStop) -> RokoError {
    match stop {
        SpendStop::DaySpent {
            spent_micro_usd,
            ceiling_micro_usd,
        } => RokoError::BudgetExceeded {
            dimension: "daily spend in micro-USD (budget.max_daily_usd)",
            used: micro_usd_to_usize(*spent_micro_usd),
            limit: micro_usd_to_usize(*ceiling_micro_usd),
        },
        stop => RokoError::Config(daily_stop_text(stop)),
    }
}

/// `stop` as a plan run says it: an unknown spend says the run can go on
/// with `--no-budget`.
fn daily_stop_text(stop: &SpendStop) -> String {
    match stop {
        SpendStop::DayUnpriced { .. } | SpendStop::DayUnreadable { .. } => {
            format!("{stop}, or run the plan with --no-budget")
        }
        stop => stop.to_string(),
    }
}

/// Why a plan under `ceiling_micro_usd` admits no further call once `calls`
/// of its calls settled unpriced (decision 2110, backlog 2111).
fn unpriced_plan_stop(calls: usize, ceiling_micro_usd: u64) -> String {
    format!(
        "plan budget cannot be enforced: {calls} unpriced call(s) against max_plan_usd = ${:.4}; \
         give their models a price in [models], or run with --no-budget",
        micro_usd_to_usd(ceiling_micro_usd)
    )
}

impl GraphTaskDispatcher {
    /// S5's in-run ceiling overlay, which every task budget admission reads
    /// (8135). The demo's disturbance route sets its cut on a showcase run.
    #[must_use]
    pub fn ceiling_overlay(&self) -> CeilingOverlay {
        self.ceiling_overlay.clone()
    }

    /// Share `overlay`, whose cut whoever runs the plan may set (8135).
    #[must_use]
    pub fn with_ceiling_overlay(mut self, overlay: CeilingOverlay) -> Self {
        self.ceiling_overlay = overlay;
        self
    }

    /// The share of task `task_key`'s ceiling that S5's in-run overlay leaves
    /// at the task's position (8135): the cut's factor from the position it
    /// took effect at, else 1. The first admission a cut covers writes its
    /// ground truth to the run's `disturbances.jsonl`.
    pub(super) fn budget_cut(&self, task_key: &str, ctx: &CellContext) -> f64 {
        let position = self.ceiling_overlay.position(task_key);
        let Some((cut, factor)) = self.ceiling_overlay.cut_at(position) else {
            return 1.0;
        };
        let runs_dir = self.feedback.runs_dir.as_deref();
        let run_id = self.attempts.run_id(ctx);
        self.cut_ground_truth
            .record(runs_dir, run_id, &cut, position);
        factor
    }

    /// The handle through which `roko plan budget raise` raises the ceiling
    /// of a plan this dispatcher runs (backlog 2118).
    #[must_use]
    pub fn plan_budget_control(&self) -> PlanBudgetControl {
        PlanBudgetControl {
            ledger: Arc::clone(&self.budget_ledger),
            policy: self.budget_policy,
        }
    }

    /// Say once, at run start, what each provider call reserves when the
    /// plan budget has no turn cap, and how many calls fit at once (backlog
    /// 3102).
    pub fn announce_call_reservation(&self) {
        let policy = self.budget_policy;
        if policy.turn_cap_micro_usd.is_some() || policy.continue_on_exhaustion {
            return;
        }
        if let Some(reserve_usd) = policy.call_reservation_usd() {
            tracing::info!(
                reserve_usd,
                calls_at_once = policy.concurrent_calls,
                "no [budget] max_turn_usd: each provider call reserves its share of the plan budget"
            );
        }
    }

    /// Announce each `budget.alert_at_percent` threshold of `plan_id`'s
    /// ceiling that its settled spend crossed since the last call (backlog
    /// 2116): one warning line and one `budget_alert` Inbox item per
    /// threshold, once. Alerts only notify: the plan still stops at its
    /// ceiling.
    pub(super) fn announce_budget_alerts(&self, plan_id: &str) {
        let alerts = self.budget_ledger.take_threshold_alerts(
            plan_id,
            self.budget_policy,
            &self.config.budget.alert_at_percent,
        );
        for alert in alerts {
            let summary = alert.summary(plan_id);
            tracing::warn!(
                plan_id,
                percent = alert.percent,
                spent_usd = alert.spent_usd,
                ceiling_usd = alert.ceiling_usd,
                "budget alert: {summary}"
            );
            if let Some(tui) = &self.tui_bridge {
                let category = InboxCategory::BudgetAlert;
                tui.inbox_item(
                    &alert.item_id(plan_id),
                    category,
                    inbox_routing(category).urgency,
                    &summary,
                );
            }
        }
    }

    /// Whether `target`'s model must not be called because this run is held
    /// to a plan or daily cap and roko has no price for it: no row in the
    /// price snapshot, no `[models.*]` rates and no built-in rate
    /// (gap-8548e3). Such a call would count at the fallback rate, the
    /// priciest model's (SL-02), so the cap would bind on a guess; a run
    /// whose only cap is its tasks' ceiling calls it at that estimate.
    /// Failover passes it over before any call. Never without a cap
    /// (`--no-budget`), and never for the Claude CLI, which reports what each
    /// of its runs cost.
    pub(super) fn unpriced_under_cap(
        &self,
        target: &crate::dispatch::ProviderDispatchSpec,
    ) -> bool {
        target.provider_kind != roko_core::agent::ProviderKind::ClaudeCli
            && self.holds_a_cap()
            && !crate::dispatch::pricing::model_has_price(
                self.pricing_snapshot().as_deref(),
                target.model_profile.as_ref(),
                &target.model_slug,
            )
    }

    /// Whether a budget cap bounds this run's spend: a plan ceiling, or
    /// `budget.max_daily_usd`, unless `--no-budget` lifted them.
    fn holds_a_cap(&self) -> bool {
        let policy = self.budget_policy;
        !policy.continue_on_exhaustion
            && (policy.ceiling_micro_usd.is_some() || self.daily_view().is_some())
    }

    /// Record a provider call of `plan_id/task_id` toward the task's ceiling,
    /// and keep the task's spend with the run's retry state, so a resumed run
    /// counts it as well (gap-34b2ed). `priced` says whether the call's cost
    /// is known, as its cost row does: one that is not leaves the day's and
    /// the plan's spend unknown (backlog 2111), and one at a rate of 0 is
    /// free (bug-1bc222).
    pub(super) fn record_task_spend(
        &self,
        plan_id: &str,
        task_id: &str,
        usage: &roko_core::Usage,
        priced: bool,
    ) {
        let key = format!("{plan_id}/{task_id}");
        self.task_spend.record(&key, usage, priced);
        if !priced {
            self.budget_ledger.record_unpriced(plan_id);
        }
        let spent = self.task_spend.task_total(&key);
        self.gate_retry_context
            .set_task_spend(plan_id, task_id, spent);
    }

    /// [`Self::record_task_spend`] for the provider call behind `dispatch`,
    /// priced as [`Self::dispatch_cost`] judges it.
    pub(super) fn record_dispatch_spend(
        &self,
        plan_id: &str,
        task_id: &str,
        dispatch: &crate::dispatch::AgentResultDispatch,
    ) {
        let priced = self.dispatch_cost(dispatch).priced;
        self.record_task_spend(plan_id, task_id, &dispatch.result.usage, priced);
    }

    /// Read today's spend so far from the costs log, off the runtime's
    /// threads, so that a run whose day is already spent starts no task
    /// ([`Self::plan_dispatch_stop`]), and the first model call reads only
    /// what was appended since.
    pub async fn prime_daily_budget(&self) {
        if let Some(view) = self.daily_view() {
            let _ = view.stop_async().await;
        }
    }

    /// Refuse a provider dispatch once today's spend reached
    /// `budget.max_daily_usd`, the log read again: a policy that continues
    /// on exhaustion only warns, and `--no-budget` disables the check.
    pub(super) async fn admit_daily_budget(&self, spec: &TaskExecutionSpec) -> Result<()> {
        let policy = self.budget_policy;
        if policy.continue_on_exhaustion && policy.ceiling_micro_usd.is_none() {
            return Ok(());
        }
        let Some(view) = self.daily_view() else {
            return Ok(());
        };
        let Some(stop) = view.stop_async().await else {
            return Ok(());
        };
        if policy.continue_on_exhaustion {
            tracing::warn!(
                plan_id = %spec.plan_id,
                task = %spec.title,
                "{stop}; continuing, as the plan's budget policy allows"
            );
            return Ok(());
        }
        tracing::warn!(
            plan_id = %spec.plan_id,
            task = %spec.title,
            "{stop}; refusing the provider dispatch"
        );
        Err(daily_stop_error(&stop))
    }

    /// Why no further task may start today under `budget.max_daily_usd`,
    /// the log read again.
    pub(super) fn daily_dispatch_stop(&self) -> Option<String> {
        if self.budget_policy.continue_on_exhaustion {
            return None;
        }
        self.daily_view()?.stop().map(|stop| daily_stop_text(&stop))
    }

    /// What this run's dispatches and model calls are held to under
    /// `budget.max_daily_usd`, over the costs log the run writes (none in a
    /// run that writes no costs log: then it counts this process's spend
    /// alone); `None` without a daily ceiling.
    pub(super) fn daily_view(&self) -> Option<GraphDailyView> {
        let max_daily_usd = self.config.budget.max_daily_usd;
        let costs_path = self.feedback.costs_path.clone();
        let ceiling = {
            let mut cached = self.daily_budget.ceiling.lock();
            match &*cached {
                Some((path, bits, ceiling))
                    if *path == costs_path && *bits == max_daily_usd.to_bits() =>
                {
                    Arc::clone(ceiling)
                }
                _ => {
                    let ceiling = match &costs_path {
                        Some(path) => DailyCeiling::at(path, max_daily_usd),
                        None => DailyCeiling::without_log(max_daily_usd),
                    };
                    let ceiling = Arc::new(ceiling.with_today(self.daily_budget.today));
                    *cached = Some((costs_path, max_daily_usd.to_bits(), Arc::clone(&ceiling)));
                    ceiling
                }
            }
        };
        (!ceiling.is_off()).then(|| GraphDailyView {
            ceiling,
            task_spend: Arc::clone(&self.task_spend),
            ledger: Arc::clone(&self.budget_ledger),
        })
    }

    /// What an attempt's model calls are held to under `budget.max_daily_usd`
    /// (bug-219ca7): `None` without a daily ceiling, or under a policy that
    /// continues on exhaustion.
    pub(super) fn attempt_daily_view(&self) -> Option<Arc<GraphDailyView>> {
        if self.budget_policy.continue_on_exhaustion {
            return None;
        }
        self.daily_view().map(Arc::new)
    }
}

fn usd_to_micro_usd(value: f64) -> u64 {
    if !value.is_finite() || value <= 0.0 {
        return 0;
    }
    (value * MICRO_USD_PER_USD).round() as u64
}

/// `value` millionths of one USD, in USD.
pub(crate) fn micro_usd_to_usd(value: u64) -> f64 {
    value as f64 / MICRO_USD_PER_USD
}

fn micro_usd_to_usize(value: u64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

pub(super) fn effective_routing_budget(context_remaining: Option<f64>, plan_remaining: f64) -> f64 {
    let context_remaining = context_remaining
        .filter(|value| value.is_finite())
        .map_or(f64::INFINITY, |value| value.max(0.0));
    context_remaining.min(plan_remaining)
}

#[cfg(test)]
mod tests {
    use roko_core::agent::ProviderKind;
    use roko_core::config::schema::{ModelProfile, ProviderConfig};
    use roko_core::dashboard_snapshot::UrgencyLevel;
    use tempfile::tempdir;

    use super::*;
    use crate::graph_task_dispatch::tests::{
        FIXTURE_HANG_GUARD_SECS, STREAMS_THEN_TIMES_OUT_PROVIDER, TIMEOUT_SECS_UNDER_LOAD,
        VERIFY_PROVIDER, batch_ctx, cli_provider, final_turn, jsonl_rows_where,
        make_bare_dispatcher, make_batch_dispatcher, make_scripted_batch_dispatcher, make_spec,
        make_task_def, model, recording_feedback, spawn_openai_mock, tool_call_turn, verify_step,
    };
    use crate::state_hub::StateHub;

    /// bug-b7f6a8: an attempt's hold reaches its plan's checkpoint with each
    /// call it admits and records: what its calls spent, and the call it has
    /// in flight, at what that call is expected to cost. A process that
    /// stops mid-attempt leaves both for a resume to settle.
    #[test]
    fn an_attempts_calls_reach_the_checkpoint_as_they_happen() {
        let dir = tempdir().expect("tempdir");
        let mut graph = roko_graph::Graph::new(roko_graph::GraphMetadata {
            name: "plan-a".to_string(),
            ..roko_graph::GraphMetadata::default()
        });
        graph
            .add_node(roko_graph::Node {
                id: "task-1".to_string(),
                cell_type: "task-executor".to_string(),
                config: toml::Value::Table(toml::map::Map::new()),
                inputs: Vec::new(),
                outputs: Vec::new(),
                execution_class: roko_graph::ExecutionClass::Activity,
                exclusive: Vec::new(),
            })
            .expect("node");
        let mut checkpoint = crate::graph_checkpoint::prepare_graph_checkpoint(
            dir.path(),
            None,
            "plan-a",
            1,
            &graph,
            false,
            false,
        )
        .expect("checkpoint");
        let manifest = checkpoint.paths().manifest.clone();
        let committed = || -> serde_json::Value {
            let manifest: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&manifest).expect("manifest"))
                    .expect("parse manifest");
            manifest["committed"].clone()
        };
        let ledger = Arc::new(GraphPlanBudgetLedger::default());
        ledger
            .attach_checkpoint("plan-a", checkpoint.take_cost_ledger())
            .expect("attach the ledger");
        let policy = GraphPlanBudgetPolicy::from_ceiling(1.0, false);
        let reservation = ledger.reserve("plan-a", policy).expect("reserve");
        let key = "run-1:plan-a:task-1:1";
        reservation.bind_attempt(key);
        let allowance = reservation
            .allowance(&ledger, None, None)
            .expect("a ceiling gives the attempt an allowance");
        // The hold is committed with its attempt.
        assert_eq!(committed()["holds"][0]["attempt_key"], key);
        assert!(committed()["holds"][0]["in_flight"].is_null());

        // A call it admits is committed in flight: the first at no known
        // cost, since nothing has a price yet.
        assert_eq!(allowance.refuse_call(), None);
        assert_eq!(committed()["holds"][0]["in_flight"], true);
        assert!(committed()["holds"][0]["in_flight_micro_usd"].is_null());
        // Its cost, once recorded, is committed as the hold's spend.
        allowance.record_call(0.041, true);
        assert!(committed()["holds"][0]["in_flight"].is_null());
        assert_eq!(committed()["holds"][0]["spent_micro_usd"], 41_000);
        // The next call is expected to cost as much as the last.
        assert_eq!(allowance.refuse_call(), None);
        assert_eq!(committed()["holds"][0]["in_flight_micro_usd"], 41_000);
        allowance.record_call(0.041, true);

        // Settling the attempt drops its hold: its spend is the plan's.
        drop(allowance);
        reservation.settle(0.082).expect("settle");
        let settled = committed();
        assert!(settled["holds"].is_null());
        assert_eq!(settled["spent_micro_usd"], 82_000);
        assert_eq!(settled["reserved_micro_usd"], 0);
    }

    /// bug-80c642: a plan without a ceiling holds nothing back, but its
    /// checkpoint still commits what each attempt in flight has spent, with
    /// each call, and then the settled spend in its place, in one commit. A
    /// reader of the checkpoint alone, the plan's settled spend and each
    /// hold's, counts every call once, and the figure never falls.
    #[test]
    fn a_plan_without_a_ceiling_commits_its_attempts_spend_too() {
        let dir = tempdir().expect("tempdir");
        let mut graph = roko_graph::Graph::new(roko_graph::GraphMetadata {
            name: "plan-a".to_string(),
            ..roko_graph::GraphMetadata::default()
        });
        graph
            .add_node(roko_graph::Node {
                id: "task-1".to_string(),
                cell_type: "task-executor".to_string(),
                config: toml::Value::Table(toml::map::Map::new()),
                inputs: Vec::new(),
                outputs: Vec::new(),
                execution_class: roko_graph::ExecutionClass::Activity,
                exclusive: Vec::new(),
            })
            .expect("node");
        let mut checkpoint = crate::graph_checkpoint::prepare_graph_checkpoint(
            dir.path(),
            None,
            "plan-a",
            1,
            &graph,
            false,
            false,
        )
        .expect("checkpoint");
        let manifest = checkpoint.paths().manifest.clone();
        let committed = || -> serde_json::Value {
            let manifest: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&manifest).expect("manifest"))
                    .expect("parse manifest");
            manifest["committed"].clone()
        };
        // What the checkpoint says the plan spent: its settled spend and what
        // its holds' calls cost.
        let spent = || {
            let committed = committed();
            let held: u64 = committed["holds"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|hold| {
                    let micro = |field: &str| hold[field].as_u64().unwrap_or(0);
                    micro("spent_micro_usd").saturating_sub(micro("booked_micro_usd"))
                })
                .sum();
            committed["spent_micro_usd"].as_u64().expect("spent") + held
        };
        let ledger = Arc::new(GraphPlanBudgetLedger::default());
        ledger
            .attach_checkpoint("plan-a", checkpoint.take_cost_ledger())
            .expect("attach the ledger");
        let policy = GraphPlanBudgetPolicy::unlimited();
        let reservation = ledger.reserve("plan-a", policy).expect("reserve");
        let key = "run-1:plan-a:task-1:1";
        reservation.bind_attempt(key);
        let allowance = reservation
            .allowance(&ledger, None, None)
            .expect("the attempt's calls reach its hold");
        let mut seen = vec![spent()];
        for _ in 0..2 {
            assert_eq!(allowance.refuse_call(), None, "nothing is held back");
            allowance.record_call(0.041, true);
            seen.push(spent());
        }
        assert_eq!(committed()["holds"][0]["attempt_key"], key);
        assert_eq!(committed()["reserved_micro_usd"], 0, "nothing is reserved");
        assert_eq!(allowance.spend_limit_usd(), None, "nothing limits it");
        drop(allowance);
        reservation.settle(0.082).expect("settle");
        seen.push(spent());
        assert!(committed()["holds"].is_null(), "{}", committed());
        assert_eq!(seen, [0, 41_000, 82_000, 82_000]);
    }

    /// bug-b7f6a8 with bug-8bcd98: a crash books each call of a try once, at
    /// what is known of it. The try's first dispatch made a call, then failed
    /// on a rate limit, which its tool loop records at a known $0, and
    /// failover settled that dispatch as refused, on the plan's books. The
    /// next dispatch's call was in flight when the process stopped. The
    /// resume charges the try for that call alone, at its estimate: neither
    /// the refused dispatch's calls again, nor an estimate for the call that
    /// failed.
    #[test]
    fn a_crash_after_a_refused_dispatch_charges_each_call_once() {
        let dir = tempdir().expect("tempdir");
        let mut graph = roko_graph::Graph::new(roko_graph::GraphMetadata {
            name: "plan-a".to_string(),
            ..roko_graph::GraphMetadata::default()
        });
        graph
            .add_node(roko_graph::Node {
                id: "task-1".to_string(),
                cell_type: "task-executor".to_string(),
                config: toml::Value::Table(toml::map::Map::new()),
                inputs: Vec::new(),
                outputs: Vec::new(),
                execution_class: roko_graph::ExecutionClass::Activity,
                exclusive: Vec::new(),
            })
            .expect("node");
        let prepare = || {
            crate::graph_checkpoint::prepare_graph_checkpoint(
                dir.path(),
                None,
                "plan-a",
                1,
                &graph,
                false,
                false,
            )
        };
        let mut checkpoint = prepare().expect("checkpoint");
        let manifest = checkpoint.paths().manifest.clone();
        let committed = || -> serde_json::Value {
            let manifest: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&manifest).expect("manifest"))
                    .expect("parse manifest");
            manifest["committed"].clone()
        };
        let ledger = Arc::new(GraphPlanBudgetLedger::default());
        ledger
            .attach_checkpoint("plan-a", checkpoint.take_cost_ledger())
            .expect("attach the ledger");
        let policy = GraphPlanBudgetPolicy::from_ceiling(1.0, false);
        let reservation = ledger.reserve("plan-a", policy).expect("reserve");
        reservation.bind_attempt("run-1:plan-a:task-1:1");
        let allowance = reservation
            .allowance(&ledger, None, None)
            .expect("a ceiling gives the attempt an allowance");

        // The first dispatch: a call that answered, then one a rate limit
        // failed, which is in flight no longer.
        assert_eq!(allowance.refuse_call(), None);
        allowance.record_call(0.1, true);
        assert_eq!(allowance.refuse_call(), None);
        allowance.record_call(0.0, true);
        assert!(committed()["holds"][0]["in_flight"].is_null());
        // Failover settles it as refused, on the plan's books.
        ledger
            .settle("plan-a", None, 0.1)
            .expect("settle the refused dispatch");
        allowance.book_recorded_calls();
        // The next dispatch's call is in flight, at the plan's costliest call,
        // when the process stops.
        assert_eq!(allowance.refuse_call(), None);
        let stopped = committed();
        assert_eq!(stopped["spent_micro_usd"], 100_000);
        assert_eq!(stopped["holds"][0]["booked_micro_usd"], 100_000);
        assert_eq!(stopped["holds"][0]["in_flight_micro_usd"], 100_000);
        // The process stops: nothing settles or releases the hold.
        std::mem::forget(reservation);
        drop(allowance);
        drop(ledger);
        drop(checkpoint);

        let resumed = prepare().expect("an attempt left in flight resumes");
        let settled = resumed.settled_holds().expect("the hold is settled");
        assert_eq!(
            settled.charged_micro_usd, 100_000,
            "the call in flight alone"
        );
        assert_eq!(resumed.restored_spend_micro_usd(), 200_000);
    }

    /// What committing a hold costs, per call (bug-b7f6a8): each admitted and
    /// each recorded call commits the ledger and the manifest. Prints the
    /// mean; run it with `--ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn measure_a_hold_commit() {
        let dir = tempdir().expect("tempdir");
        let mut graph = roko_graph::Graph::new(roko_graph::GraphMetadata {
            name: "plan-a".to_string(),
            ..roko_graph::GraphMetadata::default()
        });
        graph
            .add_node(roko_graph::Node {
                id: "task-1".to_string(),
                cell_type: "task-executor".to_string(),
                config: toml::Value::Table(toml::map::Map::new()),
                inputs: Vec::new(),
                outputs: Vec::new(),
                execution_class: roko_graph::ExecutionClass::Activity,
                exclusive: Vec::new(),
            })
            .expect("node");
        let mut checkpoint = crate::graph_checkpoint::prepare_graph_checkpoint(
            dir.path(),
            None,
            "plan-a",
            1,
            &graph,
            false,
            false,
        )
        .expect("checkpoint");
        let ledger = Arc::new(GraphPlanBudgetLedger::default());
        ledger
            .attach_checkpoint("plan-a", checkpoint.take_cost_ledger())
            .expect("attach the ledger");
        // Three attempts in flight, as a 3-wide run has, each holding its
        // share of the ceiling.
        let policy = GraphPlanBudgetPolicy::from_ceiling(100.0, false).with_concurrent_calls(3);
        let reservations: Vec<_> = (1..=3)
            .map(|task| {
                let reservation = ledger.reserve("plan-a", policy).expect("reserve");
                reservation.bind_attempt(&format!("run-1:plan-a:task-{task}:1"));
                reservation
            })
            .collect();
        let allowances: Vec<_> = reservations
            .iter()
            .map(|reservation| {
                reservation
                    .allowance(&ledger, None, None)
                    .expect("allowance")
            })
            .collect();
        let calls = 200_u32;
        let started = std::time::Instant::now();
        for call in 0..calls {
            let allowance = &allowances[call as usize % allowances.len()];
            assert_eq!(allowance.refuse_call(), None);
            allowance.record_call(0.001, true);
        }
        let per_commit = started.elapsed() / (2 * calls);
        eprintln!(
            "hold commit: {per_commit:?} each, over {} commits",
            2 * calls
        );
    }

    #[test]
    fn plan_budget_blocks_at_ceiling_and_is_isolated_by_plan() {
        let ledger = GraphPlanBudgetLedger::default();
        let policy = GraphPlanBudgetPolicy::from_ceiling(0.50, false);

        ledger.record_cost("plan-a", 0.20);
        let before = ledger.snapshot("plan-a", policy);
        assert_eq!(before.spent_usd, 0.20);
        assert_eq!(before.remaining_usd(), 0.30);
        assert!(!before.exhausted);
        assert!(!before.dispatch_blocked);

        ledger.record_cost("plan-a", 0.30);
        let exhausted = ledger.snapshot("plan-a", policy);
        assert_eq!(exhausted.spent_usd, 0.50);
        assert!(exhausted.exhausted);
        assert!(exhausted.dispatch_blocked);

        assert_eq!(
            ledger.snapshot("plan-b", policy).spent_usd,
            0.0,
            "cost accounting must remain isolated by plan"
        );
    }

    #[test]
    fn explicit_override_observes_exhaustion_without_blocking() {
        let ledger = GraphPlanBudgetLedger::default();
        let policy = GraphPlanBudgetPolicy::from_ceiling(0.10, true);
        ledger.record_cost("plan-a", 0.25);

        let snapshot = ledger.snapshot("plan-a", policy);
        assert!(snapshot.exhausted);
        assert!(!snapshot.dispatch_blocked);
        assert_eq!(snapshot.remaining_usd(), 0.0);
        assert!(
            ledger.reserve("plan-a", policy).is_ok(),
            "explicit override must continue admitting calls after exhaustion"
        );
    }

    #[test]
    fn unlimited_policy_never_reserves_or_blocks() {
        let ledger = GraphPlanBudgetLedger::default();
        let policy = GraphPlanBudgetPolicy::unlimited();
        let reservations = (0..8)
            .map(|_| {
                ledger
                    .reserve("plan-a", policy)
                    .expect("unlimited admission")
            })
            .collect::<Vec<_>>();

        let snapshot = ledger.snapshot("plan-a", policy);
        assert_eq!(snapshot.reserved_usd, 0.0);
        assert!(!snapshot.exhausted);
        assert!(!snapshot.dispatch_blocked);
        assert!(snapshot.remaining_usd().is_infinite());
        drop(reservations);
    }

    #[test]
    fn routing_uses_the_tighter_context_or_plan_budget() {
        assert_eq!(effective_routing_budget(Some(0.40), 0.25), 0.25);
        assert_eq!(effective_routing_budget(Some(0.10), 0.25), 0.10);
        assert_eq!(effective_routing_budget(None, 0.25), 0.25);
        assert_eq!(effective_routing_budget(Some(-1.0), f64::INFINITY), 0.0);
    }

    #[test]
    fn only_settled_spend_at_the_ceiling_stops_dispatch() {
        let ledger = GraphPlanBudgetLedger::default();
        let policy = GraphPlanBudgetPolicy::from_ceiling(0.10, false);
        assert_eq!(ledger.dispatch_stop("plan-a", policy), None);

        // A reservation of the whole remaining budget blocks further
        // reservations but does not stop the plan.
        let reservation = ledger.reserve("plan-a", policy).expect("reservation");
        assert!(ledger.snapshot("plan-a", policy).dispatch_blocked);
        assert_eq!(ledger.dispatch_stop("plan-a", policy), None);

        reservation.settle(0.10).expect("settle at the ceiling");
        let stop = ledger
            .dispatch_stop("plan-a", policy)
            .expect("spent plan stops");
        assert!(stop.starts_with("plan budget exhausted"), "{stop}");
        assert_eq!(
            ledger.dispatch_stop("plan-a", GraphPlanBudgetPolicy::from_ceiling(0.10, true)),
            None,
            "an explicit override keeps the plan going"
        );
    }

    #[test]
    fn invalid_provider_cost_fails_closed() {
        let ledger = GraphPlanBudgetLedger::default();
        let policy = GraphPlanBudgetPolicy::from_ceiling(1.0, false);
        let reservation = ledger.reserve("plan-a", policy).expect("reservation");
        assert!(reservation.settle(f64::NAN).is_err());

        let snapshot = ledger.snapshot("plan-a", policy);
        assert_eq!(snapshot.spent_usd, 0.0);
        assert_eq!(snapshot.reserved_usd, 0.0);
        assert!(snapshot.dispatch_blocked);
        assert!(ledger.reserve("plan-a", policy).is_err());
    }

    /// backlog 2116: each alert threshold is announced once, lowest first,
    /// against the ceiling. A resumed run does not announce again the
    /// thresholds that the spend it restored had passed; no ceiling, or an
    /// empty list, announces nothing.
    #[test]
    fn threshold_alerts_are_announced_once_and_not_again_on_resume() {
        let policy = GraphPlanBudgetPolicy::from_ceiling(1.0, false);
        let thresholds = [80, 50, 50, 0];
        let take = |ledger: &GraphPlanBudgetLedger, policy: GraphPlanBudgetPolicy| -> Vec<u8> {
            ledger
                .take_threshold_alerts("plan-a", policy, &thresholds)
                .into_iter()
                .map(|alert| alert.percent)
                .collect()
        };
        let ledger = GraphPlanBudgetLedger::default();
        ledger.record_cost("plan-a", 0.49);
        assert!(take(&ledger, policy).is_empty());
        ledger.record_cost("plan-a", 0.40);
        assert_eq!(take(&ledger, policy), [50, 80]);
        assert!(take(&ledger, policy).is_empty(), "each is announced once");

        // An earlier process of the run spent $0.60 and announced 50%.
        let resumed = GraphPlanBudgetLedger::default();
        let restored = PlanBudgetState {
            spent_micro_usd: 600_000,
            restored_micro_usd: 600_000,
            ..PlanBudgetState::default()
        };
        resumed.plans.lock().insert("plan-a".to_string(), restored);
        assert!(take(&resumed, policy).is_empty());
        resumed.record_cost("plan-a", 0.25);
        let alerts = resumed.take_threshold_alerts("plan-a", policy, &thresholds);
        let crossed = PlanBudgetAlert {
            percent: 80,
            spent_usd: 0.85,
            ceiling_usd: 1.0,
        };
        assert_eq!(alerts, [crossed]);
        assert_eq!(
            crossed.summary("plan-a"),
            "plan plan-a has spent $0.8500 of $1.0000 (80%)"
        );

        let unlimited = GraphPlanBudgetLedger::default();
        unlimited.record_cost("plan-a", 5.0);
        assert!(take(&unlimited, GraphPlanBudgetPolicy::unlimited()).is_empty());
        let off = GraphPlanBudgetLedger::default();
        off.record_cost("plan-a", 0.90);
        let alerts = off.take_threshold_alerts("plan-a", policy, &[]);
        assert!(alerts.is_empty(), "an empty list turns alerts off");
    }

    #[test]
    fn concurrent_admission_never_over_reserves_hard_ceiling() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let ledger = Arc::new(GraphPlanBudgetLedger::default());
        let policy = GraphPlanBudgetPolicy::from_limits(0.50, 0.10, false);
        let attempted = Arc::new(AtomicUsize::new(0));
        let admitted = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(AtomicBool::new(false));
        let start = Arc::new(std::sync::Barrier::new(17));
        let mut threads = Vec::new();

        for _ in 0..16 {
            let ledger = Arc::clone(&ledger);
            let attempted = Arc::clone(&attempted);
            let admitted = Arc::clone(&admitted);
            let release = Arc::clone(&release);
            let start = Arc::clone(&start);
            threads.push(std::thread::spawn(move || {
                start.wait();
                let reservation = ledger.reserve("plan-a", policy).ok();
                if reservation.is_some() {
                    admitted.fetch_add(1, Ordering::SeqCst);
                }
                attempted.fetch_add(1, Ordering::SeqCst);
                while !release.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
                drop(reservation);
            }));
        }

        start.wait();
        while attempted.load(Ordering::SeqCst) != 16 {
            std::thread::yield_now();
        }
        let snapshot = ledger.snapshot("plan-a", policy);
        assert_eq!(admitted.load(Ordering::SeqCst), 5);
        assert_eq!(snapshot.reserved_usd, 0.50);
        assert!(snapshot.dispatch_blocked);

        release.store(true, Ordering::SeqCst);
        for thread in threads {
            thread.join().expect("admission thread");
        }
        assert_eq!(ledger.snapshot("plan-a", policy).reserved_usd, 0.0);
    }

    /// bug-0bc2b4: with a plan budget, no `max_turn_usd` and one call at a
    /// time, a call reserves the plan's whole remaining budget. A task
    /// dispatched beside it waits for that reservation to settle instead of
    /// failing, and both run.
    #[tokio::test]
    async fn concurrent_tasks_wait_for_a_reserved_plan_budget() {
        let temp = tempdir().expect("tempdir");
        let (dispatcher, task) = make_batch_dispatcher(&temp, 0.10, |_| {}).await;
        let dispatcher = dispatcher
            .with_concurrent_calls(1)
            .with_plan_budget(1.0, 0.0, false);
        assert_eq!(dispatcher.budget_policy.call_reservation_usd(), Some(1.0));
        let mut other = task.clone();
        other.id = "T-OTHER".to_string();
        let (spec, other_spec) = (make_spec(&task), make_spec(&other));
        let ctx = batch_ctx();

        let first = dispatcher.dispatch(&spec, Vec::new(), &ctx);
        let second = dispatcher.dispatch(&other_spec, Vec::new(), &ctx);
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(60), async {
            tokio::join!(first, second)
        })
        .await
        .expect("both tasks finish");
        first.expect("the first task runs");
        second.expect("the second waits for the budget, then runs");
        let spent = dispatcher.plan_budget_snapshot(&spec.plan_id).spent_usd;
        assert!((spent - 0.20).abs() < 1e-6, "{spent}");
    }

    /// Fake Claude CLI for backlog 3102: a call answers ($0.10) only once
    /// another call has started beside it, and fails after 20 s alone.
    const RENDEZVOUS_PROVIDER: &str = r#"#!/bin/sh
set -eu
cat >/dev/null
dir=$(dirname -- "$0")
touch "$dir/started-$$"
for _ in $(seq 200); do
  set -- "$dir"/started-*
  if [ "$#" -ge 2 ]; then
    printf '%s\n' '{"type":"content_block_delta","delta":{"text":"batch-output"}}'
    printf '%s\n' '{"type":"result","session_id":"sess-b","model":"claude-sonnet-4-6","total_cost_usd":0.10,"usage":{"input_tokens":5,"output_tokens":10}}'
    exit 0
  fi
  sleep 0.1
done
echo 'no other call started beside this one' >&2
exit 1
"#;

    /// backlog 3102: under a plan budget with no `max_turn_usd`, a run with
    /// two calls in flight at once reserves half the budget for each, so two
    /// tasks dispatched together are in flight at the same time (each fake
    /// agent answers only once the other has started) and spend settles to
    /// their sum.
    #[tokio::test]
    async fn plan_budget_without_turn_cap_runs_tasks_in_parallel() {
        let temp = tempdir().expect("tempdir");
        let (dispatcher, task) =
            make_scripted_batch_dispatcher(&temp, RENDEZVOUS_PROVIDER, |_| {}).await;
        let dispatcher = dispatcher
            .with_plan_budget(1.0, 0.0, false)
            .with_concurrent_calls(2);
        assert_eq!(dispatcher.budget_policy.call_reservation_usd(), Some(0.5));
        let mut other = task.clone();
        other.id = "T-OTHER".to_string();
        let (spec, other_spec) = (make_spec(&task), make_spec(&other));
        let ctx = batch_ctx();

        let first = dispatcher.dispatch(&spec, Vec::new(), &ctx);
        let second = dispatcher.dispatch(&other_spec, Vec::new(), &ctx);
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(60), async {
            tokio::join!(first, second)
        })
        .await
        .expect("both tasks finish");
        first.expect("the first task runs beside the second");
        second.expect("the second task runs beside the first");
        let snapshot = dispatcher.plan_budget_snapshot(&spec.plan_id);
        assert!((snapshot.spent_usd - 0.20).abs() < 1e-6, "{snapshot:?}");
        assert_eq!(snapshot.reserved_usd, 0.0, "{snapshot:?}");
    }

    /// backlog 2116: the plan budget raises a `budget_alert` Inbox item at
    /// 50% and at 80% of its ceiling, once each, before the ceiling stops
    /// the plan. At $0.03 a call under a $0.10 ceiling, the second call
    /// ($0.06) crosses 50% and the third ($0.09) 80%. The fourth is still
    /// admitted, takes the plan past its ceiling, and the plan stops.
    #[tokio::test]
    async fn plan_budget_emits_threshold_events() {
        let temp = tempdir().expect("tempdir");
        let hub = StateHub::new(64);
        let (dispatcher, task) = make_batch_dispatcher(&temp, 0.03, |_| {}).await;
        let dispatcher = dispatcher
            .with_plan_budget(0.10, 0.0, false)
            .with_tui_bridge(TuiBridge::new(hub.sender()));
        let ctx = batch_ctx();
        // The budget alerts in the Inbox, by id.
        let budget_alerts = || {
            let mut alerts = hub
                .current_snapshot()
                .inbox_items
                .into_values()
                .filter(|item| item.category == InboxCategory::BudgetAlert)
                .map(|item| (item.item_id, item.urgency, item.summary))
                .collect::<Vec<_>>();
            alerts.sort_by(|left, right| left.0.cmp(&right.0));
            alerts
        };
        let alert = |percent: u8, spent: &str| {
            (
                format!("budget:stream-plan:{percent}"),
                UrgencyLevel::Question,
                format!("plan stream-plan has spent {spent} of $0.1000 ({percent}%)"),
            )
        };

        let mut seen = Vec::new();
        for call in 1..=4 {
            let mut next = task.clone();
            next.id = format!("T-{call}");
            let spec = make_spec(&next);
            assert_eq!(dispatcher.plan_dispatch_stop(&spec.plan_id), None, "{call}");
            dispatcher
                .dispatch(&spec, Vec::new(), &ctx)
                .await
                .unwrap_or_else(|error| panic!("call {call} is admitted: {error}"));
            seen.push(budget_alerts());
        }
        assert!(seen[0].is_empty(), "$0.03 is 30% of the ceiling");
        assert_eq!(seen[1], [alert(50, "$0.0600")]);
        assert_eq!(seen[2], [alert(50, "$0.0600"), alert(80, "$0.0900")]);
        assert_eq!(seen[3], seen[2], "each threshold is announced once");

        let stop = dispatcher
            .plan_dispatch_stop("stream-plan")
            .expect("the plan is spent");
        assert!(
            stop.starts_with("plan budget exhausted: $0.1200 spent of $0.1000"),
            "{stop}"
        );
        let mut last = task.clone();
        last.id = "T-5".to_string();
        let error = dispatcher
            .dispatch(&make_spec(&last), Vec::new(), &ctx)
            .await
            .expect_err("the spent plan admits no further call");
        // Not retried (bug-4fabd0): no retry can pay for it.
        assert!(
            matches!(
                &error,
                RokoError::Gateway {
                    category: "budget",
                    retryable: false,
                    message,
                } if *message == stop
            ),
            "got {error:?}"
        );
    }

    /// backlog 2118: a plan stopped at its ceiling admits its next task
    /// once the operator raises the ceiling. $0.05 spent of $0.05 stops it;
    /// a "raise" to $0.05 is refused; after the raise to $0.10 the stop
    /// check passes, a reservation succeeds and the next task runs.
    #[tokio::test]
    async fn raised_plan_ceiling_admits_the_next_task() {
        let temp = tempdir().expect("tempdir");
        let (dispatcher, task) = make_batch_dispatcher(&temp, 0.05, |_| {}).await;
        let dispatcher = dispatcher.with_plan_budget(0.05, 0.0, false);
        let spec = make_spec(&task);
        let control = dispatcher.plan_budget_control();
        let early = control
            .raise(&spec.plan_id, 100_000)
            .expect_err("the plan has not started");
        assert!(early.contains("has not started"), "{early}");

        dispatcher
            .dispatch(&spec, Vec::new(), &batch_ctx())
            .await
            .expect("the first task is admitted");
        let stop = dispatcher
            .plan_dispatch_stop(&spec.plan_id)
            .expect("$0.05 of $0.05 is spent");
        assert!(stop.starts_with("plan budget exhausted"), "{stop}");
        let same = control
            .raise(&spec.plan_id, 50_000)
            .expect_err("$0.05 does not raise a $0.05 ceiling");
        assert!(same.contains("does not raise"), "{same}");

        let raise = control.raise(&spec.plan_id, 100_000).expect("raise");
        let expected = PlanBudgetRaise {
            from_usd: 0.05,
            to_usd: 0.10,
            spent_usd: 0.05,
        };
        assert_eq!(raise, expected);
        assert_eq!(dispatcher.plan_dispatch_stop(&spec.plan_id), None);
        let snapshot = dispatcher.plan_budget_snapshot(&spec.plan_id);
        assert_eq!(snapshot.ceiling_usd, Some(0.10));
        assert!(!snapshot.dispatch_blocked);
        let reservation = dispatcher
            .budget_ledger
            .reserve(&spec.plan_id, dispatcher.budget_policy)
            .expect("a reservation succeeds under the raised ceiling");
        drop(reservation);

        let mut next = task.clone();
        next.id = "T-NEXT".to_string();
        dispatcher
            .dispatch(&make_spec(&next), Vec::new(), &batch_ctx())
            .await
            .expect("the next task is admitted after the raise");
        let spent = dispatcher.plan_budget_snapshot(&spec.plan_id).spent_usd;
        assert!((spent - 0.10).abs() < 1e-6, "{spent}");
        assert!(dispatcher.plan_dispatch_stop(&spec.plan_id).is_some());
    }

    /// backlog 2118: a raise arms the plan's alerts again against the new
    /// ceiling, never lowers a ceiling, and `--no-budget` has none to raise.
    #[test]
    fn a_raise_rearms_the_alerts_and_never_lowers_the_ceiling() {
        let policy = GraphPlanBudgetPolicy::from_limits(0.10, 0.02, false);
        let ledger = GraphPlanBudgetLedger::default();
        ledger.record_cost("plan-a", 0.09);
        let percents = |ledger: &GraphPlanBudgetLedger| -> Vec<u8> {
            ledger
                .take_threshold_alerts("plan-a", policy, &[50, 80])
                .into_iter()
                .map(|alert| alert.percent)
                .collect()
        };
        assert_eq!(percents(&ledger), [50, 80]);

        ledger
            .raise_ceiling("plan-a", policy, 150_000)
            .expect("raise to $0.15");
        assert_eq!(percents(&ledger), [50], "$0.09 is 60% of $0.15");
        assert!(percents(&ledger).is_empty(), "announced once");

        let snapshot = ledger.snapshot("plan-a", policy);
        assert_eq!(snapshot.ceiling_usd, Some(0.15));
        // The per-call reservation stays at max_turn_usd.
        let reservation = ledger.reserve("plan-a", policy).expect("reserve");
        assert!((ledger.snapshot("plan-a", policy).reserved_usd - 0.02).abs() < 1e-9);
        drop(reservation);

        // A configured ceiling above the raised one wins.
        let wider = GraphPlanBudgetPolicy::from_ceiling(1.0, false);
        assert_eq!(ledger.snapshot("plan-a", wider).ceiling_usd, Some(1.0));
        let lower = ledger.raise_ceiling("plan-a", policy, 120_000);
        assert!(lower.is_err(), "$0.12 is below the raised $0.15");
        let no_budget = GraphPlanBudgetPolicy::from_ceiling(0.0, true);
        let refused = ledger.raise_ceiling("plan-a", no_budget, 500_000);
        assert!(refused.is_err(), "--no-budget has no ceiling to raise");
    }

    /// A reservation waiting for capacity fails once settled spend reaches
    /// the ceiling, and ends with a cancellation once its run stops.
    #[tokio::test]
    async fn a_waiting_reservation_ends_at_the_ceiling_or_a_stop() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let ledger = GraphPlanBudgetLedger::default();
        let policy = GraphPlanBudgetPolicy::from_ceiling(0.50, false);
        let first = ledger
            .reserve_waiting("plan-a", policy, || false)
            .await
            .expect("capacity");
        let stopped = AtomicBool::new(false);
        let waiting = ledger.reserve_waiting("plan-a", policy, || stopped.load(Ordering::SeqCst));
        let stop = async {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            stopped.store(true, Ordering::SeqCst);
        };
        let (waited, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(waiting, stop)
        })
        .await
        .expect("the stop ends the wait");
        assert!(matches!(waited.err(), Some(RokoError::Cancelled(_))));

        first.settle(0.50).expect("settle at the ceiling");
        let spent = ledger
            .reserve_waiting("plan-a", policy, || false)
            .await
            .err()
            .expect("the plan is spent");
        assert!(
            matches!(
                spent,
                RokoError::Gateway {
                    category: "budget",
                    retryable: false,
                    ..
                }
            ),
            "{spent:?}"
        );
    }

    #[test]
    fn task_budget_ceiling_is_the_tighter_configured_limit() {
        let mut budget = roko_core::config::BudgetConfig::default();
        let focused = make_task_def("focused");
        let integrative = make_task_def("integrative");
        // Defaults: no base task budget, $5 across all retries.
        assert_eq!(task_budget_ceiling_usd(&budget, &focused), 5.0);
        budget.max_task_usd = 2.0;
        assert_eq!(task_budget_ceiling_usd(&budget, &focused), 2.0);
        // Integrative scales the base by 3 ($6), clipped by the $5 retry cap.
        assert_eq!(task_budget_ceiling_usd(&budget, &integrative), 5.0);
        budget.max_task_retry_usd = 0.0;
        assert_eq!(task_budget_ceiling_usd(&budget, &integrative), 6.0);
        budget.max_task_usd = 0.0;
        assert_eq!(
            task_budget_ceiling_usd(&budget, &integrative),
            0.0,
            "all-zero limits are unlimited"
        );
    }

    #[test]
    fn task_spend_ledger_blocks_at_the_ceiling_per_task() {
        let ledger = GraphTaskSpendLedger::default();
        ledger.record_usd("plan/T1", 0.30);
        assert!(ledger.admit("plan/T1", 0.50).is_ok());
        ledger.record_usd("plan/T1", 0.20);
        let error = ledger
            .admit("plan/T1", 0.50)
            .expect_err("the ceiling has been reached");
        assert!(matches!(
            error,
            RokoError::BudgetExceeded {
                dimension: "task_cost_micro_usd",
                ..
            }
        ));
        assert!(ledger.admit("plan/T2", 0.50).is_ok(), "spend is per task");
        assert!(ledger.admit("plan/T1", 0.0).is_ok(), "zero is unlimited");
    }

    #[tokio::test]
    async fn task_budget_refuses_attempts_past_the_task_ceiling() {
        let temp = tempdir().expect("tempdir");
        let (dispatcher, task) = make_batch_dispatcher(&temp, 0.10, |config| {
            config.budget.max_task_retry_usd = 0.10;
        })
        .await;
        let spec = make_spec(&task);

        dispatcher
            .dispatch(&spec, Vec::new(), &batch_ctx())
            .await
            .expect("the first attempt is admitted");
        let error = dispatcher
            .dispatch(&spec, Vec::new(), &batch_ctx())
            .await
            .expect_err("the retry would exceed the task ceiling");
        assert!(
            matches!(
                error,
                RokoError::BudgetExceeded {
                    dimension: "task_cost_micro_usd",
                    ..
                }
            ),
            "got {error:?}"
        );

        let mut other = task.clone();
        other.id = "T-OTHER".to_string();
        dispatcher
            .dispatch(&make_spec(&other), Vec::new(), &batch_ctx())
            .await
            .expect("other tasks keep their own budget");
    }

    #[tokio::test]
    async fn no_budget_override_disables_the_task_ceiling() {
        let temp = tempdir().expect("tempdir");
        let (dispatcher, task) = make_batch_dispatcher(&temp, 0.10, |config| {
            config.budget.max_task_retry_usd = 0.10;
        })
        .await;
        // `--no-budget`: zero ceiling with the explicit-override flag.
        let dispatcher = dispatcher.with_plan_budget(0.0, 0.0, true);
        let spec = make_spec(&task);
        for attempt in 0..2 {
            dispatcher
                .dispatch(&spec, Vec::new(), &batch_ctx())
                .await
                .unwrap_or_else(|error| panic!("attempt {attempt} must be admitted: {error}"));
        }
    }

    /// The first `costs.jsonl` record, once the background writer lands it.
    async fn first_cost_record(path: &Path) -> serde_json::Value {
        crate::background_writes::settled(path.parent().unwrap_or(path)).await;
        for _ in 0..600 {
            if let Some(record) = std::fs::read_to_string(path)
                .unwrap_or_default()
                .lines()
                .find_map(|line| serde_json::from_str(line).ok())
            {
                return record;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("no cost record was written to {}", path.display());
    }

    #[tokio::test]
    async fn a_timed_out_attempt_settles_the_spend_it_streamed() {
        // Sonnet per million: $3 in, $15 out.
        let streamed_usd = (1_000.0 * 3.0 + 200.0 * 15.0) / 1e6;
        for timeout_secs in TIMEOUT_SECS_UNDER_LOAD {
            let temp = tempdir().expect("tempdir");
            let costs_path = temp.path().join("costs.jsonl");
            let (dispatcher, mut task) =
                make_scripted_batch_dispatcher(&temp, STREAMS_THEN_TIMES_OUT_PROVIDER, |_| {})
                    .await;
            let dispatcher = dispatcher.with_feedback(GraphFeedbackContext {
                costs_path: Some(costs_path.clone()),
                ..GraphFeedbackContext::default()
            });
            task.timeout_secs = timeout_secs;
            let spec = make_spec(&task);

            let expected = format!("timed out after {} ms", timeout_secs * 1_000);
            let error = dispatcher
                .dispatch(&spec, Vec::new(), &batch_ctx())
                .await
                .expect_err("the attempt runs out of time");
            assert!(
                matches!(&error, RokoError::Agent { message, .. } if *message == expected),
                "got {error:?}"
            );

            let plan_spent = dispatcher.plan_budget_snapshot(&spec.plan_id).spent_usd;
            if plan_spent <= 0.0 {
                // The provider ran out of time before its message arrived.
                continue;
            }
            assert!(
                (plan_spent - streamed_usd).abs() < 1e-6,
                "plan ledger settled {plan_spent}"
            );
            let task_spent = dispatcher
                .task_spend
                .tasks
                .lock()
                .get(&format!("{}/{}", spec.plan_id, task.id))
                .copied();
            assert_eq!(task_spent, Some(usd_to_micro_usd(streamed_usd)));

            let record = first_cost_record(&costs_path).await;
            assert_eq!(record["success"], false, "{record}");
            assert_eq!(record["input_tokens"], 1_000, "{record}");
            assert_eq!(record["output_tokens"], 200, "{record}");
            let recorded_usd = record["cost_usd"].as_f64().expect("cost_usd");
            assert!((recorded_usd - streamed_usd).abs() < 1e-6, "{record}");
            return;
        }
        panic!("no provider streamed its message before its time ran out");
    }

    /// gap-288e38: a timed-out attempt's `costs.jsonl` row says its cost was
    /// priced from the usage it streamed (`estimated`), `CostRecord` reads
    /// that back, and the log's totals show it apart. A row whose usage the
    /// provider reported says so (`cli_usage` for the Claude CLI).
    #[tokio::test]
    async fn a_timed_out_attempt_cost_record_is_marked_estimated() {
        let temp = tempdir().expect("tempdir");
        let costs_path = temp.path().join("costs.jsonl");
        let (dispatcher, task) =
            make_scripted_batch_dispatcher(&temp, VERIFY_PROVIDER, |_| {}).await;
        let dispatcher = dispatcher.with_feedback(GraphFeedbackContext {
            costs_path: Some(costs_path.clone()),
            ..GraphFeedbackContext::default()
        });
        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &batch_ctx())
            .await
            .expect("the attempt completes");
        let reported = first_cost_record(&costs_path).await;
        assert_eq!(reported["cost_source"], "cli_usage", "{reported}");

        for timeout_secs in TIMEOUT_SECS_UNDER_LOAD {
            let temp = tempdir().expect("tempdir");
            let costs_path = temp.path().join("costs.jsonl");
            let (dispatcher, mut task) =
                make_scripted_batch_dispatcher(&temp, STREAMS_THEN_TIMES_OUT_PROVIDER, |_| {})
                    .await;
            let dispatcher = dispatcher.with_feedback(GraphFeedbackContext {
                costs_path: Some(costs_path.clone()),
                ..GraphFeedbackContext::default()
            });
            task.timeout_secs = timeout_secs;
            let spec = make_spec(&task);
            dispatcher
                .dispatch(&spec, Vec::new(), &batch_ctx())
                .await
                .expect_err("the attempt runs out of time");
            if dispatcher.plan_budget_snapshot(&spec.plan_id).spent_usd <= 0.0 {
                // The provider ran out of time before its message arrived.
                continue;
            }

            let row = first_cost_record(&costs_path).await;
            assert_eq!(row["cost_source"], "estimated", "{row}");
            let record: roko_learn::costs_db::CostRecord =
                serde_json::from_value(row).expect("the row is a CostRecord");
            assert_eq!(
                record.cost_source,
                roko_learn::telemetry::CostSource::Estimated
            );
            let estimated = roko_learn::costs_log::CostsLog::at(&costs_path)
                .estimated_cost()
                .await
                .expect("read the costs");
            assert!(estimated > 0.0 && (estimated - record.cost_usd).abs() < 1e-9);
            return;
        }
        panic!("no provider streamed its message before its time ran out");
    }

    /// gap-34b2ed: a task's spend and the turn-cap retry it is owed are kept
    /// with the run's retry state. A resumed process of the run counts the
    /// spend toward the task's ceiling, not as its own, and raises the cap;
    /// a fresh run starts from nothing.
    #[tokio::test]
    async fn task_spend_and_turn_cap_retry_survive_resume() {
        let temp = tempdir().expect("tempdir");
        let kept = temp
            .path()
            .join(".roko/state/graph/plan/retry-feedback.json");
        let usage = roko_core::Usage {
            input_tokens: 1_000,
            output_tokens: 200,
            cost_usd: 0.10,
            ..roko_core::Usage::default()
        };
        let retry = TurnCapRetry {
            cap: 60,
            num_turns: Some(61),
        };

        let first = make_bare_dispatcher(RokoConfig::default(), temp.path()).await;
        first.attach_retry_feedback("plan", kept.clone(), "run-1");
        first.record_task_spend("plan", "T1", &usage, true);
        first.keep_turn_cap_retry("plan", "T1", retry);
        drop(first);

        let resumed = make_bare_dispatcher(RokoConfig::default(), temp.path()).await;
        resumed.attach_retry_feedback("plan", kept.clone(), "run-1");
        assert!(
            resumed.task_spend.admit("plan/T1", 0.10).is_err(),
            "the earlier process's spend counts toward the task"
        );
        assert_eq!(
            resumed.task_spend.process_spend(),
            ProcessSpend::default(),
            "but not as this process's spend"
        );
        assert_eq!(resumed.take_turn_cap_retry("plan", "T1"), Some(retry));
        drop(resumed);

        let fresh = make_bare_dispatcher(RokoConfig::default(), temp.path()).await;
        fresh.attach_retry_feedback("plan", kept, "run-2");
        assert!(fresh.task_spend.admit("plan/T1", 0.10).is_ok());
        assert_eq!(fresh.take_turn_cap_retry("plan", "T1"), None);
    }

    /// S5's in-run budget cut (8135): a cut set before task 3 of 6 leaves
    /// tasks 1 and 2 at the old ceiling, on later attempts too, and admits
    /// tasks 3 to 6 at the new one. The run's ground truth says the cut took
    /// effect at position 3.
    #[tokio::test]
    async fn in_run_budget_cut_applies_from_position() {
        use roko_core::disturbance::{DISTURBANCES_FILE, DisturbanceKind, DisturbanceRecord};

        let temp = tempdir().expect("tempdir");
        let mut config = RokoConfig::default();
        config.budget.max_task_usd = 0.0;
        config.budget.max_task_retry_usd = 4.0;
        let runs = temp.path().join(".roko/runs");
        let feedback = GraphFeedbackContext {
            runs_dir: Some(runs.clone()),
            ..GraphFeedbackContext::default()
        };
        let dispatcher = make_bare_dispatcher(config, temp.path()).await;
        let dispatcher = dispatcher.with_feedback(feedback);
        let ctx = CellContext::new().with_run_id("cut-run".to_string());
        let tasks: Vec<TaskDef> = (1..=6)
            .map(|n| TaskDef {
                id: format!("T{n}"),
                ..make_task_def("focused")
            })
            .collect();
        // $3 of each task's $4 ceiling is spent: below it, above half of it.
        let spent = roko_core::Usage {
            cost_usd: 3.0,
            ..roko_core::Usage::zero()
        };
        for task in &tasks {
            dispatcher.record_task_spend("stream-plan", &task.id, &spent, true);
        }
        let admitted = |task: &TaskDef| {
            let spec = make_spec(task);
            let key = format!("{}/{}", spec.plan_id, task.id);
            dispatcher
                .admit_task_budget(&spec, task, &key, &ctx)
                .is_ok()
        };

        assert!(admitted(&tasks[0]) && admitted(&tasks[1]));
        // The ceiling is halved from the next task on.
        let overlay = dispatcher.ceiling_overlay();
        assert_eq!(overlay.next_position(), 3);
        let factor = ("factor".to_string(), serde_json::json!(0.5));
        let cut = DisturbanceSpec {
            kind: DisturbanceKind::BudgetCut,
            params: std::collections::BTreeMap::from([factor]),
            start_at: overlay.next_position(),
            end_at: None,
            seed: 0,
        };
        overlay.set(cut).expect("a budget cut applies within a run");
        let after: Vec<bool> = tasks.iter().map(admitted).collect();
        assert_eq!(after, [true, true, false, false, false, false]);

        let ground_truth = runs.join("cut-run").join(DISTURBANCES_FILE);
        let text = std::fs::read_to_string(ground_truth).expect("the run's ground truth");
        let rows: Vec<DisturbanceRecord> = text
            .lines()
            .map(|line| serde_json::from_str(line).expect("a ground-truth row"))
            .collect();
        assert_eq!(rows.len(), 1, "{text}");
        assert_eq!(rows[0].disturbance, DisturbanceKind::BudgetCut);
        assert_eq!(rows[0].start_resolution, 3);
    }

    // ── budget.max_daily_usd (bug-ae28ac) ───────────────────────────────

    /// The UTC day these tests run on, whatever the clock says: their costs
    /// logs are stamped on it, and their dispatchers' budgets read it.
    fn test_day() -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2026, 6, 15).expect("a date")
    }

    /// Noon (UTC) of the test day, less `days_before` days.
    fn test_noon(days_before: i64) -> chrono::DateTime<chrono::Utc> {
        let noon = test_day().and_hms_opt(12, 0, 0).expect("noon").and_utc();
        noon - chrono::Duration::days(days_before)
    }

    /// A call an earlier run recorded at `timestamp`.
    fn earlier_call(timestamp: chrono::DateTime<chrono::Utc>, cost_usd: f64) -> CostRecord {
        CostRecord {
            timestamp: timestamp.to_rfc3339(),
            model: "claude-sonnet-4-6".to_string(),
            provider: "claude_cli".to_string(),
            role: "implementer".to_string(),
            plan_id: "earlier-plan".to_string(),
            task_id: "T1".to_string(),
            complexity_band: "focused".to_string(),
            input_tokens: 1_000,
            output_tokens: 200,
            cached_tokens: 0,
            cost_usd,
            duration_ms: 1_000,
            success: true,
            session_id: "earlier-run".to_string(),
            cost_source: roko_learn::telemetry::CostSource::CliUsage,
            priced: None,
            api_equiv_usd: None,
            price_snapshot_id: None,
            priced_as: None,
        }
    }

    /// A batch dispatcher on [`test_day`] whose workspace costs log holds
    /// `earlier` calls, under `budget.max_daily_usd = max_daily_usd`. Each
    /// call costs $0.10.
    async fn daily_dispatcher(
        temp: &tempfile::TempDir,
        max_daily_usd: f32,
        earlier: &[CostRecord],
    ) -> (GraphTaskDispatcher, TaskDef) {
        let costs_path = temp.path().join(".roko/learn/costs.jsonl");
        std::fs::create_dir_all(costs_path.parent().expect("learn dir")).expect("learn dir");
        let lines = earlier
            .iter()
            .map(|record| serde_json::to_string(record).expect("cost record") + "\n")
            .collect::<String>();
        std::fs::write(&costs_path, lines).expect("write the costs log");
        let (dispatcher, task) = make_batch_dispatcher(temp, 0.10, |config| {
            config.budget.max_daily_usd = max_daily_usd;
        })
        .await;
        let mut dispatcher = dispatcher.with_feedback(GraphFeedbackContext {
            costs_path: Some(costs_path),
            ..GraphFeedbackContext::default()
        });
        dispatcher.daily_budget.today = test_day;
        (dispatcher, task)
    }

    /// Whether the fake provider was launched.
    fn provider_ran(temp: &tempfile::TempDir) -> bool {
        temp.path().join("provider-args").exists()
    }

    /// Once today's spend before the run reaches `budget.max_daily_usd`,
    /// the run starts no task, and a dispatch is refused before any provider
    /// call. Yesterday's spend does not count.
    #[tokio::test]
    async fn graph_daily_budget_blocks_dispatch() {
        let temp = tempdir().expect("tempdir");
        let earlier = [
            earlier_call(test_noon(1), 5.0),
            earlier_call(test_noon(0), 0.60),
            earlier_call(test_noon(0), 0.40),
        ];
        let (dispatcher, task) = daily_dispatcher(&temp, 1.0, &earlier).await;
        let spec = make_spec(&task);

        dispatcher.prime_daily_budget().await;
        let stop = dispatcher
            .plan_dispatch_stop(&spec.plan_id)
            .expect("the day is spent");
        assert!(
            stop.starts_with("daily budget exhausted: $1.0000 spent today"),
            "{stop}"
        );
        assert!(stop.contains("budget.max_daily_usd"), "{stop}");

        let error = dispatcher
            .dispatch(&spec, Vec::new(), &batch_ctx())
            .await
            .expect_err("the day is spent");
        assert!(
            matches!(
                error,
                RokoError::BudgetExceeded {
                    dimension,
                    used: 1_000_000,
                    limit: 1_000_000,
                } if dimension.contains("budget.max_daily_usd")
            ),
            "got {error:?}"
        );
        assert!(!provider_ran(&temp), "the provider was never called");
    }

    /// This process's own calls count toward the day: once they take it to
    /// the ceiling, the next dispatch is refused.
    #[tokio::test]
    async fn the_runs_own_spend_counts_toward_the_daily_ceiling() {
        let temp = tempdir().expect("tempdir");
        let earlier = [earlier_call(test_noon(0), 0.15)];
        let (dispatcher, task) = daily_dispatcher(&temp, 0.20, &earlier).await;
        let spec = make_spec(&task);
        dispatcher.prime_daily_budget().await;
        assert_eq!(dispatcher.plan_dispatch_stop(&spec.plan_id), None);

        dispatcher
            .dispatch(&spec, Vec::new(), &batch_ctx())
            .await
            .expect("$0.15 of $0.20 spent: the call is admitted");
        assert!(dispatcher.plan_dispatch_stop(&spec.plan_id).is_some());
        let mut other = task.clone();
        other.id = "T-OTHER".to_string();
        let error = dispatcher
            .dispatch(&make_spec(&other), Vec::new(), &batch_ctx())
            .await
            .expect_err("$0.25 of $0.20 spent");
        assert!(
            matches!(
                error,
                RokoError::BudgetExceeded { dimension, used, .. }
                    if dimension.contains("budget.max_daily_usd") && used >= 250_000
            ),
            "got {error:?}"
        );
        crate::background_writes::settled(temp.path()).await;
    }

    /// bug-219ca7: a costs log roko cannot read leaves today's spend unknown,
    /// which refuses the dispatch under a daily ceiling instead of counting
    /// $0.
    #[tokio::test]
    async fn an_unreadable_costs_log_refuses_under_a_daily_ceiling() {
        let temp = tempdir().expect("tempdir");
        let (dispatcher, task) = daily_dispatcher(&temp, 5.0, &[]).await;
        let costs_path = temp.path().join(".roko/learn/costs.jsonl");
        std::fs::remove_file(&costs_path).expect("remove the costs log");
        // A directory where the log should be: it cannot be read as one.
        std::fs::create_dir(&costs_path).expect("a directory in the log's place");
        let spec = make_spec(&task);

        let stop = dispatcher
            .plan_dispatch_stop(&spec.plan_id)
            .expect("today's spend cannot be read");
        assert!(stop.contains("cannot be read"), "{stop}");
        let error = dispatcher
            .dispatch(&spec, Vec::new(), &batch_ctx())
            .await
            .expect_err("today's spend cannot be read");
        assert!(
            error.to_string().contains("budget.max_daily_usd"),
            "got {error:?}"
        );
        assert!(!provider_ran(&temp), "the provider was never called");
    }

    /// bug-219ca7: the day's spend is read again before each dispatch, so a row
    /// another process wrote after the run started counts toward it.
    #[tokio::test]
    async fn spend_another_process_records_during_the_run_counts() {
        let temp = tempdir().expect("tempdir");
        let earlier = [earlier_call(test_noon(0), 0.15)];
        let (dispatcher, task) = daily_dispatcher(&temp, 0.20, &earlier).await;
        let spec = make_spec(&task);
        dispatcher.prime_daily_budget().await;
        assert_eq!(dispatcher.plan_dispatch_stop(&spec.plan_id), None);

        let costs_path = temp.path().join(".roko/learn/costs.jsonl");
        roko_learn::costs_log::CostsLog::at(&costs_path)
            .append(&earlier_call(test_noon(0), 0.10))
            .await
            .expect("another process's row");

        let stop = dispatcher
            .plan_dispatch_stop(&spec.plan_id)
            .expect("$0.25 of $0.20 spent");
        assert!(
            stop.starts_with("daily budget exhausted: $0.2500"),
            "{stop}"
        );
        let error = dispatcher
            .dispatch(&spec, Vec::new(), &batch_ctx())
            .await
            .expect_err("$0.25 of $0.20 spent");
        assert!(
            matches!(
                error,
                RokoError::BudgetExceeded { dimension, .. }
                    if dimension.contains("budget.max_daily_usd")
            ),
            "got {error:?}"
        );
        assert!(!provider_ran(&temp), "the provider was never called");
    }

    /// bug-219ca7: the daily ceiling holds before every model call of an attempt,
    /// not only when the attempt starts: once the day is spent, the
    /// attempt's next call is refused.
    #[tokio::test]
    async fn a_day_spent_during_an_attempt_refuses_its_next_model_call() {
        let temp = tempdir().expect("tempdir");
        let earlier = [earlier_call(test_noon(0), 0.15)];
        let (dispatcher, task) = daily_dispatcher(&temp, 0.20, &earlier).await;
        let spec = make_spec(&task);
        let admitted = dispatcher
            .admit(&spec, &batch_ctx())
            .await
            .expect("$0.15 of $0.20 spent: the attempt starts");
        let allowance = admitted
            .plan_allowance
            .clone()
            .expect("the attempt's allowance");
        assert_eq!(allowance.refuse_call(), None);

        // The attempt's own call, and a row another process writes.
        allowance.record_call(0.02, true);
        assert_eq!(allowance.refuse_call(), None, "$0.17 of $0.20 spent");
        let costs_path = temp.path().join(".roko/learn/costs.jsonl");
        roko_learn::costs_log::CostsLog::at(&costs_path)
            .append(&earlier_call(test_noon(0), 0.05))
            .await
            .expect("another process's row");

        let refusal = allowance.refuse_call().expect("$0.22 of $0.20 spent");
        assert!(refusal.contains("budget.max_daily_usd"), "{refusal}");
        assert!(
            refusal.starts_with("daily budget exhausted: $0.2200"),
            "{refusal}"
        );
    }

    /// `--no-budget` turns the daily check off, and a daily ceiling of `0.0`
    /// is unlimited, so a spent day still dispatches. `--budget-override`
    /// lifts only the plan ceiling (`a_budget_override_leaves_a_spent_day_spent`).
    #[tokio::test]
    async fn no_budget_and_a_zero_daily_ceiling_let_a_spent_day_dispatch() {
        let earlier = [earlier_call(test_noon(0), 3.0)];
        for (label, max_daily_usd, override_ceiling) in [
            ("--no-budget", 1.0, Some(0.0)),
            ("max_daily_usd = 0", 0.0, None),
        ] {
            let temp = tempdir().expect("tempdir");
            let (dispatcher, task) = daily_dispatcher(&temp, max_daily_usd, &earlier).await;
            let dispatcher = match override_ceiling {
                Some(ceiling) => dispatcher.with_plan_budget(ceiling, 0.0, true),
                None => dispatcher,
            };
            let spec = make_spec(&task);
            dispatcher.prime_daily_budget().await;
            assert_eq!(
                dispatcher.plan_dispatch_stop(&spec.plan_id),
                None,
                "{label}"
            );
            dispatcher
                .dispatch(&spec, Vec::new(), &batch_ctx())
                .await
                .unwrap_or_else(|error| panic!("{label}: the call is admitted: {error}"));
            assert!(provider_ran(&temp), "{label}");
            // The call's cost row is written in the background: it lands
            // before `temp` goes, not after (bug-6f70e8).
            crate::background_writes::settled(temp.path()).await;
        }
    }

    /// gap-d31457: `--budget-override` sets a hard plan ceiling and lifts no
    /// other limit, so a spent day still starts no task.
    #[tokio::test]
    async fn a_budget_override_leaves_a_spent_day_spent() {
        let temp = tempdir().expect("tempdir");
        let earlier = [earlier_call(test_noon(0), 3.0)];
        let (dispatcher, task) = daily_dispatcher(&temp, 1.0, &earlier).await;
        // The policy `--budget-override 10` runs with.
        let dispatcher = dispatcher.with_plan_budget(10.0, 0.0, false);
        let spec = make_spec(&task);
        dispatcher.prime_daily_budget().await;
        assert!(dispatcher.plan_dispatch_stop(&spec.plan_id).is_some());

        let error = dispatcher
            .dispatch(&spec, Vec::new(), &batch_ctx())
            .await
            .expect_err("the day is spent");
        assert!(
            matches!(
                error,
                RokoError::BudgetExceeded { dimension, .. }
                    if dimension.contains("budget.max_daily_usd")
            ),
            "got {error:?}"
        );
        assert!(!provider_ran(&temp), "the provider was never called");
    }

    /// Record a call of `task` that answered and reported no usage at all, as
    /// a helper call can (bug-c67afc): its cost is unknown. A run's own call
    /// never is: roko's tool loop estimates what it streamed, and the Claude
    /// CLI reports a result.
    fn record_a_call_of_unknown_cost(dispatcher: &GraphTaskDispatcher, task: &TaskDef) {
        let spec = make_spec(task);
        dispatcher.record_task_spend(&spec.plan_id, &task.id, &roko_core::Usage::zero(), false);
    }

    /// A call whose cost is unknown makes the day's spend unknown, which
    /// counts as over the ceiling: an earlier run's unpriced row, and this
    /// process's own call that answered and reported no usage (bug-c67afc).
    #[tokio::test]
    async fn unknown_spend_counts_as_over_the_daily_ceiling() {
        let temp = tempdir().expect("tempdir");
        let earlier = [earlier_call(test_noon(0), 0.0)];
        let (dispatcher, task) = daily_dispatcher(&temp, 5.0, &earlier).await;
        let error = dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &batch_ctx())
            .await
            .expect_err("today's spend is unknown");
        assert!(
            matches!(&error, RokoError::Config(message) if message.contains("1 provider call(s) whose cost was never priced")),
            "got {error:?}"
        );
        assert!(!provider_ran(&temp));

        let temp = tempdir().expect("tempdir");
        let (dispatcher, task) = daily_dispatcher(&temp, 5.0, &[]).await;
        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &batch_ctx())
            .await
            .expect("nothing is unknown yet");
        record_a_call_of_unknown_cost(&dispatcher, &task);
        let mut other = task.clone();
        other.id = "T-OTHER".to_string();
        let error = dispatcher
            .dispatch(&make_spec(&other), Vec::new(), &batch_ctx())
            .await
            .expect_err("a call reported no usage");
        assert!(matches!(error, RokoError::Config(_)), "got {error:?}");
        crate::background_writes::settled(temp.path()).await;
    }

    /// backlog 2111 (decision 2110, option a): once a call of a plan with a
    /// ceiling settles unpriced, the plan's spend is unknown, and it admits
    /// no further call, as the daily ceiling fails closed. Such a call
    /// answered and reported no usage (bug-c67afc): a model with no rate is
    /// counted at the fallback rate instead (SL-02). Without a ceiling the
    /// plan dispatches on.
    #[tokio::test]
    async fn plan_ceiling_refuses_an_unpriced_call() {
        for ceiling in [Some(1.0), None] {
            let temp = tempdir().expect("tempdir");
            let (dispatcher, task) = daily_dispatcher(&temp, 0.0, &[]).await;
            let dispatcher = match ceiling {
                Some(ceiling) => dispatcher.with_plan_budget(ceiling, 0.0, false),
                None => dispatcher,
            };
            let spec = make_spec(&task);
            dispatcher
                .dispatch(&spec, Vec::new(), &batch_ctx())
                .await
                .expect("nothing is unknown yet");
            record_a_call_of_unknown_cost(&dispatcher, &task);
            let stop = dispatcher.plan_dispatch_stop(&spec.plan_id);
            let mut other = task.clone();
            other.id = "T-OTHER".to_string();
            let next = dispatcher
                .dispatch(&make_spec(&other), Vec::new(), &batch_ctx())
                .await;
            // The calls' cost rows are written in the background: they land
            // before `temp` goes, not after (bug-6f70e8).
            crate::background_writes::settled(temp.path()).await;
            if ceiling.is_none() {
                assert_eq!(stop, None);
                next.expect("without a ceiling the plan dispatches on");
                continue;
            }
            let stop = stop.expect("a call reported no usage");
            assert!(
                stop.starts_with("plan budget cannot be enforced: 1 unpriced call(s)"),
                "{stop}"
            );
            let error = next.expect_err("no further call of the plan is admitted");
            assert!(
                matches!(&error, RokoError::Config(message) if message == &stop),
                "got {error:?}"
            );
        }
    }

    /// bug-1bc222: a model roko prices at a rate of 0 is free, not unpriced.
    /// Its call uses tokens at $0, as a call of a model with no rate reports
    /// them, but neither the day's nor the plan's ceiling counts it as
    /// unpriced, its cost row says it is priced, and both ceilings admit the
    /// next call. The same call of a model with no rate is counted at the
    /// fallback rate, the priciest model's in the price snapshot (SL-02): its
    /// row is priced at that estimate and names the model whose rates gave
    /// it, and both ceilings admit the next call too.
    #[tokio::test]
    async fn unpriced_ceiling_ignores_a_genuinely_free_rate() {
        for rate in [Some(0.0), None] {
            let temp = tempdir().expect("tempdir");
            let costs_path = temp.path().join(".roko/learn/costs.jsonl");
            std::fs::create_dir_all(costs_path.parent().expect("learn dir")).expect("learn dir");
            std::fs::write(&costs_path, "").expect("an empty costs log");
            let (dispatcher, task) = make_batch_dispatcher(&temp, 0.0, |config| {
                config.budget.max_daily_usd = 5.0;
                let profile = config.models.get_mut("batch-model").expect("batch model");
                profile.slug = "local-test-model".to_string();
                profile.cost_input_per_m = rate;
                profile.cost_output_per_m = rate;
            })
            .await;
            let dispatcher =
                dispatcher
                    .with_plan_budget(1.0, 0.0, false)
                    .with_feedback(GraphFeedbackContext {
                        costs_path: Some(costs_path.clone()),
                        ..GraphFeedbackContext::default()
                    });
            let spec = make_spec(&task);
            dispatcher
                .dispatch(&spec, Vec::new(), &batch_ctx())
                .await
                .unwrap_or_else(|error| panic!("{rate:?}: nothing is unknown yet: {error}"));

            assert_eq!(
                dispatcher.task_spend.process_spend().unpriced_calls,
                0,
                "{rate:?}: the day's unpriced calls"
            );
            assert_eq!(
                dispatcher.budget_ledger.plans.lock()[&spec.plan_id].unpriced_calls,
                0,
                "{rate:?}: the plan's unpriced calls"
            );
            let plan_stop = dispatcher
                .budget_ledger
                .dispatch_stop(&spec.plan_id, dispatcher.budget_policy);
            let daily_stop = dispatcher.daily_dispatch_stop();
            let mut other = task.clone();
            other.id = "T-OTHER".to_string();
            let next = dispatcher
                .dispatch(&make_spec(&other), Vec::new(), &batch_ctx())
                .await;
            drop(dispatcher);
            assert_eq!(plan_stop, None, "{rate:?}: the plan's spend is known");
            assert_eq!(daily_stop, None, "{rate:?}: the day's spend is known");
            next.unwrap_or_else(|error| panic!("{rate:?}: both ceilings admit it: {error}"));
            let costs =
                jsonl_rows_where(&costs_path, 1, |row| row["task_id"] == task.id.as_str()).await;
            let row = &costs[0];
            assert_eq!(row["priced"], true, "{rate:?}: {row}");
            let cost_usd = row["cost_usd"].as_f64().expect("cost_usd");
            if rate.is_some() {
                assert_eq!(cost_usd, 0.0, "a call at a rate of 0 is free: {row}");
                assert!(row.get("priced_as").is_none(), "{row}");
            } else {
                assert!(cost_usd > 0.0, "the fallback rate prices it: {row}");
                assert_eq!(row["priced_as"], "claude-fable-5-1", "{row}");
            }
        }
    }

    /// A negative, NaN or infinite ceiling refuses every dispatch.
    #[tokio::test]
    async fn a_malformed_daily_ceiling_fails_closed() {
        let temp = tempdir().expect("tempdir");
        let (dispatcher, task) = daily_dispatcher(&temp, -1.0, &[]).await;
        let error = dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &batch_ctx())
            .await
            .expect_err("a negative ceiling admits nothing");
        assert!(
            matches!(&error, RokoError::Config(message) if message.contains("is not a ceiling")),
            "got {error:?}"
        );
    }

    /// bug-f03b0d: a call whose spend the plan budget cannot settle (here a
    /// negative reported cost) ends its attempt after the call ran. Its
    /// dashboard row says why and closes, as every other end of an attempt
    /// closes it, so the task's next attempt opens the row again.
    #[tokio::test]
    async fn budget_refusal_after_a_call_closes_the_row() {
        use roko_core::DashboardEvent;

        let temp = tempdir().expect("tempdir");
        let hub = StateHub::default_capacity();
        let mut events = hub.subscribe_events();
        let (dispatcher, task) = make_batch_dispatcher(&temp, -1.0, |_| {}).await;
        let dispatcher = dispatcher.with_tui_bridge(TuiBridge::new(hub.sender()));
        let spec = make_spec(&task);

        let error = dispatcher
            .dispatch(&spec, Vec::new(), &batch_ctx())
            .await
            .expect_err("the plan budget cannot settle the call");
        assert!(error.to_string().contains("invalid cost"), "{error}");

        // The attempt's row, in the order its events were published.
        let mut row = Vec::new();
        while let Ok(envelope) = events.try_recv() {
            match envelope.payload {
                DashboardEvent::AgentSpawned { agent_id, .. } => {
                    row.push(format!("spawned {agent_id}"));
                }
                DashboardEvent::AgentOutput {
                    agent_id, content, ..
                } => row.push(format!("output {agent_id}: {content}")),
                DashboardEvent::AgentCompleted { agent_id, .. } => {
                    row.push(format!("completed {agent_id}"));
                }
                _ => {}
            }
        }
        let id = format!("{}/T-EXP", spec.plan_id);
        assert_eq!(row.first(), Some(&format!("spawned {id}")), "{row:?}");
        assert_eq!(row.last(), Some(&format!("completed {id}")), "{row:?}");
        let said = format!("output {id}: the plan budget could not settle this call");
        assert!(row.iter().any(|event| event.starts_with(&said)), "{row:?}");
    }

    /// bug-4fabd0: an attempt's hold covers what its calls spent plus one
    /// more call like its last, growing into the plan's unreserved budget,
    /// and refuses a call the plan cannot pay for. The plan then starts no
    /// further attempt, since what is left cannot pay for a few such calls.
    #[test]
    fn an_attempt_hold_grows_with_its_calls_until_the_plan_cannot_pay() {
        let ledger = Arc::new(GraphPlanBudgetLedger::default());
        let policy = GraphPlanBudgetPolicy::from_ceiling(0.10, false).with_concurrent_calls(8);
        let reservation = ledger.reserve("plan-a", policy).expect("reservation");
        let allowance = reservation
            .allowance(&ledger, None, None)
            .expect("a capped plan holds");
        let reserved =
            |ledger: &GraphPlanBudgetLedger| ledger.snapshot("plan-a", policy).reserved_usd;
        assert!(
            (reserved(&ledger) - 0.0125).abs() < 1e-9,
            "its share of the ceiling"
        );

        // The first call is not known in advance; a call that cost more than
        // the hold is held as spent.
        assert_eq!(allowance.refuse_call(), None);
        allowance.record_call(0.02, true);
        assert!((reserved(&ledger) - 0.02).abs() < 1e-9);
        for cost in [0.03, 0.03] {
            assert_eq!(allowance.refuse_call(), None);
            allowance.record_call(cost, true);
        }
        assert!((reserved(&ledger) - 0.08).abs() < 1e-9);

        let refusal = allowance
            .refuse_call()
            .expect("$0.08 + $0.03 passes the $0.10 cap");
        assert_eq!(
            refusal,
            "plan budget exhausted: the attempt's next model call would cost about $0.0300, as \
             much as its last, and only $0.0200 of the plan's $0.1000 cap is left"
        );
        assert_eq!(allowance.refusal(), Some(refusal));

        reservation.settle(0.08).expect("settle");
        assert_eq!(ledger.snapshot("plan-a", policy).reserved_usd, 0.0);
        let stop = ledger
            .dispatch_stop("plan-a", policy)
            .expect("too little is left");
        assert_eq!(
            stop,
            "plan budget exhausted: $0.0800 spent of $0.1000, and the $0.0200 left is less than \
             an attempt needs: $0.0900, room for 3 model calls like its costliest so far \
             ($0.0300)"
        );
        let Err(refused) = ledger.reserve("plan-a", policy) else {
            panic!("no attempt starts with $0.02 left");
        };
        assert!(
            matches!(&refused, RokoError::Gateway { category: "budget", retryable: false, message } if *message == stop),
            "{refused:?}"
        );
    }

    /// bug-4fabd0: a hold gives back what it no longer needs after each
    /// call, so an attempt waiting for the plan's budget gets it.
    #[test]
    fn a_hold_gives_back_what_its_calls_do_not_need() {
        let ledger = Arc::new(GraphPlanBudgetLedger::default());
        let policy = GraphPlanBudgetPolicy::from_ceiling(0.10, false);
        let first = ledger.reserve("plan-a", policy).expect("reservation");
        let allowance = first
            .allowance(&ledger, None, None)
            .expect("a capped plan holds");
        let Err(waiting) = ledger.reserve("plan-a", policy) else {
            panic!("the first attempt holds the whole budget");
        };
        assert!(
            matches!(waiting, RokoError::BudgetExceeded { .. }),
            "{waiting:?}"
        );

        allowance.record_call(0.01, true);
        let snapshot = ledger.snapshot("plan-a", policy);
        assert!((snapshot.reserved_usd - 0.02).abs() < 1e-9, "{snapshot:?}");
        let second = ledger
            .reserve("plan-a", policy)
            .expect("the rest is free again");
        drop(second);
        drop(first);
        assert_eq!(ledger.snapshot("plan-a", policy).reserved_usd, 0.0);
    }

    /// bug-2110e8, with rehearsal 2's settings: a $1.00 plan budget, the
    /// workspace's $0.50 `max_turn_usd`, eight agents, and calls of
    /// $0.00004. T2 and T4 start first, and their turn caps fill the
    /// ceiling, so T1 and T3 wait. T2's and T4's first calls settle, each
    /// hold keeps room for one more call like its last, and the waiters
    /// take the rest. T2 and T4 go on calling while T1's and T3's first
    /// calls are in flight, and every call is admitted: each takes back
    /// what it needs from the attempts that started after it. The plan is
    /// never committed past its ceiling, and T1 and T3 then make their
    /// calls too.
    #[test]
    fn an_attempt_in_flight_can_grow_after_waiters_take_the_freed_budget() {
        const CALL_USD: f64 = 0.000_04;
        let ledger = Arc::new(GraphPlanBudgetLedger::default());
        let policy = GraphPlanBudgetPolicy::from_limits(1.0, 0.5, false).with_concurrent_calls(8);
        let committed = |ledger: &GraphPlanBudgetLedger| {
            let snapshot = ledger.snapshot("plan-a", policy);
            snapshot.spent_usd + snapshot.reserved_usd
        };

        let t2 = ledger.reserve("plan-a", policy).expect("T2 starts");
        let t4 = ledger.reserve("plan-a", policy).expect("T4 starts");
        assert!(
            (committed(&ledger) - 1.0).abs() < 1e-9,
            "two turn caps fill $1"
        );
        let Err(waiting) = ledger.reserve("plan-a", policy) else {
            panic!("T1 waits for the calls in flight");
        };
        assert!(
            matches!(waiting, RokoError::BudgetExceeded { .. }),
            "{waiting:?}"
        );
        let t2_calls = t2
            .allowance(&ledger, None, None)
            .expect("a capped plan holds");
        let t4_calls = t4
            .allowance(&ledger, None, None)
            .expect("a capped plan holds");
        for calls in [&t2_calls, &t4_calls] {
            assert_eq!(calls.refuse_call(), None);
            calls.record_call(CALL_USD, true);
        }
        let t1 = ledger
            .reserve("plan-a", policy)
            .expect("T1 takes what they gave back");
        let t3 = ledger.reserve("plan-a", policy).expect("T3 takes the rest");
        assert!(
            (committed(&ledger) - 1.0).abs() < 1e-9,
            "the ceiling is full again"
        );
        let t1_calls = t1
            .allowance(&ledger, None, None)
            .expect("a capped plan holds");
        let t3_calls = t3
            .allowance(&ledger, None, None)
            .expect("a capped plan holds");

        for call in 2..=10 {
            for (task, calls) in [("T2", &t2_calls), ("T4", &t4_calls)] {
                assert_eq!(calls.refuse_call(), None, "{task}'s call {call}");
                calls.record_call(CALL_USD, true);
                assert!(committed(&ledger) <= 1.0 + 1e-9, "{task}'s call {call}");
            }
        }
        for call in 1..=10 {
            for (task, calls) in [("T1", &t1_calls), ("T3", &t3_calls)] {
                assert_eq!(calls.refuse_call(), None, "{task}'s call {call}");
                calls.record_call(CALL_USD, true);
                assert!(committed(&ledger) <= 1.0 + 1e-9, "{task}'s call {call}");
            }
        }

        for reservation in [t2, t4, t1, t3] {
            reservation.settle(10.0 * CALL_USD).expect("settle");
        }
        let snapshot = ledger.snapshot("plan-a", policy);
        assert!(
            (snapshot.spent_usd - 40.0 * CALL_USD).abs() < 1e-9,
            "{snapshot:?}"
        );
        assert_eq!(snapshot.reserved_usd, 0.0, "{snapshot:?}");
        assert_eq!(ledger.dispatch_stop("plan-a", policy), None);
    }

    /// bug-2110e8: what a call takes back is bounded. It comes from the
    /// attempts that started after the caller and have made no call, and
    /// each keeps what an attempt starts with: room for three calls like the
    /// costliest so far. An attempt that started before the caller keeps all
    /// it holds. Past that the call is refused, and once a later attempt's
    /// first call gives back what it does not need, the caller may go on.
    #[test]
    fn a_call_takes_back_only_what_later_attempts_hold_beyond_their_floor() {
        let ledger = Arc::new(GraphPlanBudgetLedger::default());
        let policy = GraphPlanBudgetPolicy::from_limits(1.0, 0.5, false);
        let held = |reservation: &GraphPlanBudgetReservation<'_>| {
            let hold = reservation.hold.expect("a capped plan holds");
            ledger.plans.lock()["plan-a"].holds[&hold].reserved_micro_usd
        };

        let older = ledger
            .reserve("plan-a", policy)
            .expect("an attempt that starts first");
        let caller = ledger.reserve("plan-a", policy).expect("the caller");
        let calls = caller
            .allowance(&ledger, None, None)
            .expect("a capped plan holds");
        // Its first call costs $0.05, and it gives back $0.40 of its $0.50,
        // which a later attempt takes.
        assert_eq!(calls.refuse_call(), None);
        calls.record_call(0.05, true);
        let later = ledger.reserve("plan-a", policy).expect("a later attempt");
        assert_eq!(held(&later), 400_000);
        // Calls 3 to 7 each take $0.05 back, down to $0.15.
        for call in 2..=7 {
            assert_eq!(calls.refuse_call(), None, "call {call}");
            calls.record_call(0.05, true);
        }
        assert_eq!(
            held(&later),
            150_000,
            "3 x $0.05 is what an attempt starts with"
        );
        assert_eq!(
            held(&older),
            500_000,
            "an attempt that started first gives nothing"
        );
        assert_eq!(
            calls.refuse_call().expect("nothing is left to take back"),
            "plan budget exhausted: the attempt's next model call would cost about $0.0500, as \
             much as its last, and only $0.0000 of the plan's $1.0000 cap is left"
        );

        let later_calls = later
            .allowance(&ledger, None, None)
            .expect("a capped plan holds");
        later_calls.record_call(0.05, true);
        let hold = caller.hold.expect("a capped plan holds");
        assert_eq!(ledger.admit_call("plan-a", hold, policy), Ok(()));
        let snapshot = ledger.snapshot("plan-a", policy);
        assert!(
            (snapshot.spent_usd + snapshot.reserved_usd - 1.0).abs() < 1e-9,
            "{snapshot:?}"
        );

        caller.settle(0.35).expect("settle");
        later.settle(0.05).expect("settle");
        older.settle(0.0).expect("settle");
        let snapshot = ledger.snapshot("plan-a", policy);
        assert!((snapshot.spent_usd - 0.40).abs() < 1e-9, "{snapshot:?}");
        assert_eq!(snapshot.reserved_usd, 0.0, "{snapshot:?}");
    }

    /// gap-e14344: what an attempt's own spend limit can be is what its hold
    /// keeps beyond its spend plus the plan's unreserved budget, which it
    /// could grow into; what other attempts hold is not its to spend.
    #[test]
    fn an_attempts_spend_limit_is_its_hold_and_the_unreserved_budget() {
        let ledger = Arc::new(GraphPlanBudgetLedger::default());
        let policy = GraphPlanBudgetPolicy::from_ceiling(1.0, false).with_concurrent_calls(4);
        let first = ledger.reserve("plan-a", policy).expect("reservation");
        let second = ledger.reserve("plan-a", policy).expect("reservation");
        let first_allowance = first
            .allowance(&ledger, None, None)
            .expect("a capped plan holds");
        let second_allowance = second
            .allowance(&ledger, None, None)
            .expect("a capped plan holds");
        // Each holds $0.25 of $1.00; the first spends $0.05 and keeps $0.10.
        first_allowance.record_call(0.05, true);
        let limit = |allowance: &AttemptAllowance| allowance.spend_limit_usd().expect("a limit");
        assert!((limit(&first_allowance) - 0.70).abs() < 1e-9);
        assert!((limit(&second_allowance) - 0.90).abs() < 1e-9);

        // A plan without a ceiling sets its attempts no limit (bug-80c642).
        let unlimited = ledger
            .reserve("plan-b", GraphPlanBudgetPolicy::unlimited())
            .expect("reservation");
        let unlimited_calls = unlimited
            .allowance(&ledger, None, None)
            .expect("its calls are kept");
        assert_eq!(unlimited_calls.spend_limit_usd(), None, "nothing to limit");
        drop((first, second));
    }

    /// bug-4fabd0: a call with no price leaves the attempt's spend unknown,
    /// so its next call is refused, as a plan's is (decision 2110); a plan
    /// without a ceiling has nothing to enforce, and refuses no call
    /// (bug-80c642).
    #[test]
    fn an_unpriced_call_stops_its_attempt() {
        let ledger = Arc::new(GraphPlanBudgetLedger::default());
        let policy = GraphPlanBudgetPolicy::from_ceiling(1.0, false);
        let reservation = ledger.reserve("plan-a", policy).expect("reservation");
        let allowance = reservation
            .allowance(&ledger, None, None)
            .expect("a capped plan holds");
        allowance.record_call(0.0, false);
        let refusal = allowance.refuse_call().expect("its spend is unknown");
        assert!(
            refusal.starts_with("plan budget cannot be enforced"),
            "{refusal}"
        );

        let unlimited = ledger
            .reserve("plan-b", GraphPlanBudgetPolicy::unlimited())
            .expect("reservation");
        let unlimited_calls = unlimited
            .allowance(&ledger, None, None)
            .expect("its calls are kept");
        unlimited_calls.record_call(0.0, false);
        assert_eq!(unlimited_calls.refuse_call(), None);
    }

    /// A config whose one model, `api-model`, the OpenAI-compatible mock at
    /// `base_url` serves at $1 per million input tokens and $2 per million
    /// output tokens: roko's tool loop runs its attempts.
    fn priced_api_config(base_url: String) -> RokoConfig {
        let mut config = RokoConfig::default();
        config.providers.clear();
        config.models.clear();
        config.agent.default_model = "api-model".to_string();
        config.agent.bare_mode = false;
        // `PATH` is always set, standing in for an API key.
        let provider = ProviderConfig {
            kind: ProviderKind::OpenAiCompat,
            base_url: Some(base_url),
            api_key_env: Some("PATH".to_string()),
            command: None,
            ..cli_provider("")
        };
        config.providers.insert("mock_api".to_string(), provider);
        let profile = ModelProfile {
            context_window: 1_000_000,
            max_output: Some(1_024),
            max_tools: Some(32),
            tool_format: "openai_json".to_string(),
            ..model("mock_api", "api-model-1", Some((1.0, 2.0)))
        };
        config.models.insert("api-model".to_string(), profile);
        // Keep the stall watchdog off; the mock answers a streamed request
        // over SSE.
        config.conductor.silence_timeout_secs = 0;
        config.conductor.task_stall_secs = 0;
        config
    }

    /// bug-4fabd0: a scripted model that keeps calling tools, each call
    /// costing more than the last, cannot push a run past its cap by more
    /// than one call. Its tool loop asks the plan budget before each call;
    /// the attempt stops budget-exhausted, with the reason, and is not a
    /// provider failure; and the plan starts no further attempt.
    #[tokio::test]
    async fn a_looping_agent_cannot_push_a_run_past_its_cap() {
        let temp = tempdir().expect("tempdir");
        std::fs::write(temp.path().join("notes.txt"), "notes\n").expect("seed notes");
        // Call i reads 10,000 x i tokens and writes 500: $0.011, $0.021, …
        let calls = 40;
        let cost = |call: u32| 0.01 * f64::from(call) + 0.001;
        let turns = (1..=calls)
            .map(|call| {
                let read = serde_json::json!({ "path": "notes.txt" });
                let mut turn = tool_call_turn(&format!("call-{call}"), "read_file", read);
                turn["usage"] = serde_json::json!({
                    "prompt_tokens": 10_000 * call,
                    "completion_tokens": 500
                });
                turn
            })
            .collect();
        let (base_url, requests) = spawn_openai_mock(turns);
        let ceiling = 0.05;
        let dispatcher = make_bare_dispatcher(priced_api_config(base_url), temp.path())
            .await
            .with_plan_budget(ceiling, 0.0, false)
            .with_feedback(recording_feedback(temp.path()));
        let task = TaskDef {
            id: "T01".to_string(),
            title: "Read the notes".to_string(),
            model_hint: Some("api-model".to_string()),
            timeout_secs: FIXTURE_HANG_GUARD_SECS,
            ..make_task_def("focused")
        };
        let spec = make_spec(&task);
        let ctx = || {
            CellContext::new()
                .with_cell_id("T01".to_string())
                .with_run_id("capped".to_string())
        };

        let error = dispatcher
            .dispatch(&spec, Vec::new(), &ctx())
            .await
            .expect_err("the cap stops the attempt");

        let made = u32::try_from(requests.lock().len()).expect("calls");
        assert_eq!(
            made, 2,
            "$0.011 + $0.021, and a third like the second passes $0.05"
        );
        let RokoError::Gateway {
            category: "budget",
            retryable: false,
            message,
        } = &error
        else {
            panic!("a budget stop the task executor does not retry: {error:?}");
        };
        assert!(
            message.starts_with("plan budget exhausted: the attempt's next model call"),
            "{message}"
        );
        let spent = dispatcher.plan_budget_snapshot(&spec.plan_id).spent_usd;
        let charged: f64 = (1..=made).map(cost).sum();
        assert!(
            (spent - charged).abs() < 1e-6,
            "spent ${spent}, charged ${charged}"
        );
        assert!(
            spent <= ceiling + cost(made),
            "spent ${spent} of ${ceiling}"
        );

        let verdicts = jsonl_rows_where(
            &temp.path().join(".roko/runs/capped/attempts.jsonl"),
            1,
            |row| row["schema_version"] == "roko.verdict/1",
        )
        .await;
        assert_eq!(
            verdicts[0]["outcome"], "budget_exhausted",
            "{}",
            verdicts[0]
        );

        let stop = dispatcher
            .plan_dispatch_stop(&spec.plan_id)
            .expect("the plan starts no further task");
        assert!(
            stop.starts_with("plan budget exhausted: $0.0320 spent of $0.0500"),
            "{stop}"
        );
        let again = dispatcher
            .dispatch(&spec, Vec::new(), &ctx())
            .await
            .expect_err("no attempt starts");
        assert!(
            matches!(
                again,
                RokoError::Gateway {
                    category: "budget",
                    ..
                }
            ),
            "{again:?}"
        );
        assert_eq!(requests.lock().len(), 2, "and no model call is made");
    }

    /// SL-02: the task's ceiling holds inside an attempt too, with no plan
    /// budget set, as the only cap of a workspace that sets none. The tool
    /// loop asks it between turns: with the task's $0.05, a third call like
    /// the second ($0.021) would pass it, so the attempt stops cleanly
    /// budget-exhausted after two, and is not retried. A later attempt of the
    /// task starts while what it spent is under its ceiling, and its next
    /// call after that is refused once it is reached.
    #[tokio::test]
    async fn a_looping_agent_stops_between_turns_at_its_task_ceiling() {
        let temp = tempdir().expect("tempdir");
        std::fs::write(temp.path().join("notes.txt"), "notes\n").expect("seed notes");
        // Call i reads 10,000 x i tokens and writes 500: $0.011, $0.021, …
        let turns = (1..=40_u32)
            .map(|call| {
                let read = serde_json::json!({ "path": "notes.txt" });
                let mut turn = tool_call_turn(&format!("call-{call}"), "read_file", read);
                turn["usage"] = serde_json::json!({
                    "prompt_tokens": 10_000 * call,
                    "completion_tokens": 500
                });
                turn
            })
            .collect();
        let (base_url, requests) = spawn_openai_mock(turns);
        let mut config = priced_api_config(base_url);
        config.budget.max_task_retry_usd = 0.05;
        let dispatcher = make_bare_dispatcher(config, temp.path())
            .await
            .with_feedback(recording_feedback(temp.path()));
        let task = TaskDef {
            id: "T01".to_string(),
            title: "Read the notes".to_string(),
            model_hint: Some("api-model".to_string()),
            timeout_secs: FIXTURE_HANG_GUARD_SECS,
            ..make_task_def("focused")
        };
        let spec = make_spec(&task);
        let ctx = || {
            CellContext::new()
                .with_cell_id("T01".to_string())
                .with_run_id("task-capped".to_string())
        };

        let error = dispatcher
            .dispatch(&spec, Vec::new(), &ctx())
            .await
            .expect_err("the task's ceiling stops the attempt");
        assert_eq!(
            requests.lock().len(),
            2,
            "$0.011 + $0.021, and a third like the second passes $0.05"
        );
        let RokoError::Gateway {
            category: "budget",
            retryable: false,
            message,
        } = &error
        else {
            panic!("a budget stop the task executor does not retry: {error:?}");
        };
        assert!(
            message.starts_with("task budget exhausted: the attempt's next model call"),
            "{message}"
        );
        assert!(message.contains("budget.max_task_retry_usd"), "{message}");
        let verdicts = jsonl_rows_where(
            &temp.path().join(".roko/runs/task-capped/attempts.jsonl"),
            1,
            |row| row["schema_version"] == "roko.verdict/1",
        )
        .await;
        assert_eq!(
            verdicts[0]["outcome"], "budget_exhausted",
            "{}",
            verdicts[0]
        );

        // $0.032 of $0.05: the next attempt starts, and its first call,
        // $0.031, reaches the ceiling, so it makes no second.
        dispatcher
            .dispatch(&spec, Vec::new(), &ctx())
            .await
            .expect_err("the task's ceiling stops the second attempt");
        assert_eq!(requests.lock().len(), 3);
        let refused = dispatcher
            .dispatch(&spec, Vec::new(), &ctx())
            .await
            .expect_err("no attempt starts at the ceiling");
        assert!(
            matches!(
                refused,
                RokoError::BudgetExceeded {
                    dimension: "task_cost_micro_usd",
                    ..
                }
            ),
            "{refused:?}"
        );
        assert_eq!(requests.lock().len(), 3, "and no model call is made");
    }

    /// SL-02: a Claude CLI attempt keeps a spend limit of its own,
    /// `--max-budget-usd`, at the smallest cap left: the task's ceiling,
    /// `budget.max_task_retry_usd`'s $5 by default, or the day's when that
    /// is less. With no cap at all the flag is not passed.
    #[tokio::test]
    async fn a_claude_cli_attempt_gets_its_task_ceiling_as_its_spend_limit() {
        let limit = |configure: fn(&mut RokoConfig)| async move {
            let temp = tempdir().expect("tempdir");
            let (dispatcher, task) = make_batch_dispatcher(&temp, 0.01, configure).await;
            dispatcher
                .dispatch(&make_spec(&task), Vec::new(), &batch_ctx())
                .await
                .expect("the attempt runs");
            let args = std::fs::read_to_string(temp.path().join("provider-args")).expect("args");
            args.split_whitespace()
                .skip_while(|arg| *arg != "--max-budget-usd")
                .nth(1)
                .map(str::to_string)
        };
        assert_eq!(
            limit(|_| {}).await.as_deref(),
            Some("5.000000"),
            "the default"
        );
        let day = limit(|config| config.budget.max_daily_usd = 1.5).await;
        assert_eq!(day.as_deref(), Some("1.500000"), "the day has less left");
        let uncapped = limit(|config| config.budget.max_task_retry_usd = 0.0).await;
        assert_eq!(uncapped, None, "no cap, no flag");
    }

    /// A try under a $0.05 cap whose scripted calls cost $0.011 and $0.021
    /// (`turns`, in order): the plan's budget refuses a third call like the
    /// second. `check.sh` passes once `src/voice.cpp` returns 1. With `judge`,
    /// `[gates] llm_judge` is on, a check that calls a model.
    async fn budget_stopped_try(
        temp: &Path,
        turns: Vec<serde_json::Value>,
        judge: bool,
    ) -> (
        GraphTaskDispatcher,
        TaskExecutionSpec,
        Arc<parking_lot::Mutex<Vec<serde_json::Value>>>,
    ) {
        std::fs::write(temp.join("check.sh"), "grep -q 'return 1' src/voice.cpp\n")
            .expect("check.sh");
        let turns = turns
            .into_iter()
            .zip(1_u32..)
            .map(|(mut turn, call)| {
                turn["usage"] = serde_json::json!({
                    "prompt_tokens": 10_000 * call,
                    "completion_tokens": 500
                });
                turn
            })
            .chain(std::iter::once(final_turn("done")))
            .collect();
        let (base_url, requests) = spawn_openai_mock(turns);
        let mut config = priced_api_config(base_url);
        config.gates.llm_judge = judge;
        let dispatcher = make_bare_dispatcher(config, temp)
            .await
            .with_plan_budget(0.05, 0.0, false)
            .with_feedback(recording_feedback(temp));
        let task = TaskDef {
            id: "T05".to_string(),
            title: "The console".to_string(),
            model_hint: Some("api-model".to_string()),
            timeout_secs: FIXTURE_HANG_GUARD_SECS,
            files: vec!["src/voice.cpp".to_string()],
            verify: vec![verify_step("test", "bash check.sh")],
            ..make_task_def("focused")
        };
        (dispatcher, make_spec(&task), requests)
    }

    /// bug-3e04a6: phase 6's T5 try 2 ran its task's check green three
    /// seconds before the plan's budget stopped it, at the call that would
    /// have handed it back, and was thrown away. The task's checks now judge
    /// the work a try the budget stopped left, with no model call: they pass,
    /// so the try passes and its verdict names the bound, and the plan still
    /// starts no further task.
    #[tokio::test]
    async fn a_try_the_budget_stopped_passes_when_its_checks_pass() {
        let temp = tempdir().expect("tempdir");
        let fix = serde_json::json!({
            "path": "src/voice.cpp",
            "content": "int voice() { return 1; }\n"
        });
        let checks = serde_json::json!({ "build": "checks" });
        let (dispatcher, spec, requests) = budget_stopped_try(
            temp.path(),
            vec![
                tool_call_turn("c1", "write_file", fix),
                tool_call_turn("c2", "run_tests", checks),
            ],
            false,
        )
        .await;
        let ctx = CellContext::new()
            .with_cell_id("T05".to_string())
            .with_run_id("capped".to_string());

        let outputs = dispatcher
            .dispatch(&spec, Vec::new(), &ctx)
            .await
            .expect("its checks pass on the work it left");

        assert_eq!(
            requests.lock().len(),
            2,
            "the hand-off is never made, and no check calls a model"
        );
        let said = outputs[0].body.as_text().unwrap_or_default().to_string();
        assert!(
            said.contains("the task's checks passed on the work it left"),
            "{said}"
        );
        let verdicts = jsonl_rows_where(
            &temp.path().join(".roko/runs/capped/attempts.jsonl"),
            1,
            |row| row["schema_version"] == "roko.verdict/1",
        )
        .await;
        assert_eq!(verdicts[0]["outcome"], "passed", "{}", verdicts[0]);
        assert_eq!(verdicts[0]["bound"], "budget", "{}", verdicts[0]);
        let stop = dispatcher
            .plan_dispatch_stop(&spec.plan_id)
            .expect("the plan starts no further task");
        assert!(stop.starts_with("plan budget exhausted"), "{stop}");
    }

    /// bug-3e04a6: a try the budget stopped whose checks fail on the work it
    /// left stays budget_exhausted, the harness's stop and never the agent's
    /// failure, with the steps its checks ran; and no model call diagnoses
    /// them.
    #[tokio::test]
    async fn a_try_the_budget_stopped_whose_checks_fail_stays_budget_exhausted() {
        let temp = tempdir().expect("tempdir");
        std::fs::create_dir_all(temp.path().join("src")).expect("src");
        std::fs::write(temp.path().join("src/voice.cpp"), "int voice();\n").expect("voice.cpp");
        let half = serde_json::json!({
            "path": "src/voice.cpp",
            "content": "int voice() { return 0; }\n"
        });
        let read = serde_json::json!({ "path": "src/voice.cpp" });
        let (dispatcher, spec, requests) = budget_stopped_try(
            temp.path(),
            vec![
                tool_call_turn("c1", "write_file", half),
                tool_call_turn("c2", "read_file", read),
            ],
            false,
        )
        .await;
        let ctx = CellContext::new()
            .with_cell_id("T05".to_string())
            .with_run_id("capped".to_string());

        let error = dispatcher
            .dispatch(&spec, Vec::new(), &ctx)
            .await
            .expect_err("its checks fail");

        assert!(
            matches!(
                error,
                RokoError::Gateway {
                    category: "budget",
                    retryable: false,
                    ..
                }
            ),
            "a budget stop the task executor does not retry: {error:?}"
        );
        assert_eq!(
            requests.lock().len(),
            2,
            "no model call diagnoses the failed check"
        );
        let verdicts = jsonl_rows_where(
            &temp.path().join(".roko/runs/capped/attempts.jsonl"),
            1,
            |row| row["schema_version"] == "roko.verdict/1",
        )
        .await;
        assert_eq!(
            verdicts[0]["outcome"], "budget_exhausted",
            "{}",
            verdicts[0]
        );
        assert_eq!(verdicts[0]["steps"][0]["passed"], false, "{}", verdicts[0]);
        assert!(dispatcher.plan_dispatch_stop(&spec.plan_id).is_some());
    }

    /// bug-b364d9, the lead's condition on bug-3e04a6: a try the plan's
    /// budget stopped whose task has a check that calls a model, here
    /// `[gates] llm_judge`, which its local-only checks skip, is not fully
    /// checked. It settles unverified, its record naming the reason and the
    /// check, and no model call judges it. A try whose checks are all local
    /// passes ([`a_try_the_budget_stopped_passes_when_its_checks_pass`]).
    #[tokio::test]
    async fn a_try_the_budget_stopped_with_model_checks_skipped_is_not_fully_checked() {
        let temp = tempdir().expect("tempdir");
        let fix = serde_json::json!({
            "path": "src/voice.cpp",
            "content": "int voice() { return 1; }\n"
        });
        let checks = serde_json::json!({ "build": "checks" });
        let (dispatcher, spec, requests) = budget_stopped_try(
            temp.path(),
            vec![
                tool_call_turn("c1", "write_file", fix),
                tool_call_turn("c2", "run_tests", checks),
            ],
            true,
        )
        .await;
        let ctx = CellContext::new()
            .with_cell_id("T05".to_string())
            .with_run_id("capped".to_string());

        dispatcher
            .dispatch(&spec, Vec::new(), &ctx)
            .await
            .expect("its local checks pass on the work it left");

        assert_eq!(requests.lock().len(), 2, "no model call judges it");
        let verdicts = jsonl_rows_where(
            &temp.path().join(".roko/runs/capped/attempts.jsonl"),
            1,
            |row| row["schema_version"] == "roko.verdict/1",
        )
        .await;
        assert_eq!(verdicts[0]["gate_verdict"], "unverified", "{}", verdicts[0]);
        let skipped = verdicts[0]["steps"]
            .as_array()
            .and_then(|steps| {
                steps
                    .iter()
                    .find(|step| step["rung"] == "budget:model_checks")
            })
            .unwrap_or_else(|| panic!("a step names the skipped checks: {}", verdicts[0]));
        assert_eq!(
            skipped["skip_reason"], "model checks skipped: the plan's budget was spent (llm-judge)",
            "{skipped}"
        );
    }

    /// gap-8548e3: a run held to a budget cap never calls a model roko has no
    /// price for, since the cap could not count the call. With no priced
    /// model to fall back on, the task fails before any call, naming the
    /// model and the fix, and is not retried; a priced model on the same
    /// provider takes the task instead; and without a cap the unpriced model
    /// runs as before.
    #[tokio::test]
    async fn capped_run_with_an_unpriced_model_is_refused_up_front() {
        let unpriced = |base_url: String| {
            let mut config = priced_api_config(base_url);
            let profile = config.models.get_mut("api-model").expect("api-model");
            profile.cost_input_per_m = None;
            profile.cost_output_per_m = None;
            config
        };
        let task = TaskDef {
            id: "T01".to_string(),
            title: "Read the notes".to_string(),
            model_hint: Some("api-model".to_string()),
            timeout_secs: FIXTURE_HANG_GUARD_SECS,
            ..make_task_def("focused")
        };
        let spec = make_spec(&task);

        let temp = tempdir().expect("tempdir");
        let (base_url, requests) = spawn_openai_mock(vec![final_turn("done")]);
        // Its fallback has no price either.
        let mut config = unpriced(base_url);
        let other = ModelProfile {
            slug: "api-other-1".to_string(),
            ..config.models["api-model"].clone()
        };
        config.models.insert("api-other".to_string(), other);
        config.routing.fallback_models = vec!["api-other".to_string()];
        let dispatcher = make_bare_dispatcher(config, temp.path())
            .await
            .with_plan_budget(0.50, 0.0, false);
        let error = dispatcher
            .dispatch(&spec, Vec::new(), &batch_ctx())
            .await
            .expect_err("refused before any call");
        let RokoError::Gateway {
            retryable: false,
            message,
            ..
        } = &error
        else {
            panic!("a refusal the task executor does not retry: {error:?}");
        };
        assert!(
            message.contains("`api-model` on `mock_api`: has no price"),
            "{message}"
        );
        assert!(message.contains("Give api-model a price"), "{message}");
        assert!(
            message.contains("(api-other: has no price") && !message.contains("API key"),
            "{message}"
        );
        assert!(requests.lock().is_empty(), "no call was made");

        let temp = tempdir().expect("tempdir");
        let (base_url, requests) = spawn_openai_mock(vec![final_turn("done")]);
        let mut config = unpriced(base_url);
        let priced = ModelProfile {
            slug: "api-priced-1".to_string(),
            cost_input_per_m: Some(1.0),
            cost_output_per_m: Some(2.0),
            ..config.models["api-model"].clone()
        };
        config.models.insert("api-priced".to_string(), priced);
        config.routing.fallback_models = vec!["api-priced".to_string()];
        let dispatcher = make_bare_dispatcher(config, temp.path())
            .await
            .with_plan_budget(0.50, 0.0, false);
        dispatcher
            .dispatch(&spec, Vec::new(), &batch_ctx())
            .await
            .expect("the priced model takes the task");
        {
            let requests = requests.lock();
            assert_eq!(requests.len(), 1, "{requests:?}");
            assert_eq!(requests[0]["model"], "api-priced-1");
        }

        let temp = tempdir().expect("tempdir");
        let (base_url, requests) = spawn_openai_mock(vec![final_turn("done")]);
        let dispatcher = make_bare_dispatcher(unpriced(base_url), temp.path()).await;
        dispatcher
            .dispatch(&spec, Vec::new(), &batch_ctx())
            .await
            .expect("without a cap the model runs");
        assert_eq!(requests.lock().len(), 1);
    }

    /// gap-e14344: a capped attempt on the Claude CLI also gets the CLI's
    /// own spend limit, `--max-budget-usd`, at what the attempt can still
    /// spend, as a second fence behind roko's check of what it streams. A
    /// run the CLI stopped there is a budget stop: settled budget_exhausted
    /// at the cost the CLI reported, not retried, not a provider failure.
    /// Without a cap, the task's ceiling off too, the flag is not passed.
    #[tokio::test]
    async fn a_capped_claude_cli_attempt_gets_a_native_spend_limit() {
        // Like Claude Code 2.1.282: given --max-budget-usd, this run passes
        // it and ends with the CLI's own budget stop.
        let script = r#"#!/bin/sh
set -eu
cat >/dev/null
echo run >> "$(dirname -- "$0")/runs"
printf '%s\n' "$*" >> "$(dirname -- "$0")/provider-args"
case " $* " in
  *" --max-budget-usd "*)
    printf '%s\n' '{"type":"result","subtype":"error_max_budget_usd","is_error":true,"num_turns":3,"total_cost_usd":0.06,"usage":{"input_tokens":5,"output_tokens":10},"errors":["Reached maximum budget"]}'
    exit 1
    ;;
esac
printf '%s\n' '{"type":"content_block_delta","delta":{"text":"batch-output"}}'
printf '%s\n' '{"type":"result","session_id":"sess-b","model":"claude-sonnet-4-6","total_cost_usd":0.01,"usage":{"input_tokens":5,"output_tokens":10}}'
"#;
        let temp = tempdir().expect("tempdir");
        let (dispatcher, task) = make_scripted_batch_dispatcher(&temp, script, |_| {}).await;
        let dispatcher = dispatcher
            .with_plan_budget(0.10, 0.0, false)
            .with_feedback(recording_feedback(temp.path()));
        let spec = make_spec(&task);
        let ctx = CellContext::new()
            .with_cell_id("T01".to_string())
            .with_run_id("native-limit".to_string());

        let error = dispatcher
            .dispatch(&spec, Vec::new(), &ctx)
            .await
            .expect_err("the CLI stops at its limit");

        let RokoError::Gateway {
            category: "budget",
            retryable: false,
            message,
        } = &error
        else {
            panic!("a budget stop the task executor does not retry: {error:?}");
        };
        assert!(
            message.contains("stopped at its spend limit (--max-budget-usd $0.1000) after $0.0600"),
            "{message}"
        );
        let runs = std::fs::read_to_string(temp.path().join("runs")).expect("runs");
        assert_eq!(runs.lines().count(), 1, "one run, no retry or failover");
        let args = std::fs::read_to_string(temp.path().join("provider-args")).expect("args");
        assert!(args.contains("--max-budget-usd 0.100000"), "{args}");
        let spent = dispatcher.plan_budget_snapshot(&spec.plan_id).spent_usd;
        assert!((spent - 0.06).abs() < 1e-9, "the CLI's own cost: {spent}");
        let verdicts = jsonl_rows_where(
            &temp.path().join(".roko/runs/native-limit/attempts.jsonl"),
            1,
            |row| row["schema_version"] == "roko.verdict/1",
        )
        .await;
        assert_eq!(
            verdicts[0]["outcome"], "budget_exhausted",
            "{}",
            verdicts[0]
        );

        let temp = tempdir().expect("tempdir");
        let (dispatcher, task) = make_scripted_batch_dispatcher(&temp, script, |config| {
            config.budget.max_task_retry_usd = 0.0;
        })
        .await;
        dispatcher
            .dispatch(&make_spec(&task), Vec::new(), &batch_ctx())
            .await
            .expect("without a cap the run has no limit of its own");
        let args = std::fs::read_to_string(temp.path().join("provider-args")).expect("args");
        assert!(!args.contains("--max-budget-usd"), "{args}");
    }
}

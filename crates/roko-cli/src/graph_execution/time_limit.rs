//! A Graph plan run's time limit: `[timeouts] plan_total_secs` (bug-bfb75a),
//! or in FAST mode its deadline, `ROKO_FAST_PLAN_DEADLINE_SECS` (gap-9efe8e).
//!
//! One timer serves both. Every plan run is armed with one unless the limit
//! is `0`: once the run has gone on that long, it stops through its
//! [`PlanRunInterruptHandle`] as on SIGTERM. The running graph is cancelled,
//! its checkpoint is finalized as `interrupted`, and the run exits 143;
//! `--resume-plan` continues it. Its summary and `--log-file` name the stop
//! [`PlanRunInterrupt::TimeLimit`] (`time-limit`), or for a FAST run, whose
//! own, shorter deadline replaces the configured limit,
//! [`PlanRunInterrupt::Deadline`] (`deadline`).
//!
//! In a CLI run the stop has the backstop a signal's has
//! ([`super::plan_runner::install_plan_run_signal_handlers`]): a stop that
//! hangs is forced out a grace period later, so no run outlives its limit by
//! more than that (find-493ee1).

use std::time::Duration;

use roko_core::config::RokoConfig;

use super::fast_lane::FastMode;
use super::plan_runner::{PlanRunInterrupt, PlanRunInterruptHandle};
use crate::runner::types::effective_plan_timeout_secs;

/// Stops its run once the run's time limit has passed; dropping it disarms.
#[derive(Debug)]
pub struct RunTimeLimit {
    timer: tokio::task::JoinHandle<()>,
}

impl Drop for RunTimeLimit {
    fn drop(&mut self) {
        self.timer.abort();
    }
}

/// Arm the time limit of `interrupt`'s run, which has been going for
/// `elapsed`: the deadline of a `fast` run, else `config`'s `[timeouts]
/// plan_total_secs`; `None` when that is `0`.
#[must_use]
pub fn arm(
    interrupt: &PlanRunInterruptHandle,
    config: &RokoConfig,
    fast: Option<&FastMode>,
    elapsed: Duration,
) -> Option<RunTimeLimit> {
    let (limit, reason) = match fast {
        Some(fast) => (fast.deadline, PlanRunInterrupt::Deadline),
        None => {
            let secs = effective_plan_timeout_secs(config);
            if secs == 0 {
                return None;
            }
            (Duration::from_secs(secs), PlanRunInterrupt::TimeLimit)
        }
    };
    Some(arm_after(interrupt, limit, elapsed, reason))
}

/// Stop `interrupt`'s run as `reason` once it has run `limit`, `elapsed` of
/// it gone already.
fn arm_after(
    interrupt: &PlanRunInterruptHandle,
    limit: Duration,
    elapsed: Duration,
    reason: PlanRunInterrupt,
) -> RunTimeLimit {
    let interrupt = interrupt.clone();
    let timer = tokio::spawn(async move {
        tokio::time::sleep(limit.saturating_sub(elapsed)).await;
        if interrupt.request(reason) {
            tracing::warn!(
                limit_secs = limit.as_secs(),
                stop = reason.label(),
                "{} elapsed; stopping the plan run, which --resume-plan continues",
                reason.cause()
            );
        }
    });
    RunTimeLimit { timer }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wait up to two seconds for a stop request on `interrupt`.
    async fn stop_of(interrupt: &PlanRunInterruptHandle) -> Option<PlanRunInterrupt> {
        for _ in 0..200 {
            if interrupt.requested().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        interrupt.requested()
    }

    /// bug-bfb75a: a run stops at its time limit, counted from its start,
    /// as a time limit its summary and log tell apart from SIGTERM; a limit
    /// of `0` arms nothing, and dropping the limit disarms it.
    #[tokio::test]
    async fn a_run_stops_at_its_time_limit() {
        let interrupt = PlanRunInterruptHandle::default();
        let _limit = arm_after(
            &interrupt,
            Duration::from_millis(400),
            Duration::from_millis(300),
            PlanRunInterrupt::TimeLimit,
        );
        assert_eq!(stop_of(&interrupt).await, Some(PlanRunInterrupt::TimeLimit));

        let disarmed = PlanRunInterruptHandle::default();
        drop(arm_after(
            &disarmed,
            Duration::from_millis(50),
            Duration::ZERO,
            PlanRunInterrupt::TimeLimit,
        ));
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(disarmed.requested(), None);

        let config = |toml: &str| RokoConfig::from_toml(toml).expect("roko.toml");
        let off = config("[timeouts]\nplan_total_secs = 0\n");
        assert!(
            arm(
                &PlanRunInterruptHandle::default(),
                &off,
                None,
                Duration::ZERO
            )
            .is_none()
        );
        let hour = config("[timeouts]\nplan_total_secs = 3600\n");
        let armed = PlanRunInterruptHandle::default();
        assert!(arm(&armed, &hour, None, Duration::ZERO).is_some());
        assert_eq!(armed.requested(), None);
    }

    /// gap-9efe8e: a FAST run's deadline replaces the configured limit, even
    /// one of `0`, and stops the run as a deadline, which the summary and
    /// `--log-file` can tell apart from SIGTERM and from the time limit.
    #[tokio::test]
    async fn an_elapsed_fast_deadline_stops_the_run_as_a_deadline() {
        let off = RokoConfig::from_toml("[timeouts]\nplan_total_secs = 0\n").expect("roko.toml");
        let fast = FastMode {
            deadline: Duration::from_millis(10),
            attempts: super::super::fast_lane::FastAttemptBounds {
                max_turns: 6,
                cargo_profile: None,
            },
        };
        let interrupt = PlanRunInterruptHandle::default();
        let _deadline = arm(&interrupt, &off, Some(&fast), Duration::ZERO);
        assert_eq!(stop_of(&interrupt).await, Some(PlanRunInterrupt::Deadline));
    }
}

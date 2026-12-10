//! What the run knows of each of its plans.
//!
//! One [`GraphTaskDispatcher`] serves every plan of a run, a chat host's
//! plans included. What it knows of one plan is one [`PlanRunState`], by plan
//! id, in one map behind one lock ([`PlanRuns`]), as what it knows of one
//! task between its tries is a [`super::task_run::TaskRunState`]. The map is
//! ordered by plan id, which is the order the other running plans reach a
//! task's prompt in.
//!
//! The lock is held for short synchronous reads and writes only, never across
//! an `.await`. The one read under it that touches disk is a plan's
//! `[meta] workspace_rungs`, read once per plan, so that two tasks starting
//! at once read it once.

use std::collections::{BTreeMap, HashSet};

/// What the run knows of one plan.
#[derive(Debug, Default)]
pub(super) struct PlanRunState {
    /// Whether the plan's tasks run the workspace's `[[gates.rungs]]`
    /// (`[meta] workspace_rungs`), read once from its `tasks.toml`; `None`
    /// until read ([`super::GraphTaskDispatcher::plan_runs_workspace_rungs`]).
    pub(super) workspace_rungs: Option<bool>,
    /// The notices about the plan's work domains already logged, such as a
    /// domain whose tasks face no workspace rungs for want of a
    /// `[gates.packs]` entry (`pack_rungs`).
    pub(super) notices: HashSet<String>,
    /// The plan's verified tasks wait for a person's approval before they
    /// are accepted (gap-0d64d5,
    /// [`super::GraphTaskDispatcher::hold_for_approval`]).
    pub(super) holds_for_approval: bool,
    /// The subject the accepted commits of a one-task plan named for people
    /// take (gap-c2efe7, [`super::GraphTaskDispatcher::name_commits`]).
    pub(super) commit_title: Option<String>,
    /// The areas the plan's tasks write, while it runs
    /// ([`super::GraphTaskDispatcher::plan_started`]).
    pub(super) running_areas: Option<Vec<String>>,
}

/// Every plan's [`PlanRunState`], by plan id, behind one lock.
#[derive(Debug, Default)]
pub(super) struct PlanRuns {
    plans: parking_lot::Mutex<BTreeMap<String, PlanRunState>>,
}

impl PlanRuns {
    /// `f` over the state of plan `plan_id`, a fresh one when it has none
    /// yet.
    pub(super) fn with<R>(&self, plan_id: &str, f: impl FnOnce(&mut PlanRunState) -> R) -> R {
        let mut plans = self.plans.lock();
        if let Some(state) = plans.get_mut(plan_id) {
            return f(state);
        }
        f(plans.entry(plan_id.to_string()).or_default())
    }

    /// The plans running now, by id, with the areas their tasks write.
    pub(super) fn running(&self) -> Vec<(String, Vec<String>)> {
        self.plans
            .lock()
            .iter()
            .filter_map(|(plan_id, state)| {
                state
                    .running_areas
                    .as_ref()
                    .map(|areas| (plan_id.clone(), areas.clone()))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only running plans are listed, by id, and a finished plan leaves.
    #[test]
    fn running_plans_are_listed_by_id_until_they_finish() {
        let plans = PlanRuns::default();
        for (plan, area) in [("plan-b", "b"), ("plan-a", "a"), ("plan-c", "c")] {
            plans.with(plan, |state| {
                state.running_areas = Some(vec![area.to_string()]);
            });
        }
        plans.with("plan-d", |state| state.holds_for_approval = true);
        plans.with("plan-c", |state| state.running_areas = None);

        assert_eq!(
            plans.running(),
            [
                ("plan-a".to_string(), vec!["a".to_string()]),
                ("plan-b".to_string(), vec!["b".to_string()]),
            ]
        );
    }
}

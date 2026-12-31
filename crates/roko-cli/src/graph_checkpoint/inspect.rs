//! Inspecting a plan's canonical checkpoint without preparing it: what it recorded and
//! whether its run has stopped.

use super::*;

impl CheckpointInspection {
    /// The run's SPENT, by the rule every surface shares (roko's design
    /// system §4.8, bug-80c642): the settled spend plus what the tries in
    /// flight have spent so far, both from this one commit, so each call
    /// counts once whether its try has settled or not. `roko status`, `roko
    /// plan status` and `roko diagnose` read it here. `None` when a checkpoint
    /// from before generations has no readable ledger.
    #[must_use]
    pub fn spent_usd(&self) -> Option<f64> {
        self.spent_micro_usd.map(|spent| {
            spent.saturating_add(self.held_micro_usd.unwrap_or(0)) as f64 / 1_000_000.0
        })
    }

    /// The run's TASKS, by the rule every surface shares (roko's design
    /// system §4.8, bug-d7afee; [`roko_core::dashboard_snapshot::tasks_reading`]):
    /// of `tasks`, the plan's tasks, those whose output the checkpoint
    /// committed with a passing verdict, and how many tasks there are. Each
    /// record reads as the outcome roko reports when its task completes
    /// ([`recorded_outcome`]), so the run counts its tasks here as its live
    /// view does: a pass, a pass over failures that were already there, or a
    /// task whose work was already done (bug-693bb3), and not a task no check
    /// judged. `roko status`, `roko plan status`, `roko diagnose` and `roko
    /// plan list` read it here. A crashed run's manifest has no verdict
    /// summary yet, so this reads the committed records.
    #[must_use]
    pub fn tasks_reading<'a>(&self, tasks: impl IntoIterator<Item = &'a str>) -> (usize, usize) {
        let tasks: Vec<&str> = tasks.into_iter().collect();
        let ended = tasks
            .iter()
            .filter_map(|task| self.recorded.get(*task))
            .map(|verdict| {
                roko_core::dashboard_snapshot::classify_task_outcome(recorded_outcome(
                    *verdict,
                    self.manifest.status,
                ))
            });
        roko_core::dashboard_snapshot::tasks_reading(ended, tasks.len())
    }
}

/// The outcome roko reports for a task whose output a run that stands at
/// `run` recorded with gate `verdict`: its verdict's
/// ([`crate::runner::graph_tui_bridge::completed_outcome`]). A record from
/// before roko stamped verdicts on task outputs (bug-7e1b6b) says nothing of
/// its checks, so it passed only in a run that succeeded, which every task
/// passed. TASKS counts the task by it, and `roko plan status` and `roko
/// diagnose` show its row by it (bug-d7afee).
#[must_use]
pub fn recorded_outcome(
    verdict: Option<TaskGateVerdict>,
    run: GraphCheckpointStatus,
) -> &'static str {
    match verdict {
        None if run == GraphCheckpointStatus::Succeeded => {
            roko_core::dashboard_snapshot::TASK_OUTCOME_PASSED
        }
        verdict => crate::runner::graph_tui_bridge::completed_outcome(verdict),
    }
}

/// Whether run `run_id`, which a plan's checkpoint still records as
/// `running`, has stopped (bug-693bb3): its run manifest is closed or names
/// a process that is certainly gone, as `roko serve` tells it when it
/// settles runs ([`roko_serve::interrupted_runs::run_has_stopped`]); without
/// a run manifest, no process holds the workspace's runner lock. It only
/// reads.
#[must_use]
pub fn running_checkpoint_has_stopped(workdir: &Path, run_id: &str) -> bool {
    roko_serve::interrupted_runs::run_has_stopped(workdir, run_id).unwrap_or_else(|| {
        crate::workspace_lock::runner_lock_holder(roko_fs::RokoLayout::for_project(&workdir).root())
            .is_none()
    })
}

/// Read `plan_id`'s canonical checkpoint under `.roko/state/graph/` for
/// inspection, or `None` when it has no manifest.
///
/// # Errors
///
/// Returns an error when the manifest exists but cannot be read or parsed.
pub fn inspect_canonical_checkpoint(
    workdir: &Path,
    plan_id: &str,
) -> Result<Option<CheckpointInspection>> {
    let paths = resolve_checkpoint_paths(workdir, None, plan_id, 1)?;
    if !paths.manifest.is_file() {
        return Ok(None);
    }
    let manifest = read_manifest(&paths.manifest)?;
    // The cost a resume takes: what the generation committed, or the ledger's
    // own before generations, with what the holds of the same commit spent
    // (bug-80c642).
    let held = |holds: &[CommittedHold]| {
        holds
            .iter()
            .map(CommittedHold::unbooked_micro_usd)
            .fold(0_u64, u64::saturating_add)
    };
    let cost = match &manifest.committed {
        Some(committed) => Some((
            committed.spent_micro_usd,
            committed.reserved_micro_usd,
            held(&committed.holds),
        )),
        None => std::fs::read(&paths.costs)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<GraphCostLedgerState>(&bytes).ok())
            .map(|ledger| {
                (
                    ledger.spent_micro_usd,
                    ledger.reserved_micro_usd,
                    held(&ledger.holds),
                )
            }),
    };
    let recorded = match counted_records(
        &paths.activities,
        &manifest.plan_id,
        &manifest.run_id,
        manifest.committed.as_ref(),
    ) {
        Ok(records) => recorded_outputs(&records),
        Err(error) => {
            tracing::warn!(
                activities = %paths.activities.display(),
                %error,
                "the Activity log does not read; no task output counts as recorded"
            );
            BTreeMap::new()
        }
    };
    let invalidated_on_resume = manifest
        .extensions
        .get(GATE_VERDICT_EXTENSION)
        .and_then(|extension| {
            serde_json::from_value::<GateVerdictSummary>(extension.value.clone()).ok()
        })
        .map(|summary| summary.invalidated_on_resume)
        .unwrap_or_default();
    Ok(Some(CheckpointInspection {
        recorded,
        replaced_at_ms: latest_archive_ms(&paths),
        spent_micro_usd: cost.map(|(spent, _, _)| spent),
        reserved_micro_usd: cost.map(|(_, reserved, _)| reserved),
        held_micro_usd: cost.map(|(_, _, held)| held),
        invalidated_on_resume,
        manifest,
        paths,
    }))
}

/// Node ids `records` hold, each with the gate verdict of its latest record.
pub(super) fn recorded_outputs(
    records: &[RecordEntry],
) -> BTreeMap<String, Option<TaskGateVerdict>> {
    records
        .iter()
        .map(|entry| {
            let verdict = TaskGateVerdict::from_signals(&entry.signals);
            (entry.node_id.clone(), verdict)
        })
        .collect()
}

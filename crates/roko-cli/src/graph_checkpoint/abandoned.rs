//! Attempts a run left open: a resume settles each as `abandoned`, with its cost, in the
//! run's records and `learn/costs.jsonl` (bug-b7f6a8), and a stopping process marks its
//! open checkpoints interrupted.

use roko_learn::telemetry::AttemptKeyed;

use super::*;
use crate::graph_task_dispatch::SettledCostRow;

/// The tasks of plan `plan_id` whose latest attempt in the run's attempt log
/// (`records`) a stop cut off: it never settled, or the run cancelled it. A
/// task in `recorded`, whose output the Activity log holds, is left out: its
/// attempt finished, even if the process stopped before its verdict line was
/// written.
pub(super) fn interrupted_attempts(
    records: &RunRecords,
    plan_id: &str,
    recorded: &BTreeSet<String>,
) -> Vec<InterruptedAttempt> {
    let outcomes: BTreeMap<&str, AttemptOutcome> = records
        .verdicts
        .iter()
        .map(|verdict| {
            (
                verdict.record.identity.attempt_key.as_str(),
                verdict.record.outcome,
            )
        })
        .collect();
    let mut latest: BTreeMap<&str, &AttemptOpenRecord> = BTreeMap::new();
    for open in records.opens.iter().map(|open| &open.record) {
        let identity = &open.identity;
        if identity.plan_id != plan_id {
            continue;
        }
        let newer = latest
            .get(identity.task_id.as_str())
            .is_none_or(|seen| seen.identity.attempt < identity.attempt);
        if newer {
            latest.insert(identity.task_id.as_str(), open);
        }
    }
    latest
        .into_values()
        .filter(|open| {
            let node = open.identity.node_id.as_deref();
            !recorded.contains(node.unwrap_or(&open.identity.task_id))
        })
        .filter_map(|open| {
            let cancelled = match outcomes.get(open.identity.attempt_key.as_str()) {
                None => false,
                Some(AttemptOutcome::Cancelled) => true,
                Some(_) => return None,
            };
            Some(InterruptedAttempt {
                task_id: open.identity.task_id.clone(),
                attempt_key: open.identity.attempt_key.clone(),
                started_at_ms: open.attempt_started_at,
                cancelled,
                spent_micro_usd: None,
                estimated_micro_usd: None,
                refused_micro_usd: None,
            })
        })
        .collect()
}

/// Settle each attempt of `attempts` that a stopped process left without a
/// verdict (bug-b7f6a8): an `abandoned` verdict in the run's attempt log at
/// `run_dir`, blamed on the harness, with what the resume charged it when
/// the ledger recorded that. Its open line in `records` names the attempt,
/// and its latest route decision its model. The writer skips a verdict the
/// log already holds, so a resume that stops before its first commit and
/// runs again writes each one once. Best-effort: a failure is logged, and
/// the attempt stays abandoned without a verdict.
///
/// Returns the `learn/costs.jsonl` lines of the attempts whose cost is
/// known, for the resume to append once it has committed (so a resume that
/// stops first writes none, rather than one twice).
pub(super) fn settle_abandoned_attempts(
    run_dir: &Path,
    records: &RunRecords,
    attempts: &[InterruptedAttempt],
) -> Vec<String> {
    let dead: Vec<&InterruptedAttempt> = attempts
        .iter()
        .filter(|attempt| !attempt.cancelled)
        .collect();
    if dead.is_empty() {
        return Vec::new();
    }
    let writer = match TelemetryWriter::spawn(run_dir, TelemetryWriterConfig::default()) {
        Ok(writer) => writer,
        Err(error) => {
            tracing::warn!(
                run_dir = %run_dir.display(),
                %error,
                "resume: the run's attempt log cannot be written; its interrupted attempts stay \
                 without a verdict"
            );
            return Vec::new();
        }
    };
    let mut cost_lines = Vec::new();
    for attempt in dead {
        let Some(open) = records
            .opens
            .iter()
            .map(|open| &open.record)
            .find(|open| open.identity.attempt_key == attempt.attempt_key)
        else {
            continue;
        };
        let outcome = AttemptOutcome::Abandoned;
        let mut verdict = AttemptVerdictRecord::settle(open.identity.clone(), outcome, false);
        verdict.task_spec_hash.clone_from(&open.task_spec_hash);
        verdict.failure_class = Some(AttemptFailureClass {
            basis: Some("process_stopped".to_string()),
            ..AttemptFailureClass::new(outcome)
        });
        verdict.timing.attempt_started_at = open.attempt_started_at;
        verdict.timing.settled_at = Some(i64::try_from(unix_ms()).unwrap_or(i64::MAX));
        if let Some(route) = records.decisions.iter().rev().find(|decision| {
            decision.record.attempt_key.as_deref() == Some(attempt.attempt_key.as_str())
        }) {
            verdict.executed.provider = Some(route.record.selected_provider.clone());
            verdict.executed.model_requested = Some(route.record.selected_model.clone());
            verdict.executed.model_dispatched = Some(route.record.selected_model.clone());
        }
        verdict.cost = abandoned_cost(attempt);
        if let Some(line) = abandoned_cost_line(open, &verdict) {
            cost_lines.push(line);
        }
        writer.submit(verdict);
    }
    let stats = writer.close();
    if stats.dropped > 0 || stats.write_errors > 0 {
        tracing::warn!(
            run_dir = %run_dir.display(),
            dropped = stats.dropped,
            write_errors = stats.write_errors,
            "resume: some interrupted attempts got no `abandoned` verdict"
        );
    }
    cost_lines
}

/// The `learn/costs.jsonl` line of an attempt a resume settled `abandoned`
/// (bug-b7f6a8), so the daily ceiling and the cost totals count what the dead
/// attempt spent: `verdict` is its `abandoned` verdict and `open` the record
/// that opened it, and the row is keyed and settled as the dispatcher writes
/// a live attempt's (`AttemptKeyed` around `graph_task_dispatch::feedback`'s
/// `SettledCostRow`). `None` when its cost is unknown, since a $0 row would
/// read as a free attempt.
pub(super) fn abandoned_cost_line(
    open: &AttemptOpenRecord,
    verdict: &AttemptVerdictRecord,
) -> Option<String> {
    let cost_usd = verdict.cost.billed_usd?;
    let duration_ms = verdict
        .timing
        .settled_at
        .zip(open.attempt_started_at)
        .map_or(0, |(settled, started)| {
            u64::try_from(settled - started).unwrap_or(0)
        });
    let record = CostRecord {
        timestamp: chrono::Utc::now().to_rfc3339(),
        model: verdict
            .executed
            .model_dispatched
            .clone()
            .unwrap_or_default(),
        provider: verdict.executed.provider.clone().unwrap_or_default(),
        role: open.role.clone().unwrap_or_default(),
        plan_id: open.identity.plan_id.clone(),
        task_id: open.identity.task_id.clone(),
        complexity_band: open.tier.clone().unwrap_or_default(),
        input_tokens: 0,
        output_tokens: 0,
        cached_tokens: 0,
        cost_usd,
        duration_ms,
        success: false,
        session_id: String::new(),
        cost_source: verdict.cost.source,
        priced: Some(true),
        api_equiv_usd: None,
        price_snapshot_id: None,
        priced_as: None,
    };
    let row = AttemptKeyed {
        attempt_key: verdict.identity.attempt_key.clone(),
        row: SettledCostRow {
            outcome: verdict.outcome,
            learning_label: verdict.learning_label,
            row: ExecutedRow::new(record, &verdict.executed),
        },
    };
    serde_json::to_string(&row)
        .map_err(|error| {
            tracing::warn!(%error, "resume: an abandoned attempt's cost row did not serialize");
        })
        .ok()
}

/// What an `abandoned` attempt is charged (bug-b7f6a8): its finished calls,
/// plus the call it had in flight at its estimate, with the calls failover
/// settled as refused beside them, as a live attempt's verdict carries them
/// (bug-8bcd98). Unknown when the ledger did not record its hold.
pub(super) fn abandoned_cost(attempt: &InterruptedAttempt) -> AttemptCost {
    let Some(spent) = attempt.spent_micro_usd else {
        return AttemptCost::default();
    };
    let estimated = attempt.estimated_micro_usd;
    let billed = spent.saturating_add(estimated.unwrap_or(0));
    AttemptCost {
        billed_usd: Some(micro_usd_to_usd(billed)),
        source: if estimated.is_some() {
            CostSource::Estimated
        } else {
            CostSource::ProviderUsage
        },
        estimated_usd: estimated.map(micro_usd_to_usd),
        refused_usd: attempt.refused_micro_usd.map(micro_usd_to_usd),
        ..AttemptCost::default()
    }
}

/// Mark each checkpoint this process has open (the plans it is running)
/// `interrupted` by the stop request `by` if it still reads `running`, as a
/// plan run forced out before it could write its own terminal status does on
/// its way out (bug-4641e3), so the checkpoints do not look alive afterwards.
/// Each is marked through its commit point, so a commit that lands later
/// keeps the status (gap-dc1d16); a checkpoint its run already finalized
/// keeps its own. The marks are written on a thread of their own, so a stuck
/// disk cannot hold a forced exit past `timeout`. Returns how many were
/// marked in time.
pub fn mark_open_checkpoints_interrupted(by: &'static str, timeout: Duration) -> usize {
    mark_open_checkpoints_interrupted_where(by, timeout, |_| true)
}

/// [`mark_open_checkpoints_interrupted`] for the open checkpoints whose
/// manifest path `marks` takes.
pub(crate) fn mark_open_checkpoints_interrupted_where(
    by: &'static str,
    timeout: Duration,
    marks: impl Fn(&Path) -> bool,
) -> usize {
    let open: Vec<Arc<CheckpointCommits>> = open_commits()
        .iter()
        .filter(|(manifest, _)| marks(manifest))
        .filter_map(|(_, commits)| commits.upgrade())
        .collect();
    if open.is_empty() {
        return 0;
    }
    let (marked_tx, marked_rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("roko-plan-run-exit-checkpoints".to_string())
        .spawn(move || {
            for commits in open {
                match commits.mark_interrupted(by) {
                    Ok(marked) => {
                        let _ = marked_tx.send(marked);
                    }
                    Err(error) => tracing::warn!(
                        manifest = %commits.path.display(),
                        error = %format!("{error:#}"),
                        "could not mark a running plan's checkpoint interrupted"
                    ),
                }
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "could not mark the running plans' checkpoints interrupted");
        return 0;
    }
    let deadline = Instant::now() + timeout;
    std::iter::from_fn(|| {
        marked_rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok()
    })
    .filter(|marked| *marked)
    .count()
}

/// Set `manifest`'s [`STOP_EXTENSION`] to `by`, or remove it.
pub(super) fn set_stop_cause(
    manifest: &mut GraphCheckpointManifest,
    by: Option<&str>,
) -> Result<()> {
    match by {
        Some(by) => {
            let value = serde_json::json!({ "by": by });
            manifest.extensions.insert(
                STOP_EXTENSION.to_string(),
                host_extension(STOP_EXTENSION, value)?,
            );
        }
        None => {
            manifest.extensions.remove(STOP_EXTENSION);
        }
    }
    Ok(())
}

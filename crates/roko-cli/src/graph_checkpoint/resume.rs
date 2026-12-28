//! Preparing a plan's checkpoint for a run: a fresh one, or the resume of the one on disk.
//!
//! Resume selects the committed generation ([`super::CommittedGeneration`]), matches the
//! recorded graph identity and fingerprint against the plan as authored, migrates older
//! manifests in memory, and replays only the Activity records the generation counts; the
//! resume preview (`roko resume`, `plan run --resume-plan`) reads the same way and writes
//! nothing.

use super::*;

/// Task nodes whose recorded outputs must carry a passing gate verdict before
/// they may be replayed: every task with authored verify steps. A task whose
/// definition cannot be decoded is treated as verify-bearing (fail closed).
pub(super) fn verdict_required_nodes(graph: &Graph) -> std::collections::HashSet<String> {
    graph
        .inner
        .node_weights()
        .filter(|node| node.cell_type == TASK_EXECUTOR_CELL_TYPE)
        .filter(|node| {
            let spec = TaskExecutionSpec::from_config(&node.config);
            !spec.task_def_json.is_empty()
                && serde_json::from_str::<crate::task_parser::TaskDef>(&spec.task_def_json)
                    .map_or(true, |task| !task.verify.is_empty())
        })
        .map(|node| node.id.clone())
        .collect()
}

/// Why a recorded Activity output must not be replayed, or `None` when it may be.
pub(super) fn replay_refusal(
    signals: &[roko_core::Signal],
    verify_required: bool,
) -> Option<String> {
    match TaskGateVerdict::from_signals(signals) {
        Some(verdict) if !verdict.is_replayable() => {
            Some(format!("recorded gate verdict is `{}`", verdict.as_str()))
        }
        // Its verify steps passed, on a tree that already held its work, or
        // failed only on tests that failed before its run.
        Some(
            TaskGateVerdict::Passed
            | TaskGateVerdict::PassedWithPreexistingFailures
            | TaskGateVerdict::AlreadySatisfied,
        ) => None,
        Some(verdict) if verify_required => Some(format!(
            "verify steps are authored but the recorded gate verdict is `{}`",
            verdict.as_str()
        )),
        None if verify_required => {
            Some("verify steps are authored but no gate verdict was recorded".to_string())
        }
        _ => None,
    }
}

/// Refuse, by line number, the recorded Activities that must not be
/// replayed: forced accepts and verify-bearing task outputs without a passing
/// verdict (for example records written before verdicts existed, when a
/// failed verify could be force-accepted). Their nodes re-execute instead of
/// resuming as successes. The log keeps every record, and a record whose line
/// is in `refused`, which an earlier resume refused, stays refused
/// (gap-dc1d16).
///
/// Returns every refused line, and the refused records whose node has no
/// other record to replay: the ones this resume runs again.
pub(super) fn invalidate_unverified_activities(
    records: &[LoggedRecord],
    graph: &Graph,
    refused: &BTreeSet<u64>,
) -> (BTreeSet<u64>, Vec<InvalidatedActivity>) {
    let required = verdict_required_nodes(graph);
    let mut refused = refused.clone();
    let mut invalidated = Vec::new();
    for record in records {
        let entry = &record.entry;
        let reason = match replay_refusal(&entry.signals, required.contains(&entry.node_id)) {
            Some(reason) => reason,
            None if refused.contains(&record.line) => "an earlier resume refused it".to_string(),
            None => continue,
        };
        refused.insert(record.line);
        invalidated.push(InvalidatedActivity {
            node_id: entry.node_id.clone(),
            tick: entry.tick,
            reason,
        });
    }
    // A refused record whose node ran again and left a record to replay is
    // superseded: this resume does not run that node again.
    let replayable: BTreeSet<(&str, u64)> = records
        .iter()
        .filter(|record| !refused.contains(&record.line))
        .map(|record| (record.entry.node_id.as_str(), record.entry.tick))
        .collect();
    invalidated
        .retain(|activity| !replayable.contains(&(activity.node_id.as_str(), activity.tick)));
    (refused, invalidated)
}

/// The records of the Activity log at `path` that count for run `run_id` of
/// plan `plan_id`: those in the prefix `committed` names, less the ones a
/// resume refused, read with the parser a resume replays with (gap-dc1d16).
/// Without a committed generation, as before generations, the prefix is the
/// log's complete records. A missing log has none.
pub(super) fn counted_records(
    path: &Path,
    plan_id: &str,
    run_id: &str,
    committed: Option<&CommittedGeneration>,
) -> std::io::Result<Vec<RecordEntry>> {
    let mut log = match std::fs::read(path) {
        Ok(log) => log,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let committed_len = committed.map_or_else(
        || complete_records_len(&log),
        |generation| generation.activity_bytes,
    );
    log.truncate(usize::try_from(committed_len).unwrap_or(usize::MAX));
    let mut counted = Vec::new();
    for record in activity_records(&log, plan_id, run_id) {
        let record = record?;
        if committed.is_none_or(|generation| !generation.refused_records.contains(&record.line)) {
            counted.push(record.entry);
        }
    }
    Ok(counted)
}

/// The latest gate verdict recorded for each node in `records`.
pub(super) fn recorded_gate_verdicts(records: &[RecordEntry]) -> BTreeMap<String, TaskGateVerdict> {
    records
        .iter()
        .filter_map(|entry| {
            TaskGateVerdict::from_signals(&entry.signals)
                .map(|verdict| (entry.node_id.clone(), verdict))
        })
        .collect()
}

/// The nodes whose output `records` hold.
pub(super) fn recorded_nodes(records: &[RecordEntry]) -> BTreeSet<String> {
    records.iter().map(|entry| entry.node_id.clone()).collect()
}

impl GraphIdentity {
    pub(super) fn of(workdir: &Path, graph: &Graph) -> Result<Self> {
        let legacy = legacy_graph_execution_fingerprint(graph).context("fingerprint Graph")?;
        let current = match authored_plan(workdir, graph) {
            Some(authored) => {
                plan_graph_fingerprint(graph, &authored).context("fingerprint authored plan")?
            }
            None => legacy.clone(),
        };
        Ok(Self { current, legacy })
    }

    pub(super) fn matching(&self, recorded: &str) -> FingerprintMatch {
        if recorded == self.current {
            FingerprintMatch::New
        } else if recorded == self.legacy {
            FingerprintMatch::Legacy
        } else {
            FingerprintMatch::Mismatch
        }
    }
}

/// The authored definition of the plan `graph` was converted from, read from
/// the `tasks.toml` in its task nodes' plan directory.
///
/// `None` when the graph has no plan task nodes or the file cannot be read, and
/// when the file no longer holds exactly the tasks the graph runs (it was
/// edited after the plan was loaded), so the identity never describes tasks
/// other than the ones executing.
pub(super) fn authored_plan(workdir: &Path, graph: &Graph) -> Option<AuthoredPlan> {
    let specs: Vec<TaskExecutionSpec> = graph
        .inner
        .node_weights()
        .filter(|node| node.cell_type == TASK_EXECUTOR_CELL_TYPE)
        .map(|node| TaskExecutionSpec::from_config(&node.config))
        .collect();
    let plan_dir = Path::new(&specs.first()?.plan_dir);
    if plan_dir.as_os_str().is_empty() {
        return None;
    }
    let path = [plan_dir.to_path_buf(), workdir.join(plan_dir)]
        .into_iter()
        .map(|dir| dir.join("tasks.toml"))
        .find(|path| path.is_file())?;
    let content = std::fs::read_to_string(&path).ok()?;
    let authored = authored_plan_running(&content, &specs);
    if authored.is_none() {
        tracing::warn!(
            tasks_toml = %path.display(),
            "tasks.toml no longer matches the tasks this run converted; \
             its checkpoint keeps the legacy Graph fingerprint"
        );
    }
    authored
}

/// The authored plan in `content`, when its tasks are exactly those `specs` run.
///
/// A run's tasks carry the verify steps [`task_accept`] generated for their `[task.accept]` tests
/// in front of their own; the file does not. Those steps are set aside for the comparison, and
/// the sha256 each one pinned is recorded on its `[task.accept]` entry. The identity then changes
/// when a test is re-pinned with other content, but not with the store's place on disk.
pub(super) fn authored_plan_running(
    content: &str,
    specs: &[TaskExecutionSpec],
) -> Option<AuthoredPlan> {
    let mut authored = AuthoredPlan::from_tasks_toml(content).ok()?;
    let loaded = TasksFile::parse_str(content)
        .ok()?
        .tasks
        .iter()
        .map(|task| Some((task.id.clone(), serde_json::to_value(task).ok()?)))
        .collect::<Option<BTreeMap<_, _>>>()?;
    let mut pinned = BTreeMap::new();
    let running = specs
        .iter()
        .map(|spec| {
            let mut task: serde_json::Value = serde_json::from_str(&spec.task_def_json).ok()?;
            let id = task.get("id")?.as_str()?.to_string();
            let hashes = set_aside_pinned_steps(&mut task)?;
            if !hashes.is_empty() {
                pinned.insert(id.clone(), hashes);
            }
            Some((id, task))
        })
        .collect::<Option<BTreeMap<_, _>>>()?;
    if running != loaded || !authored.tasks.keys().eq(loaded.keys()) {
        return None;
    }
    for (id, hashes) in &pinned {
        record_pinned_hashes(authored.tasks.get_mut(id)?, hashes)?;
    }
    Some(authored)
}

/// Remove the generated acceptance steps from a converted task's `verify`, and return the sha256
/// each one pinned, in order. `None` when a step's hash cannot be read.
pub(super) fn set_aside_pinned_steps(task: &mut serde_json::Value) -> Option<Vec<String>> {
    let Some(steps) = task
        .get_mut("verify")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return Some(Vec::new());
    };
    let mut hashes = Vec::new();
    let mut readable = true;
    steps.retain(|step| {
        let command = step
            .get("command")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        if !task_accept::is_pinned_command(command) {
            return true;
        }
        match task_accept::pinned_sha256(command) {
            Some(hash) => hashes.push(hash.to_string()),
            None => readable = false,
        }
        false
    });
    readable.then_some(hashes)
}

/// Record `hashes` on an authored task's `[task.accept]` entries, one per entry in order. The
/// entries deny unknown fields, so no authored entry has a `sha256` of its own.
pub(super) fn record_pinned_hashes(task: &mut serde_json::Value, hashes: &[String]) -> Option<()> {
    let entries = task.pointer_mut("/accept/files")?.as_array_mut()?;
    if entries.len() != hashes.len() {
        return None;
    }
    for (entry, hash) in entries.iter_mut().zip(hashes) {
        entry.as_object_mut()?.insert(
            "sha256".to_string(),
            serde_json::Value::String(hash.clone()),
        );
    }
    Some(())
}

/// Prepare a fresh or resumed checkpoint for one converted plan graph.
///
/// `requested_path` behaves as a checkpoint directory unless it has a `.json`
/// extension.  A file path is only unambiguous for a single-plan invocation.
/// `None` is the canonical Graph checkpoint root, `.roko/state/graph/`.
pub fn prepare_graph_checkpoint(
    workdir: &Path,
    requested_path: Option<&Path>,
    plan_id: &str,
    plan_count: usize,
    graph: &Graph,
    fresh: bool,
    force_resume: bool,
) -> Result<PreparedGraphCheckpoint> {
    prepare_graph_checkpoint_for_run(
        workdir,
        requested_path,
        plan_id,
        plan_count,
        graph,
        fresh,
        force_resume,
        None,
    )
}

/// [`prepare_graph_checkpoint`] for a caller whose run already has an id: a
/// fresh checkpoint is named `run_id` instead of a minted
/// `graph-<plan>-<uuid>`, so the run keeps one id and one directory under
/// `.roko/runs` (`roko run` passes its own, bug-ccc7c4). A resumed
/// checkpoint keeps the run it recorded.
pub fn prepare_graph_checkpoint_for_run(
    workdir: &Path,
    requested_path: Option<&Path>,
    plan_id: &str,
    plan_count: usize,
    graph: &Graph,
    fresh: bool,
    force_resume: bool,
    run_id: Option<&str>,
) -> Result<PreparedGraphCheckpoint> {
    let paths = resolve_checkpoint_paths(workdir, requested_path, plan_id, plan_count)?;
    // A set-aside or put-back that a crash left part way ends first, so the
    // checkpoint's files are where its record says they go.
    finish_pending_move(&paths)?;
    let identity = GraphIdentity::of(workdir, graph)?;

    // What the run sets aside to start over, read before its files move, so
    // the run can say whose progress it was (bug-cbdb6b).
    let mut set_aside = None;
    if fresh {
        let preview = preview_graph_checkpoint(
            workdir,
            requested_path,
            plan_id,
            plan_count,
            graph,
            false,
            true,
        );
        set_aside = set_aside_checkpoint(&paths, preview.ok().as_ref())?;
    }

    if !fresh && paths.manifest.exists() {
        let mut manifest = read_manifest(&paths.manifest)?;
        match checkpoint_match(&manifest, plan_id, &identity, &paths) {
            Err(reason) => {
                if !force_resume {
                    bail!(
                        "cannot resume Graph checkpoint {}: {reason}; use --fresh to archive it or --force-resume to start a new run",
                        paths.manifest.display()
                    );
                }
                set_aside = set_aside_checkpoint(&paths, None)?;
            }
            Ok(matched) => {
                if missing_checkpoint_files(&paths, &manifest) && !force_resume {
                    bail!(
                        "Graph checkpoint {} references missing Activity log or cost ledger ({}, {}); use --fresh or --force-resume",
                        paths.manifest.display(),
                        paths.activities.display(),
                        paths.costs.display(),
                    );
                }
                if missing_checkpoint_files(&paths, &manifest) {
                    let set_aside = set_aside_checkpoint(&paths, None)?;
                    return create_fresh_checkpoint(paths, plan_id, identity.current, run_id)
                        .map(|prepared| prepared.setting_aside(set_aside));
                }
                let cost_ledger =
                    match GraphCostLedgerCheckpoint::load(&paths, &manifest, &identity) {
                        Ok(cost_ledger) => cost_ledger,
                        Err(_) if force_resume => {
                            let set_aside = set_aside_checkpoint(&paths, None)?;
                            return create_fresh_checkpoint(
                                paths,
                                plan_id,
                                identity.current,
                                run_id,
                            )
                            .map(|prepared| prepared.setting_aside(set_aside));
                        }
                        Err(error) => return Err(error),
                    };
                // Everything a resume takes from the checkpoint is read and
                // checked before any of its files changes.
                let selected = select_generation(&paths, &manifest, &cost_ledger, graph)?;
                if matched == FingerprintMatch::Legacy {
                    tracing::info!(
                        plan_id,
                        manifest = %paths.manifest.display(),
                        "resuming a Graph checkpoint recorded with the legacy graph fingerprint; \
                         recording the authored plan fingerprint"
                    );
                    manifest.graph_fingerprint.clone_from(&identity.current);
                } else {
                    tracing::debug!(
                        plan_id,
                        fingerprint_match = matched.as_str(),
                        "resuming Graph checkpoint"
                    );
                }
                return resume_checkpoint(workdir, paths, manifest, cost_ledger, selected);
            }
        }
    } else if !fresh && (paths.activities.exists() || paths.costs.exists()) {
        if !force_resume {
            bail!(
                "found Graph Activity log or cost ledger without its manifest ({}, {}); use --fresh or --force-resume",
                paths.activities.display(),
                paths.costs.display(),
            );
        }
        set_aside = set_aside_checkpoint(&paths, None)?;
    }

    create_fresh_checkpoint(paths, plan_id, identity.current, run_id)
        .map(|prepared| prepared.setting_aside(set_aside))
}

/// Whether a resume of `manifest`'s checkpoint is missing a file it needs:
/// its Activity log, or the cost ledger of a checkpoint from before
/// generations, which holds its cost. From v4 on the committed generation
/// holds the cost (a v4 ledger only adds the raised ceiling).
pub(super) fn missing_checkpoint_files(
    paths: &GraphCheckpointPaths,
    manifest: &GraphCheckpointManifest,
) -> bool {
    !paths.activities.is_file() || (manifest.committed.is_none() && !paths.costs.is_file())
}

/// Select the generation `manifest` names for a resume of `graph`, with
/// `ledger`, the cost [`GraphCostLedgerCheckpoint::load`] took, as the cost it
/// starts from: the resume's first generation commits it, so the raised
/// ceiling an older checkpoint kept in its ledger is in the manifest from
/// then on. Fails closed when the Activity log lost or changed committed
/// bytes, or a committed line is not a record of the run.
pub(super) fn select_generation(
    paths: &GraphCheckpointPaths,
    manifest: &GraphCheckpointManifest,
    ledger: &GraphCostLedgerCheckpoint,
    graph: &Graph,
) -> Result<SelectedGeneration> {
    let log = std::fs::read(&paths.activities).with_context(|| {
        format!(
            "read Graph Activity checkpoint {}",
            paths.activities.display()
        )
    })?;
    let mut committed = manifest
        .committed
        .clone()
        .unwrap_or_else(|| CommittedGeneration {
            activity_bytes: complete_records_len(&log),
            ..CommittedGeneration::default()
        });
    committed.spent_micro_usd = ledger.spent_micro_usd;
    committed.reserved_micro_usd = ledger.reserved_micro_usd;
    committed.raised_ceiling_micro_usd = ledger.raised_ceiling_micro_usd;
    committed.holds.clone_from(&ledger.holds);
    let prefix = usize::try_from(committed.activity_bytes)
        .ok()
        .and_then(|len| log.get(..len))
        .with_context(|| {
            format!(
                "Graph Activity checkpoint {} holds {} bytes, fewer than the {} its generation {} committed",
                paths.activities.display(),
                log.len(),
                committed.activity_bytes,
                manifest.generation
            )
        })?;
    let mut activity_hash = blake3::Hasher::new();
    activity_hash.update(prefix);
    let digest = activity_hash.finalize().to_hex().to_string();
    if manifest.committed.is_some() && digest != committed.activity_blake3 {
        bail!(
            "the committed records of Graph Activity checkpoint {} changed after generation {} committed them; use --fresh to archive it",
            paths.activities.display(),
            manifest.generation
        );
    }
    committed.activity_blake3 = digest;
    let load = || {
        format!(
            "load Graph Activity checkpoint {}",
            paths.activities.display()
        )
    };
    let records = activity_records(prefix, &manifest.plan_id, &manifest.run_id)
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(load)?;
    let (refused, invalidated) =
        invalidate_unverified_activities(&records, graph, &committed.refused_records);
    committed.refused_records = refused;
    let replayer =
        ActivityReplayer::from_records(records, &committed.refused_records).with_context(load)?;
    Ok(SelectedGeneration {
        committed,
        replayer,
        invalidated,
        activity_hash,
    })
}

/// Reopen a validated checkpoint for another run of the same plan graph, at
/// the generation `selected` names (gap-dc1d16).
pub(super) fn resume_checkpoint(
    workdir: &Path,
    paths: GraphCheckpointPaths,
    manifest: GraphCheckpointManifest,
    mut cost_ledger: GraphCostLedgerCheckpoint,
    selected: SelectedGeneration,
) -> Result<PreparedGraphCheckpoint> {
    let SelectedGeneration {
        mut committed,
        replayer,
        invalidated,
        activity_hash,
    } = selected;
    // Bytes past the committed prefix were never committed, such as a record
    // a crash tore or one whose commit did not land: set them aside rather
    // than fail on them or replay them, so the log ends in its last committed
    // record and those nodes run again.
    let uncommitted = set_aside_activities_after(&paths.activities, committed.activity_bytes)
        .with_context(|| {
            format!(
                "set aside the uncommitted end of {}",
                paths.activities.display()
            )
        })?;
    if let Some(aside) = uncommitted {
        tracing::warn!(
            activities = %paths.activities.display(),
            set_aside = %aside.display(),
            generation = manifest.generation,
            "resume: the Activity log holds records the checkpoint never committed; \
             set them aside, and their nodes run again"
        );
    }
    // The attempts a stopped process left in flight hold part of the budget
    // still: settle what they spent before anything runs (bug-b7f6a8). This
    // process holds the runner lock, so that process is gone.
    let settled_holds = cost_ledger.settle_dead_holds();
    if let Some(settled) = &settled_holds {
        committed.spent_micro_usd = cost_ledger.spent_micro_usd;
        committed.reserved_micro_usd = 0;
        committed.holds.clear();
        if settled.spend_unknown {
            tracing::warn!(
                released_micro_usd = settled.released_micro_usd,
                "resume: roko stopped while a task was in flight, and the checkpoint did not \
                 record what the task had spent; released its reservation, and its spend stays \
                 unknown"
            );
        } else {
            tracing::warn!(
                attempts = settled.holds.len(),
                charged_micro_usd = settled.charged_micro_usd,
                released_micro_usd = settled.released_micro_usd,
                spent_micro_usd = committed.spent_micro_usd,
                "resume: roko stopped while tasks were in flight; their spend counts against the \
                 plan's ceiling, the calls cut off at an estimate"
            );
        }
    }
    for activity in &invalidated {
        tracing::warn!(
            node_id = %activity.node_id,
            tick = activity.tick,
            reason = %activity.reason,
            "resume: recorded task output is not verified; the node will re-run"
        );
    }
    let commits = CheckpointCommits::open(
        paths.manifest.clone(),
        manifest.clone(),
        committed,
        activity_hash,
    );
    cost_ledger.commits = Some(Arc::clone(&commits));
    let recorder = ActivityRecorder::create(&manifest.run_id, &paths.activities)
        .with_context(|| {
            format!(
                "open Graph Activity checkpoint {}",
                paths.activities.display()
            )
        })?
        .with_commit_hook(commit_hook(&commits));
    let replayed_entries = replayer.entry_count();
    let mut prepared = PreparedGraphCheckpoint {
        paths,
        manifest,
        commits,
        recorder: Some(recorder),
        replayer: Some(replayer),
        replayed_entries,
        cost_ledger: Some(cost_ledger),
        invalidated_on_resume: invalidated,
        safety_provenance: None,
        set_aside: None,
        settled_holds,
        abandoned_cost_lines: Vec::new(),
    };
    prepared.manifest.status = GraphCheckpointStatus::Running;
    prepared.refresh_gate_verdicts()?;
    prepared.record_interrupted_attempts(workdir)?;
    prepared.commit_manifest()?;
    prepared.append_abandoned_cost_lines(workdir);
    Ok(prepared)
}

pub(super) fn create_fresh_checkpoint(
    paths: GraphCheckpointPaths,
    plan_id: &str,
    fingerprint: String,
    run_id: Option<&str>,
) -> Result<PreparedGraphCheckpoint> {
    let parent = paths
        .manifest
        .parent()
        .context("Graph checkpoint manifest has no parent directory")?;
    std::fs::create_dir_all(parent)
        .with_context(|| format!("create Graph checkpoint directory {}", parent.display()))?;
    // Every way here sets an earlier checkpoint's files aside first. A log
    // still in place holds records that may be some run's progress: refuse
    // to truncate it rather than lose them.
    if std::fs::metadata(&paths.activities).is_ok_and(|log| log.len() > 0) {
        bail!(
            "Graph Activity log {} holds records that were not set aside; move it away to start \
             the plan over",
            paths.activities.display()
        );
    }
    let run_id = run_id.map_or_else(
        || format!("graph-{plan_id}-{}", uuid::Uuid::new_v4()),
        str::to_string,
    );
    let activity_log = paths
        .activities
        .file_name()
        .and_then(|name| name.to_str())
        .context("Graph Activity checkpoint filename is not valid UTF-8")?
        .to_string();
    let manifest = GraphCheckpointManifest {
        schema_version: CHECKPOINT_SCHEMA_VERSION,
        plan_id: plan_id.to_string(),
        graph_fingerprint: fingerprint,
        run_id: run_id.clone(),
        activity_log,
        cost_ledger: String::new(),
        status: GraphCheckpointStatus::Running,
        updated_at_ms: unix_ms(),
        generation: 0,
        committed: None,
        extensions: BTreeMap::new(),
        receipts: BTreeMap::new(),
    };
    let committed = CommittedGeneration {
        activity_blake3: blake3::hash(b"").to_hex().to_string(),
        ..CommittedGeneration::default()
    };
    let commits = CheckpointCommits::open(
        paths.manifest.clone(),
        manifest.clone(),
        committed,
        blake3::Hasher::new(),
    );
    let recorder = ActivityRecorder::create_fresh(&run_id, &paths.activities)
        .with_context(|| format!("create Graph Activity log {}", paths.activities.display()))?
        .with_commit_hook(commit_hook(&commits));
    let cost_ledger = GraphCostLedgerCheckpoint {
        spent_micro_usd: 0,
        reserved_micro_usd: 0,
        raised_ceiling_micro_usd: None,
        holds: Vec::new(),
        commits: Some(Arc::clone(&commits)),
    };
    let mut prepared = PreparedGraphCheckpoint {
        paths,
        manifest,
        commits,
        recorder: Some(recorder),
        replayer: None,
        replayed_entries: 0,
        cost_ledger: Some(cost_ledger),
        invalidated_on_resume: Vec::new(),
        safety_provenance: None,
        set_aside: None,
        settled_holds: None,
        abandoned_cost_lines: Vec::new(),
    };
    prepared.commit_manifest()?;
    Ok(prepared)
}

pub(super) fn resolve_checkpoint_paths(
    workdir: &Path,
    requested_path: Option<&Path>,
    plan_id: &str,
    plan_count: usize,
) -> Result<GraphCheckpointPaths> {
    let canonical_graph_root = view::canonical_root(workdir);
    let requested = requested_path.map(|path| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            workdir.join(path)
        }
    });
    let base = requested.unwrap_or(canonical_graph_root);

    let is_manifest = base
        .extension()
        .is_some_and(|extension| extension == "json")
        && !base.is_dir();
    if is_manifest {
        if plan_count != 1 {
            bail!(
                "a Graph checkpoint file can only resume one plan; pass a directory when running {plan_count} plans"
            );
        }
        let stem = base
            .file_stem()
            .and_then(|stem| stem.to_str())
            .context("Graph checkpoint filename is not valid UTF-8")?;
        let activities = base.with_file_name(format!("{stem}.activities.jsonl"));
        let costs = base.with_file_name(format!("{stem}.costs.json"));
        return Ok(GraphCheckpointPaths {
            manifest: base,
            activities,
            costs,
        });
    }

    Ok(GraphCheckpointPaths::in_dir(
        &base.join(roko_core::layout::graph_plan_component(plan_id)),
    ))
}

/// Read a checkpoint manifest, migrating a v2 manifest to v3 in memory.
///
/// A manifest from before generations commits none, whatever generation
/// fields its file holds: a resume stamps it as generation 0 from the files.
/// A v4 or v5 manifest that names no committed generation fails closed.
pub(super) fn read_manifest(path: &Path) -> Result<GraphCheckpointManifest> {
    let bytes =
        std::fs::read(path).with_context(|| format!("read Graph checkpoint {}", path.display()))?;
    let mut manifest: GraphCheckpointManifest = serde_json::from_slice(&bytes)
        .with_context(|| format!("parse Graph checkpoint {}", path.display()))?;
    // In-memory v2 -> v3 migration: add empty extensions/receipts, bump
    // version. The upgraded manifest is written on the next atomic commit.
    if manifest.schema_version == 2 {
        migrate_v2_to_v3(&mut manifest);
    }
    match manifest.schema_version {
        PRE_GENERATION_SCHEMA_VERSION => {
            manifest.generation = 0;
            manifest.committed = None;
        }
        version @ (LEDGER_SCHEMA_VERSION | CHECKPOINT_SCHEMA_VERSION)
            if manifest.committed.is_none() =>
        {
            bail!(
                "Graph checkpoint {} has schema version {version} but names no committed generation",
                path.display()
            )
        }
        _ => {}
    }
    Ok(manifest)
}

/// Which of the graph's fingerprints `manifest` recorded, or why it cannot
/// resume this plan.
pub(super) fn checkpoint_match(
    manifest: &GraphCheckpointManifest,
    plan_id: &str,
    graph: &GraphIdentity,
    paths: &GraphCheckpointPaths,
) -> Result<FingerprintMatch, String> {
    // Accept v2 and v3, which resume as generation 0, v4 and v5.
    if manifest.schema_version < MIN_SUPPORTED_SCHEMA_VERSION
        || manifest.schema_version > CHECKPOINT_SCHEMA_VERSION
    {
        return Err(format!(
            "schema version {} is unsupported (expected {MIN_SUPPORTED_SCHEMA_VERSION}..={CHECKPOINT_SCHEMA_VERSION})",
            manifest.schema_version
        ));
    }
    if manifest.plan_id != plan_id {
        return Err(format!(
            "manifest is for plan '{}' rather than '{plan_id}'",
            manifest.plan_id
        ));
    }
    let matched = graph.matching(&manifest.graph_fingerprint);
    if matched == FingerprintMatch::Mismatch {
        return Err("the converted plan graph has changed".to_string());
    }
    if paths.activities.file_name().and_then(|name| name.to_str())
        != Some(manifest.activity_log.as_str())
    {
        return Err("manifest references a different Activity log".to_string());
    }
    // A checkpoint from before v5 names its cost ledger; a v5 one has none.
    if !manifest.cost_ledger.is_empty()
        && paths.costs.file_name().and_then(|name| name.to_str())
            != Some(manifest.cost_ledger.as_str())
    {
        return Err("manifest references a different cost ledger".to_string());
    }
    Ok(matched)
}

/// Migrate a v2 manifest to v3 in-memory by adding empty extension and receipt
/// maps while preserving all existing fields including the cost ledger.
pub(super) fn migrate_v2_to_v3(manifest: &mut GraphCheckpointManifest) {
    debug_assert_eq!(manifest.schema_version, 2);
    manifest.schema_version = PRE_GENERATION_SCHEMA_VERSION;
    // extensions and receipts default to empty BTreeMap via serde(default),
    // so a v2 deserialized manifest already has them empty. We just bump the
    // version to signal the next atomic write should use v3 format.
}

impl ResumePreview {
    /// Lines describing the preview for `plan run --dry-run`.
    #[must_use]
    pub fn describe(&self, workdir: &Path) -> Vec<String> {
        let manifest = self
            .manifest
            .strip_prefix(workdir)
            .unwrap_or(&self.manifest)
            .display();
        let facts: Vec<String> = self
            .fingerprint_match
            .map(|matched| format!("fingerprint match: {}", matched.as_str()))
            .into_iter()
            .chain(
                self.status
                    .map(|status| format!("status: {}", status.as_str())),
            )
            .collect();
        let facts = if facts.is_empty() {
            String::new()
        } else {
            format!(" ({})", facts.join(", "))
        };
        let reason = self
            .reason
            .as_deref()
            .map(|reason| format!(": {reason}"))
            .unwrap_or_default();
        let mut lines = vec![match self.action {
            ResumeAction::Start => "checkpoint: none, every task runs".to_string(),
            ResumeAction::Resume => format!("checkpoint: resumable{facts} {manifest}{reason}"),
            ResumeAction::Archive => {
                format!("checkpoint: archived{facts}, every task runs{reason}")
            }
            ResumeAction::Refuse => {
                format!("checkpoint: not resumable{facts}, the run stops{reason}")
            }
        }];
        if self.action == ResumeAction::Resume {
            let list = |tasks: &[String]| {
                if tasks.is_empty() {
                    "-".to_string()
                } else {
                    tasks.join(", ")
                }
            };
            lines.push(format!("  restored: {}", list(&self.restored_tasks)));
            lines.push(format!("  run:      {}", list(&self.tasks_to_run)));
        }
        lines
    }

    /// The checkpoint cannot resume: `--force-resume` archives it, otherwise
    /// the run stops.
    pub(super) fn unusable(mut self, force_resume: bool, reason: impl std::fmt::Display) -> Self {
        self.cause = Some(reason.to_string());
        (self.action, self.reason) = if force_resume {
            (
                ResumeAction::Archive,
                Some(format!("--force-resume archives it, {reason}")),
            )
        } else {
            (
                ResumeAction::Refuse,
                Some(format!("{reason}; use --fresh or --force-resume")),
            )
        };
        self
    }

    /// The run stops even with `--force-resume`.
    pub(super) fn refused(mut self, reason: impl std::fmt::Display) -> Self {
        self.cause = Some(reason.to_string());
        self.action = ResumeAction::Refuse;
        self.reason = Some(format!("{reason}; use --fresh"));
        self
    }

    /// This preview, with the tasks the committed records of `manifest`'s
    /// checkpoint at `paths` hold outputs for, read without matching them to
    /// the plan's graph: what a run that starts over runs again
    /// (bug-b7f6a8).
    pub(super) fn recording(
        mut self,
        paths: &GraphCheckpointPaths,
        manifest: &GraphCheckpointManifest,
    ) -> Self {
        if let Some(replayer) = committed_replayer(paths, manifest) {
            self.recorded_tasks = self
                .tasks_to_run
                .iter()
                .filter(|task| replayer.lookup(task, 0).is_some())
                .cloned()
                .collect();
        }
        self
    }
}

/// The records `manifest`'s generation committed to the Activity log at
/// `paths`, less the ones it refused, without checking them against a graph;
/// `None` when they cannot be read.
pub(super) fn committed_replayer(
    paths: &GraphCheckpointPaths,
    manifest: &GraphCheckpointManifest,
) -> Option<ActivityReplayer> {
    let log = std::fs::read(&paths.activities).ok()?;
    let committed = manifest.committed.as_ref();
    let len = committed.map_or_else(
        || complete_records_len(&log),
        |committed| committed.activity_bytes,
    );
    let prefix = log.get(..usize::try_from(len).ok()?)?;
    let records = activity_records(prefix, &manifest.plan_id, &manifest.run_id)
        .collect::<std::io::Result<Vec<_>>>()
        .ok()?;
    let refused = committed
        .map(|committed| committed.refused_records.clone())
        .unwrap_or_default();
    ActivityReplayer::from_records(records, &refused).ok()
}

/// Report what `plan run` would do with `plan`'s Graph checkpoint, without
/// changing any file.
///
/// # Errors
///
/// Returns an error when the plan cannot be converted to a Graph or its
/// checkpoint location cannot be resolved.
pub fn preview_plan_resume(
    workdir: &Path,
    plan: &Plan,
    plan_count: usize,
    options: &ResumeOptions<'_>,
) -> Result<ResumePreview> {
    if options.rich_topology {
        bail!("the checkpoint preview does not support --rich-topology");
    }
    // A run's retry budgets come from its dispatcher's gate thresholds. They
    // live in the node configs, which the plan fingerprint leaves out.
    let tasks = plan_task_infos(plan, |t| options.max_retries.unwrap_or(t.max_retries));
    let graph = convert_plan(plan, &tasks)?;
    let mut preview = preview_graph_checkpoint(
        workdir,
        options.resume_plan,
        &plan.id,
        plan_count,
        &graph,
        options.fresh,
        options.force_resume,
    )?;
    let position: BTreeMap<&str, usize> = plan
        .tasks
        .tasks
        .iter()
        .enumerate()
        .map(|(index, task)| (task.id.as_str(), index))
        .collect();
    for tasks in [
        &mut preview.restored_tasks,
        &mut preview.tasks_to_run,
        &mut preview.recorded_tasks,
    ] {
        tasks.sort_by_key(|task| position.get(task.as_str()).copied());
    }
    Ok(preview)
}

/// Read-only counterpart of [`prepare_graph_checkpoint`]: what it would do
/// with `plan_id`'s checkpoint for `graph`.
pub(super) fn preview_graph_checkpoint(
    workdir: &Path,
    requested_path: Option<&Path>,
    plan_id: &str,
    plan_count: usize,
    graph: &Graph,
    fresh: bool,
    force_resume: bool,
) -> Result<ResumePreview> {
    let paths = resolve_checkpoint_paths(workdir, requested_path, plan_id, plan_count)?;
    let identity = GraphIdentity::of(workdir, graph)?;
    let mut task_nodes: Vec<String> = graph
        .inner
        .node_weights()
        .filter(|node| node.cell_type == TASK_EXECUTOR_CELL_TYPE)
        .map(|node| node.id.clone())
        .collect();
    task_nodes.sort();
    let mut preview = ResumePreview {
        manifest: paths.manifest.clone(),
        run_id: None,
        status: None,
        fingerprint_match: None,
        action: ResumeAction::Start,
        reason: None,
        restored_tasks: Vec::new(),
        tasks_to_run: task_nodes.clone(),
        cause: None,
        recorded_tasks: Vec::new(),
        spent_micro_usd: None,
    };

    let manifest = if paths.manifest.exists() {
        match read_manifest(&paths.manifest) {
            Ok(manifest) => {
                preview.run_id = Some(manifest.run_id.clone());
                preview.status = Some(manifest.status);
                preview.fingerprint_match = Some(identity.matching(&manifest.graph_fingerprint));
                Some(manifest)
            }
            Err(error) if !fresh => return Ok(preview.refused(format!("{error:#}"))),
            Err(_) => None,
        }
    } else {
        None
    };
    if fresh {
        if paths.manifest.exists() || paths.activities.exists() || paths.costs.exists() {
            preview.action = ResumeAction::Archive;
            preview.reason = Some("--fresh archives it".to_string());
        }
        return Ok(preview);
    }
    let Some(manifest) = manifest else {
        if paths.activities.exists() || paths.costs.exists() {
            return Ok(preview.unusable(
                force_resume,
                "found an Activity log or cost ledger without its manifest",
            ));
        }
        return Ok(preview);
    };
    let matched = match checkpoint_match(&manifest, plan_id, &identity, &paths) {
        Ok(matched) => matched,
        Err(reason) => {
            return Ok(preview
                .unusable(force_resume, reason)
                .recording(&paths, &manifest));
        }
    };
    if missing_checkpoint_files(&paths, &manifest) {
        return Ok(preview
            .unusable(
                force_resume,
                "the manifest references a missing Activity log or cost ledger",
            )
            .recording(&paths, &manifest));
    }
    let ledger = match GraphCostLedgerCheckpoint::load(&paths, &manifest, &identity) {
        Ok(ledger) => ledger,
        Err(error) => {
            return Ok(preview
                .unusable(force_resume, format!("{error:#}"))
                .recording(&paths, &manifest));
        }
    };
    preview.spent_micro_usd = Some(ledger.settled_spend_micro_usd());
    // A resume selects the generation the manifest names, so only its
    // committed records count here, less the ones the resume refuses. Records
    // it cannot select are not trusted to name passed tasks either.
    let selected = match select_generation(&paths, &manifest, &ledger, graph) {
        Ok(selected) => selected,
        Err(error) => return Ok(preview.refused(format!("{error:#}"))),
    };
    let (restored, to_run): (Vec<String>, Vec<String>) = task_nodes
        .into_iter()
        .partition(|node| selected.replayer.lookup(node, 0).is_some());
    preview.action = ResumeAction::Resume;
    preview.recorded_tasks.clone_from(&restored);
    preview.restored_tasks = restored;
    preview.tasks_to_run = to_run;
    if matched == FingerprintMatch::Legacy {
        preview.reason =
            Some("resuming rewrites it with the authored plan fingerprint".to_string());
    }
    Ok(preview)
}

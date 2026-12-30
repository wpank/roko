//! Reading a plan's canonical Graph checkpoint: where it lives, and what its
//! manifest says, for the views that report a plan's last run (`roko plan
//! status`, `roko diagnose`, `roko status`, serve, the plan-set scheduler).
//!
//! A checkpoint lives in `.roko/state/graph/<plan>/` ([`canonical_plan_dir`]),
//! its files named by [`GraphCheckpointPaths::in_dir`], the one place that
//! spells them. [`CheckpointView::load`] reads the manifest once, leniently: a
//! reader takes only the fields it needs, and a manifest an older or a newer
//! roko wrote, or a partial one, still reads for the fields it has, as the
//! readers always have. Unlike a resume ([`super::prepare_graph_checkpoint`]),
//! a view never migrates, validates or changes the file. The free readers
//! (`canonical_checkpoint_status`, `recorded_batch_delivery`, ...) are thin
//! wrappers for callers that want one fact; a caller that wants several loads
//! one view and asks it, so it reads one generation of the manifest.

use super::*;

/// The directory of plan `plan_id`'s canonical checkpoint under `workdir`:
/// `.roko/state/graph/<plan>/` ([`RokoLayout::graph_plan_dir`]), the plan id
/// made safe for a path.
#[must_use]
pub fn canonical_plan_dir(workdir: &Path, plan_id: &str) -> PathBuf {
    RokoLayout::for_project(workdir).graph_plan_dir(plan_id)
}

/// Where every plan's canonical checkpoint lives: `.roko/state/graph/`
/// ([`RokoLayout::graph_root`]).
pub(super) fn canonical_root(workdir: &Path) -> PathBuf {
    RokoLayout::for_project(workdir).graph_root()
}

impl GraphCheckpointPaths {
    /// The files of the checkpoint kept in directory `dir`: `checkpoint.json`,
    /// `activities.jsonl`, and the `costs.json` of checkpoints before schema
    /// v5.
    #[must_use]
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            manifest: dir.join(roko_core::layout::GRAPH_CHECKPOINT_FILE),
            activities: dir.join(roko_core::layout::GRAPH_ACTIVITIES_FILE),
            costs: dir.join("costs.json"),
        }
    }

    /// The files of plan `plan_id`'s canonical checkpoint under `workdir`.
    #[must_use]
    pub fn for_plan(workdir: &Path, plan_id: &str) -> Self {
        Self::in_dir(&canonical_plan_dir(workdir, plan_id))
    }
}

/// A checkpoint manifest as last written, read once and leniently (see the
/// module docs).
#[derive(Debug, Clone)]
pub struct CheckpointView {
    manifest: serde_json::Value,
}

impl CheckpointView {
    /// Plan `plan_id`'s canonical checkpoint under `workdir`; `None` when it
    /// has none, or its manifest is not JSON.
    #[must_use]
    pub fn load(workdir: &Path, plan_id: &str) -> Option<Self> {
        Self::load_file(&GraphCheckpointPaths::for_plan(workdir, plan_id).manifest)
    }

    /// The checkpoint manifest at `path`; `None` when it cannot be read or
    /// is not JSON.
    #[must_use]
    pub fn load_file(path: &Path) -> Option<Self> {
        let manifest = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        Some(Self { manifest })
    }

    /// The status the manifest records; `None` when it records none it
    /// knows.
    #[must_use]
    pub fn status(&self) -> Option<GraphCheckpointStatus> {
        serde_json::from_value(self.manifest.get("status")?.clone()).ok()
    }

    /// The status as it stands now: a `running` checkpoint whose run has
    /// stopped, because its process died, reads
    /// [`GraphCheckpointStatus::Interrupted`], as `roko serve` and `roko plan
    /// list` say it (bug-693bb3, bug-df0e79).
    #[must_use]
    pub fn status_now(&self, workdir: &Path) -> Option<GraphCheckpointStatus> {
        Some(match self.status()? {
            GraphCheckpointStatus::Running
                if running_checkpoint_has_stopped(workdir, self.run_id().unwrap_or_default()) =>
            {
                GraphCheckpointStatus::Interrupted
            }
            status => status,
        })
    }

    /// The run the manifest records.
    #[must_use]
    pub fn run_id(&self) -> Option<&str> {
        self.manifest["run_id"].as_str()
    }

    /// The plan the manifest records.
    #[must_use]
    pub fn plan_id(&self) -> Option<&str> {
        self.manifest["plan_id"].as_str()
    }

    /// When the manifest was last written, as Unix milliseconds.
    #[must_use]
    pub fn updated_at_ms(&self) -> Option<i64> {
        self.manifest["updated_at_ms"].as_i64()
    }

    /// The extensions the manifest records; `None` when they do not read as
    /// extensions.
    #[must_use]
    pub fn extensions(&self) -> Option<BTreeMap<String, CheckpointExtension>> {
        match self.manifest.get("extensions") {
            None | Some(serde_json::Value::Null) => Some(BTreeMap::new()),
            Some(extensions) => serde_json::from_value(extensions.clone()).ok(),
        }
    }

    /// The value of extension `key`, as `T`; `None` when it is absent, or
    /// the extensions or the value do not read.
    #[must_use]
    pub fn extension<T: serde::de::DeserializeOwned>(&self, key: &str) -> Option<T> {
        extension_value(&self.extensions()?, key)
    }

    /// The raw value of extension `key`, `Null` when it is absent.
    fn raw_extension(&self, key: &str) -> &serde_json::Value {
        &self.manifest["extensions"][key]["value"]
    }

    /// Task outcomes the last run recorded.
    #[must_use]
    pub fn task_outcomes(&self) -> Option<TaskOutcomeSummary> {
        self.extension(TASK_OUTCOME_EXTENSION)
    }

    /// What stopped the last run, as [`STOP_EXTENSION`] holds it.
    #[must_use]
    pub fn stop_cause(&self) -> Option<String> {
        self.raw_extension(STOP_EXTENSION)["by"]
            .as_str()
            .map(ToOwned::to_owned)
    }

    /// The batch the checkpoint recorded under [`BATCH_EXTENSION`]: its run,
    /// when the record names it, and its branch.
    #[must_use]
    pub fn batch_run(&self) -> Option<(Option<String>, String)> {
        let record = self.raw_extension(BATCH_EXTENSION);
        let branch = record["branch"].as_str()?.to_string();
        Some((record["run_id"].as_str().map(ToOwned::to_owned), branch))
    }

    /// Where the plan's work went, when it was delivered into its run's batch
    /// branch (see [`recorded_batch_delivery`]).
    #[must_use]
    pub fn batch_delivery(&self) -> Option<RecordedBatchDelivery> {
        let batch = self.raw_extension(BATCH_EXTENSION);
        if batch["state"].as_str() != Some("delivered") {
            return None;
        }
        let receipt = &self.raw_extension(DELIVERY_EXTENSION)["receipt"];
        let checks = &receipt["extensions"][DELIVERY_CHECKS_EXTENSION];
        Some(RecordedBatchDelivery {
            branch: batch["branch"].as_str()?.to_string(),
            merge_commit: batch["merge_commit"].as_str()?.to_string(),
            checks: serde_json::from_value(checks.clone()).unwrap_or_default(),
            check_log: receipt["regression_evidence_ref"]
                .as_str()
                .map(str::to_string),
            build_trees: serde_json::from_value(
                receipt["extensions"][DELIVERY_BUILD_TREES_EXTENSION].clone(),
            )
            .ok(),
            partial: batch["partial"].as_bool().unwrap_or(false),
        })
    }

    /// Why the plan's whole-plan check failed (see
    /// [`recorded_plan_check_failure`]).
    #[must_use]
    pub fn plan_check_failure(&self) -> Option<String> {
        /// The parts of a plan's delivery record ([`BATCH_EXTENSION`]) a
        /// failed check is told from.
        #[derive(Deserialize)]
        struct DeliveryOutcome {
            state: Option<String>,
            branch: Option<String>,
            error: Option<String>,
        }

        let extensions = self.extensions()?;
        let verify: Option<PlanVerifyRecord> = extension_value(&extensions, PLAN_VERIFY_EXTENSION);
        if let Some(failure) = verify.and_then(|record| record.failure) {
            return Some(format!("`{}` failed: {}", failure.command, failure.output));
        }
        let batch: DeliveryOutcome = extension_value(&extensions, BATCH_EXTENSION)?;
        match batch.state.as_deref() {
            Some("delivered") | None => None,
            Some(state) => Some(format!(
                "delivery into {} ended {state}: {}",
                batch.branch.as_deref().unwrap_or("the batch branch"),
                batch.error.as_deref().unwrap_or("no reason recorded")
            )),
        }
    }
}

/// The batch recorded in plan `plan_id`'s checkpoint under
/// [`BATCH_EXTENSION`] (spec-f830c4), if any: its run, when the record names
/// it, and its branch. The branch no longer names the run (gap-b67fdd).
#[must_use]
pub fn recorded_batch_run(workdir: &Path, plan_id: &str) -> Option<(Option<String>, String)> {
    CheckpointView::load(workdir, plan_id)?.batch_run()
}

/// Run `run_id`'s batch branch, as the checkpoint of one of its plans in
/// `workdir` recorded it (gap-b67fdd: the name no longer says the run), or
/// `None` when none names the run.
#[must_use]
pub fn recorded_run_batch_branch(workdir: &Path, run_id: &str) -> Option<String> {
    let entries = std::fs::read_dir(canonical_root(workdir)).ok()?;
    entries.flatten().find_map(|entry| {
        let view =
            CheckpointView::load_file(&GraphCheckpointPaths::in_dir(&entry.path()).manifest)?;
        match view.batch_run()? {
            (Some(batch_run), branch) if batch_run == run_id => Some(branch),
            _ => None,
        }
    })
}

/// A plan's delivery into its run's batch branch, as its checkpoint recorded
/// it (see [`recorded_batch_delivery`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedBatchDelivery {
    /// The run's batch branch: `roko/work/<slug>`, or `roko/batch/<run-id>`
    /// before gap-b67fdd.
    pub branch: String,
    /// The batch commit that delivered the plan's work.
    pub merge_commit: String,
    /// The whole-plan checks its delivery ran (backlog 3111).
    pub checks: Vec<DeliveryCheck>,
    /// The log holding everything those checks wrote, when it was written.
    pub check_log: Option<String>,
    /// What those checks started from, such as a cold check, when the
    /// receipt says (bug-2f70cd).
    pub build_trees: Option<DeliveryBuildTrees>,
    /// Whether it delivered only the verified tasks of a plan that did not
    /// finish (bug-74164c).
    pub partial: bool,
}

/// Where plan `plan_id`'s work went: the batch branch and commit its
/// checkpoint recorded under [`BATCH_EXTENSION`] when the plan was delivered
/// (gap-4ec59f). `None` when it was not.
#[must_use]
pub fn recorded_batch_delivery(workdir: &Path, plan_id: &str) -> Option<RecordedBatchDelivery> {
    CheckpointView::load(workdir, plan_id)?.batch_delivery()
}

/// Where a delivery of plan `plan_id` writes the full output of its
/// whole-plan check: `delivery-check.log` beside the plan's checkpoint
/// (backlog 3111).
#[must_use]
pub fn delivery_check_log(workdir: &Path, plan_id: &str) -> PathBuf {
    canonical_plan_dir(workdir, plan_id).join("delivery-check.log")
}

/// Why plan `plan_id`'s whole-plan check failed, as its checkpoint recorded
/// it: the failed `[meta] verify` step in the shared working tree, or the
/// failed delivery into the run's batch branch, whose regression check runs
/// those steps. `None` when it passed or never ran.
#[must_use]
pub fn recorded_plan_check_failure(workdir: &Path, plan_id: &str) -> Option<String> {
    CheckpointView::load(workdir, plan_id)?.plan_check_failure()
}

/// Last status recorded in `plan_id`'s canonical checkpoint under
/// `.roko/state/graph/`, or `None` when it has no readable checkpoint.
#[must_use]
pub fn canonical_checkpoint_status(workdir: &Path, plan_id: &str) -> Option<GraphCheckpointStatus> {
    CheckpointView::load(workdir, plan_id)?.status()
}

/// The status `plan_id`'s canonical checkpoint records, as it stands now
/// ([`CheckpointView::status_now`]). `None` when it has no readable
/// checkpoint.
#[must_use]
pub fn canonical_checkpoint_status_now(
    workdir: &Path,
    plan_id: &str,
) -> Option<GraphCheckpointStatus> {
    CheckpointView::load(workdir, plan_id)?.status_now(workdir)
}

/// Task outcomes recorded by the last run in `plan_id`'s canonical
/// checkpoint under `.roko/state/graph/`, or `None` when there are none.
#[must_use]
pub fn canonical_task_outcomes(workdir: &Path, plan_id: &str) -> Option<TaskOutcomeSummary> {
    CheckpointView::load(workdir, plan_id)?.task_outcomes()
}

/// What stopped the last run recorded in `plan_id`'s canonical checkpoint
/// under `.roko/state/graph/`, as [`STOP_EXTENSION`] holds it; `None` when
/// nothing did or the checkpoint cannot be read.
#[must_use]
pub fn canonical_stop_cause(workdir: &Path, plan_id: &str) -> Option<String> {
    CheckpointView::load(workdir, plan_id)?.stop_cause()
}

/// The value of extension `key` in `extensions`, as `T`; `None` when it is
/// absent or does not read as `T`.
pub(super) fn extension_value<T: serde::de::DeserializeOwned>(
    extensions: &BTreeMap<String, CheckpointExtension>,
    key: &str,
) -> Option<T> {
    serde_json::from_value(extensions.get(key)?.value.clone()).ok()
}

/// Every canonical checkpoint under `.roko/state/graph/`: the plan id its
/// manifest records, with the manifest's path. Unreadable manifests are left
/// out. `roko plan audit` finds checkpoints whose plan is gone with this.
#[must_use]
pub fn canonical_checkpoint_plans(workdir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(canonical_root(workdir)) else {
        return Vec::new();
    };
    let mut plans: Vec<(String, PathBuf)> = entries
        .flatten()
        .map(|entry| GraphCheckpointPaths::in_dir(&entry.path()).manifest)
        .filter_map(|manifest| {
            let plan_id = CheckpointView::load_file(&manifest)?.plan_id()?.to_string();
            Some((plan_id, manifest))
        })
        .collect();
    plans.sort();
    plans
}

/// The run one checkpoint manifest under `.roko/state/graph/` names, as
/// [`recorded_checkpoint_runs`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedCheckpointRun {
    /// The plan's directory under `.roko/state/graph/`.
    pub plan_dir: String,
    /// The run the manifest names.
    pub run_id: String,
    /// The status the manifest records.
    pub status: GraphCheckpointStatus,
    /// Whether this is the plan's current checkpoint rather than one a later
    /// run archived when it replaced it.
    pub current: bool,
}

/// The run of every checkpoint manifest under `.roko/state/graph/`: each
/// plan's current one, and the ones archived when a later run replaced them.
/// Unreadable manifests are left out. `roko doctor disk --fix` finds with
/// this which plan an attempt checkout's run belonged to (gap-f67a72).
#[must_use]
pub fn recorded_checkpoint_runs(workdir: &Path) -> Vec<RecordedCheckpointRun> {
    let mut runs = Vec::new();
    let plans = std::fs::read_dir(canonical_root(workdir));
    for plan in plans.into_iter().flatten().flatten() {
        let plan_dir = plan.file_name().to_string_lossy().into_owned();
        let current_manifest = GraphCheckpointPaths::in_dir(&plan.path()).manifest;
        let Some(current_name) = current_manifest.file_name() else {
            continue;
        };
        let set_aside_prefix = format!("{}.bak.", current_name.to_string_lossy());
        let manifests = std::fs::read_dir(plan.path());
        for manifest in manifests.into_iter().flatten().flatten() {
            let name = manifest.file_name().to_string_lossy().into_owned();
            let current = manifest.file_name() == current_name;
            if !current && !name.starts_with(&set_aside_prefix) {
                continue;
            }
            let Some(view) = CheckpointView::load_file(&manifest.path()) else {
                continue;
            };
            let (Some(run_id), Some(status)) = (view.run_id(), view.status()) else {
                continue;
            };
            runs.push(RecordedCheckpointRun {
                plan_dir: plan_dir.clone(),
                run_id: run_id.to_string(),
                status,
                current,
            });
        }
    }
    runs
}

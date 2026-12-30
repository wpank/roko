//! The run manifest of a Graph plan run (S01 §5.1, P0-2).
//!
//! Every checkpoint run keeps `.roko/runs/<run_id>/manifest.json` beside its
//! `attempts.jsonl`. It says which harness build, which config (by its
//! secret-redacted fingerprint), which price snapshot (decision 2113) and
//! which invocations produced the run's records. [`RunManifests::open`]
//! records an invocation, with the build and config it runs under, when a
//! plan's run starts or resumes; a resume under another build or config
//! marks the run's provenance mixed, and a resume of a run whose process died
//! first records that invocation's interruption and end, as `roko serve`
//! records them when it settles the run (bug-df0e79).
//! [`RunManifests::close`] records how the run ended and how many attempts it
//! opened, settled and abandoned, and [`RunManifests::record_budget_raise`]
//! who raised a plan's budget ceiling, and to what.
//! [`RunManifests::write_census`] writes the run's `census.json` beside it:
//! which learning components the dispatcher had (S01 §5.8). A manifest or
//! census that cannot be written is logged; it never stops a run.
//!
//! Each invocation is one part of the run, and a run's TIME is the sum of
//! its parts' run times (the design system's §4.8, bug-29f52f). A process's
//! run is a [`RunPart`]: started at the instant its `run_completed` counts
//! from, recorded in each run it opens with the run id its events are
//! indexed under, and ended with the very `duration_ms` that
//! `run_completed` says (gap-1ac9eb). So the parts a manifest records add up
//! to the TIME every surface reads, and a reader finds each part's events.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use chrono::{DateTime, Utc};
use roko_core::config::schema::RokoConfig;
use roko_core::pricing_snapshot::PriceSnapshot;
use roko_fs::RokoLayout;
use roko_learn::telemetry::records::{
    BudgetRaise, ConfigHashProvenance, HarnessProvenance, RunClosed, RunInvocation,
    WorkspaceProvenance, b3_digest,
};
use roko_learn::telemetry::{
    AttemptTally, CensusComponent, CensusReport, RunProvenanceManifest, TelemetryWriterStats,
};
use sha2::Digest as _;

use crate::graph_checkpoint::GraphCheckpointStatus;
use crate::graph_task_dispatch::{PlanBudgetRaise, WiringReport};

/// `kind` of the manifests a Graph plan run writes.
const PLAN_RUN_KIND: &str = "plan_run";

/// The ablation flag of a run that holds learned state fixed (`[learning]
/// frozen`, decision 2218).
pub const LEARNING_FROZEN_FLAG: &str = "learning_frozen";

/// The ablation flag of a run whose audits are off (`[audit] enabled =
/// false`, `--no-audit`, decision 7103; find-697944).
pub const AUDIT_OFF_FLAG: &str = "audit_off";

/// The ablation flag of a run in maximize mode, which holds nothing out
/// (`[experiments] maximize`, `--no-holdout`, decision 4115; find-697944).
pub const HOLDOUT_OFF_FLAG: &str = "holdout_off";

/// How a part ends whose plan never recorded its own end (the run stopped on
/// an error before it closed the plan).
const PART_FAILED: &str = "failed";

/// One process's run: its part of each run it works on (gap-1ac9eb,
/// bug-29f52f).
///
/// It starts when the process accepts the run, the instant its
/// `run_completed.duration_ms` counts from. [`RunManifests::open`] records it
/// as an invocation of each run whose plan the process runs, under the run id
/// its events are indexed under, and [`RunPart::end`] records in each how
/// and when it ended, with the `duration_ms` the process's `run_completed`
/// says. A plan the operator runs again within the process's run
/// (gap-c002bb) ends its part there, and its next part counts from then, so
/// no stretch of the process's run counts twice in one run's TIME.
#[derive(Debug)]
pub struct RunPart {
    /// The run id the process's events are indexed under.
    index_run_id: String,
    /// When the process accepted the run.
    started_at: DateTime<Utc>,
    /// The same moment, to measure from.
    started: Instant,
    /// The parts recorded so far and not ended, one per plan.
    open: parking_lot::Mutex<Vec<OpenPart>>,
}

/// A part [`RunManifests::open`] recorded.
#[derive(Debug, Clone)]
struct OpenPart {
    /// The plan it runs.
    plan_id: String,
    /// Its run's directory, which holds the manifest.
    run_dir: PathBuf,
    /// Its invocation's ordinal.
    inv: u32,
    /// When it started, in milliseconds after the process accepted the run.
    offset_ms: u64,
}

impl RunPart {
    /// A process's run that roko accepts now, its events indexed under
    /// `index_run_id`.
    #[must_use]
    pub fn start(index_run_id: impl Into<String>) -> Self {
        Self {
            index_run_id: index_run_id.into(),
            started_at: Utc::now(),
            started: Instant::now(),
            open: parking_lot::Mutex::default(),
        }
    }

    /// Milliseconds since roko accepted the process's run.
    #[must_use]
    pub fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// The time `offset_ms` after roko accepted the process's run, ISO-8601
    /// UTC.
    fn at(&self, offset_ms: u64) -> String {
        let offset = chrono::Duration::milliseconds(i64::try_from(offset_ms).unwrap_or(i64::MAX));
        (self.started_at + offset).to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    }

    /// Record in each run the process opened that its part ended
    /// `duration_ms` after roko accepted the process's run (the
    /// `run_completed.duration_ms` the process publishes). Each ended as its
    /// plan's close recorded, else as `outcome` says, the process's run's
    /// end. A manifest that cannot be read or written is logged.
    pub fn end(&self, outcome: &str, duration_ms: u64) {
        let open = std::mem::take(&mut *self.open.lock());
        for part in &open {
            self.end_part(part, outcome, duration_ms);
        }
    }

    /// Record in `part`'s run that it ended `end_offset_ms` after roko
    /// accepted the process's run, as its plan's close recorded, else as
    /// `outcome` says.
    fn end_part(&self, part: &OpenPart, outcome: &str, end_offset_ms: u64) {
        let mut manifest = match RunProvenanceManifest::load(&part.run_dir) {
            Ok(Some(manifest)) => manifest,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(
                    run_dir = %part.run_dir.display(),
                    %error,
                    "run manifest unreadable; its part's end is not recorded"
                );
                return;
            }
        };
        let outcome = manifest
            .closed
            .as_ref()
            .map_or(outcome, |closed| closed.status.as_str())
            .to_string();
        let ran = end_offset_ms.saturating_sub(part.offset_ms);
        manifest.end_invocation(part.inv, self.at(end_offset_ms), outcome, ran);
        if let Err(error) = manifest.store(&part.run_dir) {
            tracing::warn!(
                run_dir = %part.run_dir.display(),
                %error,
                "run manifest not written; its part's end is not recorded"
            );
        }
    }

    /// Record that `plan_id`'s part is invocation `inv` of the run in
    /// `run_dir`, started `offset_ms` after roko accepted the process's run.
    fn begin(&self, plan_id: &str, run_dir: &Path, inv: u32, offset_ms: u64) {
        self.open.lock().push(OpenPart {
            plan_id: plan_id.to_string(),
            run_dir: run_dir.to_path_buf(),
            inv,
            offset_ms,
        });
    }

    /// End `plan_id`'s earlier part, when the process runs the plan again
    /// within its run (gap-c002bb), and return when its next part starts:
    /// now, or, for the plan's first part, when roko accepted the run.
    fn next_offset(&self, plan_id: &str) -> u64 {
        let earlier = {
            let mut open = self.open.lock();
            open.iter()
                .position(|part| part.plan_id == plan_id)
                .map(|at| open.remove(at))
        };
        match earlier {
            Some(earlier) => {
                let now = self.elapsed_ms();
                self.end_part(&earlier, PART_FAILED, now);
                now
            }
            None => 0,
        }
    }
}

/// An invocation [`RunManifests::open`] recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenedInvocation {
    /// Its ordinal, from 1.
    pub inv: u32,
    /// The run time of the run's parts that earlier processes ran, in
    /// milliseconds, which it carries (gap-2cd0ec): 0 for a new run, and
    /// when such a part recorded none.
    pub carried_ms: u64,
}

/// The provenance every run of one plan-run invocation shares, and the runs
/// it reopened.
#[derive(Debug)]
pub struct RunManifests {
    /// The workspace.
    workdir: PathBuf,
    /// `.roko/runs`.
    runs_dir: PathBuf,
    harness: HarnessProvenance,
    config: ConfigHashProvenance,
    workspace: WorkspaceProvenance,
    /// `sha256` of this process's command-line arguments.
    args_sha256: String,
    /// The loops this process's runs switch off, which their manifests
    /// record (`experiment.ablation_flags`).
    ablation_flags: Vec<String>,
    /// The price snapshot this process's runs cost at (decision 2113),
    /// which their manifests record (`prices.snapshot_id`); `None` when no
    /// snapshot could be read (`PriceSnapshot::shared` already warned).
    price_snapshot_id: Option<String>,
    /// Records an earlier close of a run counted as dropped, per run this
    /// process reopened: its close adds them to its own.
    carried_drops: parking_lot::Mutex<HashMap<String, u64>>,
    /// The plan budget ceiling this process's runs run under, in millionths
    /// of one USD, which each invocation records; `None` when uncapped.
    cap_micro_usd: Option<u64>,
    /// The process's run, which each invocation it opens is a part of.
    part: Arc<RunPart>,
}

impl RunManifests {
    /// Capture the harness build, the fingerprint of `config`, the loops it
    /// switches off and the commit of the workspace at `workdir`, whose
    /// `.roko/runs` holds the manifests, for the process's run `part`.
    #[must_use]
    pub fn capture(workdir: &Path, config: &RokoConfig, part: Arc<RunPart>) -> Self {
        let config_frozen = config.learning.frozen;
        // find-697944: `--no-audit` and `--no-holdout` (`apply_run_switches`)
        // land in `config.audit.enabled` and `config.experiments.maximize`
        // before `capture` runs, the same way `--frozen-learning` lands in
        // `config.learning.frozen` above; a run's manifest should say so too.
        let audit_off = !config.audit.enabled;
        let holdout_off = config.experiments.maximize;
        let price_snapshot_id = PriceSnapshot::shared(&config.pricing, workdir)
            .map(|snapshot| snapshot.id().to_string());
        let config = match roko_core::config::fingerprint(config) {
            Ok(fingerprint) => ConfigHashProvenance {
                hash: fingerprint.hash,
                params_digest: None,
                redacted_keys: fingerprint.redacted_keys,
            },
            Err(error) => {
                tracing::warn!(%error, "config fingerprint failed; run manifests record no config hash");
                ConfigHashProvenance::default()
            }
        };
        let base_commit = git_output(workdir, &["rev-parse", "HEAD"])
            .map(|head| String::from_utf8_lossy(&head).trim().to_string())
            .filter(|head| !head.is_empty());
        let mut ablation_flags = Vec::new();
        if config_frozen {
            ablation_flags.push(LEARNING_FROZEN_FLAG.to_string());
        }
        if audit_off {
            ablation_flags.push(AUDIT_OFF_FLAG.to_string());
        }
        if holdout_off {
            ablation_flags.push(HOLDOUT_OFF_FLAG.to_string());
        }
        Self {
            workdir: workdir.to_path_buf(),
            runs_dir: RokoLayout::for_project(workdir).runs_dir(),
            harness: harness_provenance(),
            config,
            workspace: WorkspaceProvenance { base_commit },
            args_sha256: args_sha256(),
            ablation_flags,
            price_snapshot_id,
            carried_drops: parking_lot::Mutex::default(),
            cap_micro_usd: None,
            part,
        }
    }

    /// Record the plan budget ceiling, in USD, that this process's runs run
    /// under; `0` is none. Each invocation's manifest entry keeps it, so a
    /// view of the run can say what it may spend (gap-9bfb4e).
    pub fn set_plan_cap(&mut self, cap_usd: f64) {
        self.cap_micro_usd =
            (cap_usd.is_finite() && cap_usd > 0.0).then(|| (cap_usd * 1e6).round() as u64);
    }

    /// Record the digest of the θ M1 dispatches with at run open, which
    /// every manifest these runs write carries (`config.params_digest`,
    /// S06 T13); `None` without M1.
    pub fn set_params_digest(&mut self, params_digest: Option<String>) {
        self.config.params_digest = params_digest;
    }

    /// Record that run `run_id` of plan `plan_id` starts in this process: a
    /// new manifest for a new run, one more invocation (a resume) for a run
    /// that has one. The invocation is the process's part of the run
    /// ([`RunPart`]): it counts from when roko accepted the process's run, or
    /// from now for a plan run again within it, and names the run id its
    /// events are indexed under. A resume of a run whose last invocation's
    /// process is gone records that invocation's interruption and end first,
    /// in the words `roko serve` records them in when it settles a run
    /// ([`roko_serve::interrupted_runs::dead_invocation`]), so the run's
    /// records say how its earlier process ended. Returns the invocation and
    /// the run time it carries, or `None` when the manifest could not be
    /// read or written.
    pub fn open(&self, run_id: &str, plan_id: &str) -> Option<OpenedInvocation> {
        let run_dir = self.runs_dir.join(run_id);
        let offset_ms = self.part.next_offset(plan_id);
        let mut manifest = match RunProvenanceManifest::load(&run_dir) {
            Ok(Some(manifest)) => manifest,
            Ok(None) => {
                let mut manifest = RunProvenanceManifest::new(run_id, PLAN_RUN_KIND);
                manifest.workspace = self.workspace.clone();
                manifest
            }
            Err(error) => {
                tracing::warn!(run_id, %error, "run manifest unreadable; not recording this invocation");
                return None;
            }
        };
        if !manifest.plan_ids.iter().any(|id| id == plan_id) {
            manifest.plan_ids.push(plan_id.to_string());
        }
        // A frozen invocation marks the run frozen (decision 2218).
        let flags = &mut manifest.experiment.ablation_flags;
        for flag in &self.ablation_flags {
            if !flags.contains(flag) {
                flags.push(flag.clone());
            }
        }
        // The price snapshot this invocation costs at (decision 2113).
        manifest.prices.snapshot_id = self.price_snapshot_id.clone();
        if let Some(closed) = &manifest.closed {
            self.carried_drops
                .lock()
                .insert(run_id.to_string(), closed.telemetry_dropped);
        }
        if let Some(interruption) =
            roko_serve::interrupted_runs::dead_invocation(&self.workdir, &manifest)
        {
            tracing::warn!(
                run_id,
                inv = interruption.inv,
                pid = interruption.pid,
                "the roko process of this run's last invocation is gone; the resume records \
                 its interruption"
            );
            manifest.record_interruption(interruption, roko_serve::interrupted_runs::INTERRUPTED);
        }
        // The invocation records the build and config it runs under; a
        // resume under others marks the run's provenance mixed.
        let was_mixed = manifest.mixed_provenance;
        let inv = manifest.begin_invocation(RunInvocation {
            inv: 0,
            started_at: self.part.at(offset_ms),
            resumed: false,
            pid: std::process::id(),
            host: "local".to_string(),
            args_sha256: Some(self.args_sha256.clone()),
            harness: Some(self.harness.clone()),
            config: Some(self.config.clone()),
            cap_micro_usd: self.cap_micro_usd,
            index_run_id: Some(self.part.index_run_id.clone()),
            ended_at: None,
            outcome: None,
            duration_ms: None,
        });
        if manifest.mixed_provenance && !was_mixed {
            tracing::warn!(
                run_id,
                inv,
                "run resumed under another harness build or config; its manifest records each \
                 invocation's and marks the run's provenance mixed"
            );
        }
        // What the run's earlier processes ran, which this one carries
        // (gap-2cd0ec): the parts before this process's first. A surface
        // counts this process's time from when roko accepted it, so a part
        // of the plan it ran earlier in this run is in that already.
        let first = manifest
            .invocation_indexed_as(&self.part.index_run_id)
            .map_or(inv, |first| first.inv);
        let carried_ms = manifest.run_time_before_ms(first).unwrap_or(0);
        match manifest.store(&run_dir) {
            Ok(()) => {
                self.part.begin(plan_id, &run_dir, inv, offset_ms);
                Some(OpenedInvocation { inv, carried_ms })
            }
            Err(error) => {
                tracing::warn!(run_id, %error, "run manifest not written");
                None
            }
        }
    }

    /// Write run `run_id`'s `census.json` (S01 §5.8) from `wiring`, the
    /// learning components of this process's dispatcher, stamped with this
    /// harness build. Each start or resume rewrites it, since a resume may
    /// run another build.
    pub fn write_census(&self, run_id: &str, wiring: &WiringReport) {
        let components = wiring
            .components
            .iter()
            .map(|component| CensusComponent {
                id: component.id.to_string(),
                kind: component.kind.as_str().to_string(),
                wired: component.wired,
                detail: Some(component.detail.to_string()),
            })
            .collect();
        let sha = &self.harness.sha;
        let census = CensusReport::new(run_id, sha, self.harness.dirty, components);
        if let Err(error) = census.store(&self.runs_dir.join(run_id)) {
            tracing::warn!(run_id, %error, "run census not written");
        }
    }

    /// Record that run `run_id` ended with `status`, with the attempts its
    /// `attempts.jsonl` holds and the records its attempt writer dropped
    /// (`writer`, from [`GraphTaskDispatcher::close_run_attempts`]).
    ///
    /// [`GraphTaskDispatcher::close_run_attempts`]: crate::graph_task_dispatch::GraphTaskDispatcher::close_run_attempts
    pub fn close(
        &self,
        run_id: &str,
        status: GraphCheckpointStatus,
        writer: Option<TelemetryWriterStats>,
    ) {
        let run_dir = self.runs_dir.join(run_id);
        let carried = self.carried_drops.lock().remove(run_id).unwrap_or(0);
        let mut manifest = match RunProvenanceManifest::load(&run_dir) {
            Ok(Some(manifest)) => manifest,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(run_id, %error, "run manifest unreadable; not closing it");
                return;
            }
        };
        let tally = match AttemptTally::read(&run_dir) {
            Ok(tally) => tally,
            Err(error) => {
                tracing::warn!(run_id, %error, "attempt log unreadable; the run manifest stays open");
                return;
            }
        };
        manifest.closed = Some(RunClosed {
            ended_at: now_iso(),
            status: status.as_str().to_string(),
            attempts_opened: tally.opened,
            attempts_settled: tally.settled,
            abandoned: tally.abandoned,
            telemetry_dropped: carried + writer.map_or(0, |stats| stats.dropped),
            runaway_guard_trips: 0,
        });
        if let Err(error) = manifest.store(&run_dir) {
            tracing::warn!(run_id, %error, "run manifest not closed");
        }
    }

    /// Record in run `run_id`'s manifest that `by` raised plan `plan_id`'s
    /// budget ceiling (`raise`, backlog 2118).
    pub fn record_budget_raise(
        &self,
        run_id: &str,
        plan_id: &str,
        raise: &PlanBudgetRaise,
        by: &str,
    ) {
        let run_dir = self.runs_dir.join(run_id);
        let mut manifest = match RunProvenanceManifest::load(&run_dir) {
            Ok(Some(manifest)) => manifest,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(
                    run_id,
                    %error,
                    "run manifest unreadable; the budget raise is not in it"
                );
                return;
            }
        };
        manifest.budget_raises.push(BudgetRaise {
            at: now_iso(),
            plan_id: plan_id.to_string(),
            from_usd: raise.from_usd,
            to_usd: raise.to_usd,
            spent_usd: raise.spent_usd,
            by: by.to_string(),
        });
        if let Err(error) = manifest.store(&run_dir) {
            tracing::warn!(
                run_id,
                %error,
                "run manifest not written; the budget raise is not in it"
            );
        }
    }
}

/// Record in run `run_id`'s manifest under `workdir` where its request came
/// from (backlog 9116): `http`, or `mcp:<client>` for a chat host. A server
/// records it once the run returns; a run without a manifest, such as one
/// that failed before it started, is left alone, and a manifest that cannot
/// be read or written is logged.
pub fn record_origin(workdir: &Path, run_id: &str, origin: &str) {
    let run_dir = RokoLayout::for_project(workdir).runs_dir().join(run_id);
    match RunProvenanceManifest::load(&run_dir) {
        Ok(Some(mut manifest)) => {
            manifest.origin = Some(origin.to_string());
            if let Err(error) = manifest.store(&run_dir) {
                tracing::warn!(run_id, %error, "run manifest not written; its origin is not in it");
            }
        }
        Ok(None) => tracing::debug!(run_id, "run has no manifest to record its origin in"),
        Err(error) => {
            tracing::warn!(run_id, %error, "run manifest unreadable; its origin is not recorded");
        }
    }
}

/// The harness build: its commit and build-time dirty flag, and a digest of
/// the uncommitted changes of the source tree it was built from. Edits after
/// a build do not rerun the build script, so the tree is checked here too.
/// A build whose cleanliness is unknown counts as dirty.
fn harness_provenance() -> HarnessProvenance {
    let sha = env!("ROKO_GIT_HASH");
    let dirty_digest = source_tree_diff_digest(sha);
    let built_clean = option_env!("ROKO_GIT_DIRTY") == Some("false");
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    HarnessProvenance {
        sha: sha.to_string(),
        dirty: !built_clean || dirty_digest.is_some(),
        dirty_digest,
        rustc: Some(env!("ROKO_RUSTC_VERSION").to_string()),
        profile: Some(profile.to_string()),
    }
}

/// `b3:` digest of `git diff HEAD` in the source tree this binary was built
/// from, when that tree is still at the build's commit and has uncommitted
/// changes. `None` when it is clean, has moved on, or is gone.
fn source_tree_diff_digest(build_sha: &str) -> Option<String> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"));
    let head = git_output(source, &["rev-parse", "HEAD"])?;
    if build_sha == "unknown" || !String::from_utf8_lossy(&head).trim().starts_with(build_sha) {
        return None;
    }
    let diff = git_output(
        source,
        &[
            "--no-optional-locks",
            "diff",
            "HEAD",
            "--no-ext-diff",
            "--binary",
        ],
    )?;
    (!diff.is_empty()).then(|| b3_digest(&diff))
}

/// Standard output of `git -C <dir> <args>`, when it succeeds.
fn git_output(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()?;
    output.status.success().then_some(output.stdout)
}

/// `sha256` of this process's arguments, each followed by a NUL byte.
fn args_sha256() -> String {
    let mut hasher = sha2::Sha256::new();
    for arg in std::env::args_os() {
        hasher.update(arg.as_encoded_bytes());
        hasher.update([0]);
    }
    format!("{:x}", hasher.finalize())
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `[[model]]` row with every rate column, required and positive.
    fn price_row(slug: &str) -> String {
        format!(
            "[[model]]\nslug = \"{slug}\"\nprovider = \"test\"\ninput = 1.0\n\
             cache_read = 1.0\ncache_write_5m = 1.0\ncache_write_1h = 1.0\noutput = 1.0\n\
             reasoning_in_output = true\nsource_url = \"https://example.test\"\n\
             verified = \"test\"\n"
        )
    }

    /// Write `<workdir>/config/prices/<date>.toml` with `id` and one model row.
    fn write_price_snapshot(workdir: &Path, date: &str, id: &str) {
        let dir = workdir.join("config").join("prices");
        std::fs::create_dir_all(&dir).expect("create config/prices");
        let text = format!(
            "schema_version = \"roko.price_snapshot/1\"\nid = \"{id}\"\n\
             fetched_at = \"2030-01-01\"\ncurrency = \"USD\"\nunit = \"per_1M_tokens\"\n{}",
            price_row("manifest-test-model")
        );
        std::fs::write(dir.join(format!("{date}.toml")), text).expect("write a snapshot");
    }

    /// bug-df0e79: a resume of a run whose roko process died records that
    /// invocation's interruption in the run's manifest, as `roko serve`
    /// records one it settles, before it opens its own; gap-1ac9eb: and that
    /// part's end, at the run's last sign of life. A run serve settled
    /// already, and a resume while the run's process lives, record nothing
    /// more.
    #[test]
    fn a_resume_records_the_dead_invocations_interruption() {
        use roko_learn::telemetry::records::RunInvocation;

        let workdir = tempfile::tempdir().expect("tempdir");
        let runs = RokoLayout::for_project(workdir.path()).runs_dir();
        let load = |run_id: &str| {
            RunProvenanceManifest::load(&runs.join(run_id))
                .expect("read the manifest")
                .expect("the manifest exists")
        };
        let mut gone = Command::new("true").spawn().expect("spawn true");
        let dead_pid = gone.id();
        gone.wait().expect("reap true");
        let killed_run = |run_id: &str| {
            let mut manifest = RunProvenanceManifest::new(run_id, PLAN_RUN_KIND);
            manifest.plan_ids.push("plan-1".to_string());
            manifest.begin_invocation(RunInvocation {
                started_at: (chrono::Utc::now() - chrono::Duration::minutes(1)).to_rfc3339(),
                pid: dead_pid,
                host: "local".to_string(),
                ..RunInvocation::default()
            });
            manifest
                .store(&runs.join(run_id))
                .expect("store the manifest");
        };
        let manifests = RunManifests::capture(
            workdir.path(),
            &RokoConfig::default(),
            Arc::new(RunPart::start("run-resume")),
        );
        let open = |run_id: &str| manifests.open(run_id, "plan-1").map(|opened| opened.inv);

        killed_run("run-killed");
        assert_eq!(open("run-killed"), Some(2));
        let resumed = load("run-killed");
        let recorded: Vec<(u32, u32, &str)> = resumed
            .interruptions
            .iter()
            .map(|interruption| {
                (
                    interruption.inv,
                    interruption.pid,
                    interruption.reason.as_str(),
                )
            })
            .collect();
        assert_eq!(
            recorded,
            [(
                1,
                dead_pid,
                roko_serve::interrupted_runs::INTERRUPTED_REASON
            )]
        );
        assert!(resumed.closed.is_none(), "the resumed run is open");
        assert_eq!(resumed.invocations.len(), 2);
        // The dead part ended at the run's last sign of life, a minute after
        // it started.
        let dead = &resumed.invocations[0];
        assert_eq!(
            dead.outcome.as_deref(),
            Some(roko_serve::interrupted_runs::INTERRUPTED)
        );
        assert_eq!(dead.ended_at, Some(resumed.interruptions[0].at.clone()));
        assert!(dead.duration_ms.is_some_and(|ms| ms >= 59_000), "{dead:?}");

        // This process's invocation is alive: opening the run again records
        // no interruption.
        assert_eq!(open("run-killed"), Some(3));
        assert_eq!(load("run-killed").interruptions.len(), 1);

        // Serve settled this one before the resume.
        killed_run("run-settled");
        assert!(
            roko_serve::interrupted_runs::settle(workdir.path(), "run-settled").is_some(),
            "serve settles the run"
        );
        assert_eq!(open("run-settled"), Some(2));
        assert_eq!(load("run-settled").interruptions.len(), 1);
    }

    /// gap-1ac9eb, bug-29f52f: an invocation is the process's part of the
    /// run. It counts from when roko accepted the process's run, names the
    /// index its events go to, and records its end with the run time the
    /// process's `run_completed` says. A plan the operator runs again within
    /// the process's run ends its part there, as its close recorded, and
    /// its next part counts from then: the parts add up to the process's run
    /// time, no stretch twice. The rerun carries nothing: a surface counts
    /// the process's time from when roko accepted it (gap-2cd0ec).
    #[test]
    fn a_part_records_its_end_and_a_rerun_splits_it() {
        let workdir = tempfile::tempdir().expect("tempdir");
        let run_dir = RokoLayout::for_project(workdir.path())
            .runs_dir()
            .join("run-1");
        let part = Arc::new(RunPart::start("serve-7"));
        let manifests =
            RunManifests::capture(workdir.path(), &RokoConfig::default(), Arc::clone(&part));
        let load = || {
            RunProvenanceManifest::load(&run_dir)
                .expect("read the manifest")
                .expect("the manifest exists")
        };

        let first = manifests.open("run-1", "plan-1").expect("opened");
        assert_eq!(
            first,
            OpenedInvocation {
                inv: 1,
                carried_ms: 0
            }
        );
        let opened = load();
        assert_eq!(opened.invocations[0].started_at, part.at(0));
        assert_eq!(
            opened.invocations[0].index_run_id.as_deref(),
            Some("serve-7")
        );
        assert_eq!(opened.invocations[0].ended_at, None);
        manifests.close("run-1", GraphCheckpointStatus::Failed, None);

        // The operator runs the plan again within the run.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let again = manifests.open("run-1", "plan-1").expect("opened again");
        let split = load();
        let ran = split.invocations[0]
            .duration_ms
            .expect("the first part ended");
        assert!(ran >= 20, "{split:?}");
        assert_eq!(split.invocations[0].outcome.as_deref(), Some("failed"));
        assert_eq!(
            again,
            OpenedInvocation {
                inv: 2,
                carried_ms: 0
            }
        );
        assert_eq!(split.invocations[1].started_at, part.at(ran));

        let total = part.elapsed_ms() + 5;
        part.end("succeeded", total);
        let ended = load();
        let parts: Vec<_> = ended
            .invocations
            .iter()
            .map(|part| (part.inv, part.outcome.as_deref(), part.duration_ms))
            .collect();
        assert_eq!(
            parts,
            [
                (1, Some("failed"), Some(ran)),
                (2, Some("succeeded"), Some(total - ran))
            ]
        );
        assert_eq!(ended.invocations[1].ended_at, Some(part.at(total)));
        assert_eq!(ended.run_time_ms(None), Some(total));

        // A resume in another process carries both of this one's parts.
        let later = RunManifests::capture(
            workdir.path(),
            &RokoConfig::default(),
            Arc::new(RunPart::start("serve-8")),
        );
        assert_eq!(
            later.open("run-1", "plan-1"),
            Some(OpenedInvocation {
                inv: 3,
                carried_ms: total
            })
        );
    }

    /// gap-76ea03 (decision 2113): the manifest records the price snapshot id a run costs at,
    /// the one `[pricing] snapshot` pins, not whichever snapshot is newest when read back.
    #[test]
    fn run_manifest_records_the_price_snapshot_id() {
        let workdir = tempfile::tempdir().expect("tempdir");
        write_price_snapshot(workdir.path(), "2030-01-01", "prices-2030-01-01");
        write_price_snapshot(workdir.path(), "2030-06-01", "prices-2030-06-01");

        let mut config = RokoConfig::default();
        config.pricing.snapshot = "prices-2030-01-01".to_string();
        let manifests =
            RunManifests::capture(workdir.path(), &config, Arc::new(RunPart::start("run-1")));
        assert!(
            manifests.open("run-1", "plan-1").is_some(),
            "the manifest should open"
        );

        let run_dir = RokoLayout::for_project(workdir.path())
            .runs_dir()
            .join("run-1");
        let loaded = RunProvenanceManifest::load(&run_dir)
            .expect("read the manifest")
            .expect("the manifest exists");
        assert_eq!(
            loaded.prices.snapshot_id.as_deref(),
            Some("prices-2030-01-01"),
            "{loaded:?}"
        );
    }

    /// find-697944: a `--no-audit` run's manifest lists `audit_off`, and a
    /// `--no-holdout` (maximize mode) run's lists `holdout_off`, beside
    /// `learning_frozen`, not only it.
    #[test]
    fn ablation_flags_record_audit_and_holdout_switches() {
        let workdir = tempfile::tempdir().expect("tempdir");
        let mut config = RokoConfig::default();
        config.learning.frozen = true;
        config.audit.enabled = false;
        config.experiments.maximize = true;
        let manifests =
            RunManifests::capture(workdir.path(), &config, Arc::new(RunPart::start("run-1")));
        assert!(
            manifests.open("run-1", "plan-1").is_some(),
            "the manifest should open"
        );

        let run_dir = RokoLayout::for_project(workdir.path())
            .runs_dir()
            .join("run-1");
        let loaded = RunProvenanceManifest::load(&run_dir)
            .expect("read the manifest")
            .expect("the manifest exists");
        let flags = &loaded.experiment.ablation_flags;
        assert!(
            flags.contains(&LEARNING_FROZEN_FLAG.to_string()),
            "{flags:?}"
        );
        assert!(flags.contains(&AUDIT_OFF_FLAG.to_string()), "{flags:?}");
        assert!(flags.contains(&HOLDOUT_OFF_FLAG.to_string()), "{flags:?}");
    }

    /// find-697944: a run with audits and holdout on records neither flag.
    #[test]
    fn ablation_flags_omit_audit_and_holdout_when_both_stand() {
        let workdir = tempfile::tempdir().expect("tempdir");
        let config = RokoConfig::default();
        assert!(config.audit.enabled, "default config audits by default");
        assert!(
            !config.experiments.maximize,
            "default config holds out by default"
        );
        let manifests =
            RunManifests::capture(workdir.path(), &config, Arc::new(RunPart::start("run-1")));
        assert!(
            manifests.open("run-1", "plan-1").is_some(),
            "the manifest should open"
        );

        let run_dir = RokoLayout::for_project(workdir.path())
            .runs_dir()
            .join("run-1");
        let loaded = RunProvenanceManifest::load(&run_dir)
            .expect("read the manifest")
            .expect("the manifest exists");
        let flags = &loaded.experiment.ablation_flags;
        assert!(!flags.contains(&AUDIT_OFF_FLAG.to_string()), "{flags:?}");
        assert!(!flags.contains(&HOLDOUT_OFF_FLAG.to_string()), "{flags:?}");
    }
}

//! The run manifest of a Graph plan run (S01 §5.1, P0-2).
//!
//! Every checkpoint run keeps `.roko/runs/<run_id>/manifest.json` beside its
//! `attempts.jsonl`. It says which harness build, which config (by its
//! secret-redacted fingerprint), which price snapshot (decision 2113) and
//! which invocations produced the run's records. [`RunManifests::open`]
//! records an invocation, with the build and config it runs under, when a
//! plan's run starts or resumes; a resume under another build or config
//! marks the run's provenance mixed, and a resume of a run whose process died
//! first records that invocation's interruption, as `roko serve` records one
//! when it settles the run (bug-df0e79).
//! [`RunManifests::close`] records how the run ended and how many attempts it
//! opened, settled and abandoned, and [`RunManifests::record_budget_raise`]
//! who raised a plan's budget ceiling, and to what.
//! [`RunManifests::write_census`] writes the run's `census.json` beside it:
//! which learning components the dispatcher had (S01 §5.8). A manifest or
//! census that cannot be written is logged; it never stops a run.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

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
}

impl RunManifests {
    /// Capture the harness build, the fingerprint of `config`, the loops it
    /// switches off and the commit of the workspace at `workdir`, whose
    /// `.roko/runs` holds the manifests.
    #[must_use]
    pub fn capture(workdir: &Path, config: &RokoConfig) -> Self {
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
    /// that has one. A resume of a run whose last invocation's process is
    /// gone records that invocation's interruption first, in the words
    /// `roko serve` records one in when it settles a run
    /// ([`roko_serve::interrupted_runs::dead_invocation`]), so the run's
    /// records say how its earlier process ended. Returns the invocation's
    /// ordinal, or `None` when the manifest could not be read or written.
    pub fn open(&self, run_id: &str, plan_id: &str) -> Option<u32> {
        let run_dir = self.runs_dir.join(run_id);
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
            manifest.interruptions.push(interruption);
        }
        // The invocation records the build and config it runs under; a
        // resume under others marks the run's provenance mixed.
        let was_mixed = manifest.mixed_provenance;
        let inv = manifest.begin_invocation(RunInvocation {
            inv: 0,
            started_at: now_iso(),
            resumed: false,
            pid: std::process::id(),
            host: "local".to_string(),
            args_sha256: Some(self.args_sha256.clone()),
            harness: Some(self.harness.clone()),
            config: Some(self.config.clone()),
            cap_micro_usd: self.cap_micro_usd,
        });
        if manifest.mixed_provenance && !was_mixed {
            tracing::warn!(
                run_id,
                inv,
                "run resumed under another harness build or config; its manifest records each \
                 invocation's and marks the run's provenance mixed"
            );
        }
        match manifest.store(&run_dir) {
            Ok(()) => Some(inv),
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
    /// records one it settles, before it opens its own. A run serve settled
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
        let manifests = RunManifests::capture(workdir.path(), &RokoConfig::default());

        killed_run("run-killed");
        assert_eq!(manifests.open("run-killed", "plan-1"), Some(2));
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

        // This process's invocation is alive: opening the run again records
        // no interruption.
        assert_eq!(manifests.open("run-killed", "plan-1"), Some(3));
        assert_eq!(load("run-killed").interruptions.len(), 1);

        // Serve settled this one before the resume.
        killed_run("run-settled");
        assert!(
            roko_serve::interrupted_runs::settle(workdir.path(), "run-settled").is_some(),
            "serve settles the run"
        );
        assert_eq!(manifests.open("run-settled", "plan-1"), Some(2));
        assert_eq!(load("run-settled").interruptions.len(), 1);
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
        let manifests = RunManifests::capture(workdir.path(), &config);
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
        let manifests = RunManifests::capture(workdir.path(), &config);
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
        let manifests = RunManifests::capture(workdir.path(), &config);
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

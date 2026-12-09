//! Where a plan run's records live, and the writers they share.
//!
//! [`PersistPaths`] names the workspace's state files. A Graph run appends its
//! hub events to the workspace event log, `.roko/events.jsonl`, and to the
//! run's derived per-run index ([`append_run_scoped_event`],
//! [`append_run_index_event`], [`flush_run_index`]); the adaptive gate
//! thresholds live in `.roko/learn/gate-thresholds.json` ([`GateThresholds`]).
//! A run's resumable state is not here: it is the Graph checkpoint,
//! `.roko/state/graph/<plan>/checkpoint.json`.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result};
use roko_fs::RokoLayout;
use serde::{Deserialize, Serialize};

/// Paths for all persistent state files.
#[derive(Debug, Clone)]
pub struct PersistPaths {
    /// `.roko/state/executor.json` — executor snapshot.
    pub executor_json: PathBuf,
    /// `.roko/state/orchestrator.json` — aggregate orchestrator snapshot.
    pub orchestrator_json: PathBuf,
    /// `.roko/state/run-state.json` — runner-owned cost/token/completed-task snapshot.
    pub run_state_json: PathBuf,
    /// `.roko/episodes.jsonl` — episode log.
    pub episodes_jsonl: PathBuf,
    /// `.roko/learn/efficiency.jsonl` — efficiency events.
    pub efficiency_jsonl: PathBuf,
    /// `.roko/learn/cascade-router.json` — cascade router learning state.
    pub cascade_router_json: PathBuf,
    /// `.roko/learn/gate-thresholds.json` — adaptive gate thresholds.
    pub gate_thresholds_json: PathBuf,
    /// `.roko/state/state-snapshot.json` — unified, checksummed state snapshot.
    pub state_snapshot_json: PathBuf,
    /// `.roko/runtime/agent-pids.json` — live agent PIDs.
    pub agent_pids_json: PathBuf,
    /// `.roko/state/events.json` — event log for replay.
    pub events_json: PathBuf,
    /// `.roko/events.jsonl` — append-only runner event log consumed by TUI/server.
    pub events_jsonl: PathBuf,
    /// `.roko/state/status.json` — lightweight runner status for fast polling.
    pub status_json: PathBuf,
}

impl PersistPaths {
    /// Derive all paths from a workdir, creating parent directories as needed
    /// with [`roko_core::roko_dir::create_dir_all`]: a run makes its `.roko`
    /// private before it writes the logs that must live there.
    pub fn from_workdir(workdir: &Path) -> Result<Self> {
        let layout = RokoLayout::for_project(workdir);
        let state = layout.state_dir();
        let learn = layout.learn_dir();
        let runtime = layout.runtime_dir();

        for dir in [&state, &learn, &runtime] {
            roko_core::roko_dir::create_dir_all(dir)
                .with_context(|| format!("creating {}", dir.display()))?;
        }

        Ok(Self {
            executor_json: layout.executor_snapshot(),
            orchestrator_json: layout.orchestrator_snapshot(),
            run_state_json: layout.run_state_path(),
            state_snapshot_json: state.join("state-snapshot.json"),
            episodes_jsonl: layout.root_episodes_path(),
            efficiency_jsonl: layout.efficiency_path(),
            cascade_router_json: layout.cascade_router_path(),
            gate_thresholds_json: layout.gate_thresholds_path(),
            agent_pids_json: layout.agent_pids_path(),
            events_json: layout.event_log_snapshot(),
            events_jsonl: layout.events_jsonl_path(),
            status_json: state.join("status.json"),
        })
    }
}

/// Per-rung gate threshold statistics persisted in `.roko/learn/gate-thresholds.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GateThresholdStats {
    #[serde(default)]
    pub pass_count: u64,
    #[serde(default, alias = "total_observations")]
    pub total_count: u64,
    #[serde(default = "GateThresholdStats::default_ema_pass_rate")]
    pub ema_pass_rate: f64,
    /// Fields that roko-acp's `AdaptiveThresholds` keeps for the rung (its
    /// pass streak, CUSUM and poisoning-defense state), carried through a
    /// load and save unchanged (bug-35c901).
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl GateThresholdStats {
    const fn default_ema_pass_rate() -> f64 {
        0.5
    }
}

impl Default for GateThresholdStats {
    fn default() -> Self {
        Self {
            pass_count: 0,
            total_count: 0,
            ema_pass_rate: Self::default_ema_pass_rate(),
            extra: serde_json::Map::new(),
        }
    }
}

/// Persisted adaptive gate thresholds loaded at runner startup.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct GateThresholds {
    #[serde(default)]
    pub rungs: HashMap<u32, GateThresholdStats>,
    /// Fields that roko-acp's `AdaptiveThresholds` keeps in the same file
    /// (its CUSUM settings and SPC detectors), carried through a load and
    /// save unchanged (bug-35c901).
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Per-rung conservative EMA priors used when no observations have been
/// recorded for a rung.  Higher = gate is expected to pass easily;
/// lower = gate is expected to need more retries.
///
/// Indices correspond to the canonical `roko_gate::rung_selector::Rung` enum:
///  0 = Compile, 1 = Lint, 2 = Test, 3 = Symbol,
///  4 = GeneratedTest, 5 = PropertyTest, 6 = Integration
const RUNG_DEFAULT_EMA: [(u32, f64); 7] = [
    (0, 0.85), // Compile — code usually compiles on first attempt
    (1, 0.75), // Lint — clippy warnings are common early in a run
    (2, 0.70), // Test — tests occasionally fail; leave room to learn
    (3, 0.80), // Symbol — symbol manifests are generally stable
    (4, 0.70), // GeneratedTest — generated tests are unpredictable initially
    (5, 0.90), // PropertyTest / fact-check — conservative; rare failures
    (6, 0.70), // Integration / LLM-judge — judge results vary by model
];

impl GateThresholds {
    fn load(path: &Path) -> Result<Self> {
        let file = fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
        serde_json::from_reader(file).with_context(|| format!("parsing {}", path.display()))
    }

    /// Audit #80: Ensure all 7 canonical gate rungs have an entry so that
    /// external readers (TUI, serve, `roko learn gates`) always see a full
    /// picture rather than only the rungs observed during the most recent run.
    ///
    /// This is a **fill-in** operation: rungs that already have observations
    /// are never overwritten.  The conservative priors are used only for rungs
    /// with `total_count == 0`, matching the same guard used by
    /// `GateThresholds::apply_profile`.
    pub fn fill_default_rungs(&mut self) {
        for (rung, prior) in RUNG_DEFAULT_EMA {
            let stats = self
                .rungs
                .entry(rung)
                .or_insert_with(|| GateThresholdStats {
                    ema_pass_rate: prior,
                    ..GateThresholdStats::default()
                });
            // Only update the EMA when this rung truly has no observations.
            // Never clobber learned data.
            if stats.total_count == 0 {
                stats.ema_pass_rate = prior;
            }
        }
    }

    /// Sum of `total_count` across all observed rungs.
    pub fn total_observations(&self) -> u64 {
        self.rungs.values().map(|s| s.total_count).sum()
    }

    /// Fold one gate outcome into `rung`'s pass-rate EMA with the default
    /// `[gates] ema_alpha`. Graph runs pass the configured one
    /// ([`Self::observe_with_alpha`]).
    #[cfg(test)]
    pub(crate) fn observe(&mut self, rung: u32, passed: bool) {
        let alpha = roko_core::config::GatesConfig::default().ema_alpha;
        self.observe_with_alpha(rung, passed, alpha);
    }

    /// Fold one gate outcome into `rung`'s pass-rate EMA with smoothing
    /// factor `alpha`, `[gates] ema_alpha` on Graph runs (gap-7a3527). A
    /// rung's first observation replaces its prior.
    pub(crate) fn observe_with_alpha(&mut self, rung: u32, passed: bool, alpha: f64) {
        let stats = self.rungs.entry(rung).or_default();
        let value = if passed { 1.0 } else { 0.0 };

        if stats.total_count == 0 {
            stats.ema_pass_rate = value;
        } else {
            stats.ema_pass_rate = alpha.mul_add(value, (1.0 - alpha) * stats.ema_pass_rate);
        }

        stats.total_count += 1;
        if passed {
            stats.pass_count += 1;
        }
    }

    /// P1-08: Observe a prediction residual (predicted - actual pass rate).
    ///
    /// When oracles systematically overestimate task success, the absolute
    /// residual tightens the gate threshold for the corresponding rung.
    /// Uses a softer alpha (0.05) to avoid over-reacting to single
    /// observations. Graph verify runs feed it through
    /// [`Self::observe_verify_steps`].
    pub(crate) fn observe_residual(&mut self, rung: u32, residual: f64) {
        let stats = self.rungs.entry(rung).or_default();
        let abs_residual = residual.abs().clamp(0.0, 1.0);
        const RESIDUAL_ALPHA: f64 = 0.05;
        if stats.total_count > 0 {
            let adjustment = RESIDUAL_ALPHA * abs_residual;
            stats.ema_pass_rate = (stats.ema_pass_rate - adjustment).clamp(0.0, 1.0);
        }
    }

    /// Feed one Graph verify sequence, as `(phase, passed)` per step, into
    /// the thresholds: each step whose phase names a canonical rung
    /// ([`roko_gate::rung_for_verify_phase`], gap-e2d2e5) updates
    /// that rung's EMA with smoothing factor `ema_alpha`. A test-rung step
    /// also feeds [`Self::observe_residual`] with how far the CodingOracle's
    /// test pass-rate forecast for the attempt missed, when that forecast
    /// (`(predicted, confidence)`, taken before the steps ran, so it never
    /// saw them) is confident enough to act on. Returns the `(rung,
    /// residual)` pairs observed.
    pub(crate) fn observe_verify_steps(
        &mut self,
        step_outcomes: &[(String, bool)],
        test_pass_forecast: Option<(f64, f64)>,
        ema_alpha: f64,
    ) -> Vec<(u32, f64)> {
        /// The CodingOracle's own bar for acting on its forecast.
        const MIN_FORECAST_CONFIDENCE: f64 = 0.1;
        let test_rung = roko_gate::Rung::Test.as_index();
        let forecast = test_pass_forecast
            .filter(|(predicted, confidence)| {
                predicted.is_finite() && *confidence > MIN_FORECAST_CONFIDENCE
            })
            .map(|(predicted, _)| predicted);
        let mut residuals = Vec::new();
        for (phase, passed) in step_outcomes {
            // The registry the gate pipeline uses, with the phase names plans
            // give a test suite (gap-e2d2e5).
            let Some(rung) = roko_gate::rung_for_verify_phase(phase).map(|rung| rung.as_index())
            else {
                continue;
            };
            self.observe_with_alpha(rung, *passed, ema_alpha);
            if let Some(predicted) = forecast.filter(|_| rung == test_rung) {
                let residual = predicted - if *passed { 1.0 } else { 0.0 };
                self.observe_residual(rung, residual);
                residuals.push((rung, residual));
            }
        }
        residuals
    }

    /// P1-10: Apply a domain-specific threshold profile.
    ///
    /// Sets rung priors from the profile when the rung has no prior
    /// observations, giving domain-appropriate initial expectations. Graph
    /// verify runs apply their task's profile before observing. A rung's
    /// first observation replaces its prior ([`Self::observe_with_alpha`]).
    pub(crate) fn apply_profile(
        &mut self,
        profile: &roko_gate::adaptive_threshold::ThresholdProfile,
    ) {
        for (&rung, &prior) in &profile.rung_priors {
            let stats = self.rungs.entry(rung).or_default();
            // Only override the EMA if the rung has zero observations so
            // we don't clobber learned state.
            if stats.total_count == 0 {
                stats.ema_pass_rate = prior.clamp(0.0, 1.0);
            }
        }
    }

    /// P1-12: Check whether a rung should be skipped based on its pass
    /// streak, modulated by the temperament.
    ///
    /// - Conservative: never skip.
    /// - Balanced / Exploratory: skip if consecutive passes exceed
    ///   `SKIP_STREAK_THRESHOLD` (20, matching `AdaptiveThresholds`).
    /// - Aggressive: skip at half the threshold (10).
    ///
    /// Advisory only: Graph verify runs log what it would skip and run every
    /// step.
    pub(crate) fn should_skip_rung_for_temperament(
        &self,
        _rung: u32,
        temperament: roko_core::Temperament,
    ) -> bool {
        // The persist-layer GateThresholdStats does not track
        // consecutive_passes (it only stores ema_pass_rate and counts).
        // Without a pass streak counter, we approximate using the EMA:
        // a very high EMA (>0.95) with many observations suggests the
        // rung consistently passes.
        let Some(stats) = self.rungs.get(&_rung) else {
            return false;
        };
        match temperament {
            roko_core::Temperament::Conservative => false,
            roko_core::Temperament::Balanced | roko_core::Temperament::Exploratory => {
                stats.total_count >= 20 && stats.ema_pass_rate > 0.95
            }
            roko_core::Temperament::Aggressive => {
                stats.total_count >= 10 && stats.ema_pass_rate > 0.90
            }
        }
    }

    pub(crate) fn save(&self, path: &Path) -> Result<()> {
        let json =
            serde_json::to_string_pretty(self).context("serializing adaptive gate thresholds")?;
        atomic_write(path, json.as_bytes())
    }

    /// P2-LRN-6 Loop 1: Load thresholds from disk (or return defaults if the
    /// file does not exist yet). Always calls `fill_default_rungs` so all 7
    /// canonical rungs are present regardless of prior observation coverage.
    pub(crate) fn load_or_default(path: &Path) -> Result<Self> {
        let mut thresholds = match Self::load(path) {
            Ok(t) => t,
            Err(err)
                if err.chain().any(|e| {
                    e.downcast_ref::<std::io::Error>()
                        .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
                }) =>
            {
                tracing::debug!(
                    path = %path.display(),
                    "gate-thresholds.json not found; starting from defaults"
                );
                Self::default()
            }
            Err(err) => return Err(err),
        };
        thresholds.fill_default_rungs();
        Ok(thresholds)
    }

    /// Update the thresholds at `path` in one read-modify-write under the
    /// file's sibling lock: load them (defaults when the file is missing,
    /// every canonical rung filled in, as [`Self::load_or_default`] does),
    /// apply `update`, and save them when it changed them. Updates that run
    /// at once, from a run's parallel tasks or another roko process in the
    /// workspace, each build on the one before, so none is lost
    /// (bug-e0f472). A file that cannot be read is an error and is left as
    /// it is. Returns the thresholds as saved and what `update` returned.
    pub(crate) fn update_locked<R>(
        path: &Path,
        update: impl FnOnce(&mut Self) -> R,
    ) -> Result<(Self, R)> {
        roko_fs::with_locked_json_transaction::<Self, _, std::io::Error, _>(path, |thresholds| {
            thresholds.fill_default_rungs();
            let result = update(thresholds);
            Ok((thresholds.clone(), result))
        })
        .with_context(|| format!("updating {}", path.display()))
    }
}

/// Load persisted gate thresholds from disk, or create a fresh default set.
///
/// Audit #80: always calls [`GateThresholds::fill_default_rungs`] after
/// loading so that all 7 canonical rungs are present regardless of which
/// rungs have been exercised in past runs.  If the file does not exist yet
/// (fresh workspace), a fully defaulted set is returned.
pub fn load_gate_thresholds(paths: &PersistPaths) -> Result<GateThresholds> {
    GateThresholds::load_or_default(&paths.gate_thresholds_json)
}

/// Atomically write the adaptive gate thresholds to the standalone
/// `.roko/learn/gate-thresholds.json` file.
///
/// This is the canonical path read by serve, TUI, and ACP. The runner
/// embeds the thresholds inside `state-snapshot.json` for resume, but
/// the standalone file is what external readers depend on.
pub fn save_gate_thresholds(paths: &PersistPaths, thresholds: &GateThresholds) -> Result<()> {
    thresholds.save(&paths.gate_thresholds_json)
}

/// Atomically write `content` to `path` via a `.tmp` sibling.
pub fn atomic_write(path: &Path, content: &[u8]) -> Result<()> {
    roko_fs::atomic_write_bytes(path, content)
        .with_context(|| format!("atomically writing {}", path.display()))
}

/// Append a JSON line to a JSONL file.
pub fn append_jsonl(path: &Path, value: &impl Serialize) -> Result<()> {
    let line = serialized_jsonl(value)?;

    // Use the canonical E47 append/rotation boundary. This coordinates with
    // StateHub compaction and lifecycle rotation through the sibling advisory
    // lock, so an event cannot be lost during rename-and-recreate. Runtime
    // config overrides are also applied by the plan lifecycle; this per-append
    // safety valve uses the one canonical ResourcesConfig default.
    let max_mb = roko_core::config::ResourcesConfig::default().log_rotation_max_mb;
    roko_fs::log_rotation::append_jsonl_line_sync(path, &line, max_mb)
        .with_context(|| format!("appending to {}", path.display()))?;
    Ok(())
}

/// Append replayable high-frequency JSONL without an fsync per record.
/// Durable lifecycle/usage/terminal events must continue to use
/// [`append_jsonl`].
pub fn append_jsonl_relaxed(path: &Path, value: &impl Serialize) -> Result<()> {
    let line = serialized_jsonl(value)?;
    let max_mb = roko_core::config::ResourcesConfig::default().log_rotation_max_mb;
    roko_fs::log_rotation::append_jsonl_line_relaxed_sync(path, &line, max_mb)
        .with_context(|| format!("appending relaxed record to {}", path.display()))?;
    Ok(())
}

fn serialized_jsonl(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut line = serde_json::to_vec(value).context("serializing JSONL value")?;
    line.push(b'\n');
    Ok(line)
}

/// Durability class used by the authoritative global runner event log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventDurability {
    /// Flush and sync the global record at the canonical rotation boundary.
    Durable,
    /// Append without an immediate data sync for replayable output deltas.
    Relaxed,
}

const MAX_RUN_INDEX_WRITERS: usize = 32;
const RUN_INDEX_BUFFER_BYTES: usize = 64 * 1024;

#[derive(Default)]
struct RunIndexWriterCache {
    writers: HashMap<PathBuf, BufWriter<File>>,
}

fn run_index_writers() -> &'static Mutex<RunIndexWriterCache> {
    static CACHE: OnceLock<Mutex<RunIndexWriterCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(RunIndexWriterCache::default()))
}

/// Append one runner-owned event to the authoritative global log and its
/// derived per-run read index.
///
/// The global append retains the caller's existing durability class. The
/// derived append reuses a bounded 64 KiB buffered writer and is non-fatal, so
/// streaming agent deltas do not acquire a second rotation lock/open/flush on
/// every chunk. Callers request an index flush only at lifecycle boundaries.
pub fn append_run_scoped_event(
    paths: &PersistPaths,
    run_id: &str,
    value: &impl Serialize,
    durability: EventDurability,
    flush_index: bool,
) -> Result<()> {
    let line = serialized_jsonl(value)?;
    let max_mb = roko_core::config::ResourcesConfig::default().log_rotation_max_mb;
    match durability {
        EventDurability::Durable => {
            roko_fs::log_rotation::append_jsonl_line_sync(&paths.events_jsonl, &line, max_mb)
                .with_context(|| format!("appending to {}", paths.events_jsonl.display()))?;
        }
        EventDurability::Relaxed => {
            roko_fs::log_rotation::append_jsonl_line_relaxed_sync(
                &paths.events_jsonl,
                &line,
                max_mb,
            )
            .with_context(|| {
                format!(
                    "appending relaxed record to {}",
                    paths.events_jsonl.display()
                )
            })?;
        }
    }

    if let Err(error) = append_buffered_run_index(&paths.events_jsonl, run_id, &line, flush_index) {
        tracing::warn!(
            %run_id,
            %error,
            "failed to append buffered derived per-run event index",
        );
    }
    Ok(())
}

/// Append one event to the derived per-run index only, for an event the
/// global log gets from another writer: a state hub that persists its own
/// events (`StateHub::persists_events`).
pub fn append_run_index_event(
    paths: &PersistPaths,
    run_id: &str,
    value: &impl Serialize,
    flush_index: bool,
) -> Result<()> {
    let line = serialized_jsonl(value)?;
    append_buffered_run_index(&paths.events_jsonl, run_id, &line, flush_index)
}

/// Flush what is buffered of the run `run_id`'s derived index, as a run's
/// writer does when the run ends.
pub fn flush_run_index(paths: &PersistPaths, run_id: &str) -> Result<()> {
    let run_path = roko_fs::run_index::run_index_path(&paths.events_jsonl, run_id)
        .map_err(anyhow::Error::msg)?;
    let mut cache = run_index_writers()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(writer) = cache.writers.get_mut(&run_path) {
        writer
            .flush()
            .with_context(|| format!("flushing run index {}", run_path.display()))?;
    }
    Ok(())
}

fn append_buffered_run_index(
    global_path: &Path,
    run_id: &str,
    line: &[u8],
    flush: bool,
) -> Result<()> {
    let run_path =
        roko_fs::run_index::run_index_path(global_path, run_id).map_err(anyhow::Error::msg)?;
    let mut cache = run_index_writers()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !cache.writers.contains_key(&run_path) && cache.writers.len() >= MAX_RUN_INDEX_WRITERS {
        for writer in cache.writers.values_mut() {
            let _ = writer.flush();
        }
        cache.writers.clear();
    }
    if !cache.writers.contains_key(&run_path) {
        let (opened_path, file) = roko_fs::run_index::open_run_index_append(global_path, run_id)
            .with_context(|| format!("opening run index {}", run_path.display()))?;
        debug_assert_eq!(opened_path, run_path);
        cache.writers.insert(
            run_path.clone(),
            BufWriter::with_capacity(RUN_INDEX_BUFFER_BYTES, file),
        );
    }
    if let Some(writer) = cache.writers.get_mut(&run_path) {
        // The per-run index is a second copy of the event log, so it gets the
        // redaction the global log's writer applies (roko_fs::log_rotation):
        // agent output can quote a provider key.
        let scrubbed = match std::str::from_utf8(line).map(roko_core::obs::scrub_secrets_in_jsonl) {
            Ok(std::borrow::Cow::Owned(text)) => std::borrow::Cow::Owned(text.into_bytes()),
            _ => std::borrow::Cow::Borrowed(line),
        };
        writer
            .write_all(&scrubbed)
            .with_context(|| format!("buffering run index {}", run_path.display()))?;
        if flush {
            writer
                .flush()
                .with_context(|| format!("flushing run index {}", run_path.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persist_paths_creates_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = PersistPaths::from_workdir(tmp.path()).unwrap();
        assert!(paths.executor_json.parent().unwrap().is_dir());
        assert!(paths.efficiency_jsonl.parent().unwrap().is_dir());
        assert!(paths.agent_pids_json.parent().unwrap().is_dir());
    }

    /// bug-02f151: a plan run makes a `.roko` that others can write private
    /// before it writes, so its events reach the per-run index serve reads.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn persist_paths_make_a_shared_roko_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let roko = tmp.path().join(".roko");
        fs::create_dir(&roko).unwrap();
        fs::set_permissions(&roko, fs::Permissions::from_mode(0o775)).unwrap();

        let paths = PersistPaths::from_workdir(tmp.path()).unwrap();
        append_run_index_event(
            &paths,
            "run-1",
            &serde_json::json!({"type": "run_started"}),
            true,
        )
        .expect("the run's index is written");

        let mode = fs::metadata(&roko).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode, 0o700);
        let index = roko_fs::run_index::run_index_path(&paths.events_jsonl, "run-1").unwrap();
        assert!(fs::read_to_string(index).unwrap().contains("run_started"));
    }

    #[test]
    fn atomic_write_creates_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.json");
        atomic_write(&path, b"hello").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "hello");
    }

    #[test]
    fn append_jsonl_multiple_values() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("log.jsonl");
        append_jsonl(&path, &serde_json::json!({"a": 1})).unwrap();
        append_jsonl(&path, &serde_json::json!({"b": 2})).unwrap();

        let content = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn total_observations_sums_all_rungs() {
        let mut gt = GateThresholds::default();
        gt.observe(1, true);
        gt.observe(1, false);
        gt.observe(2, true);
        assert_eq!(gt.total_observations(), 3);

        gt.observe(3, false);
        gt.observe(3, true);
        assert_eq!(gt.total_observations(), 5);
    }

    /// Audit #80: `fill_default_rungs` must populate all 7 canonical rung
    /// indices with conservative EMA priors for rungs that have no
    /// observations, without overwriting rungs that already have data.
    #[test]
    fn fill_default_rungs_populates_all_seven_rungs() {
        let mut gt = GateThresholds::default();
        assert!(
            gt.rungs.is_empty(),
            "fresh GateThresholds should have no rungs"
        );

        gt.fill_default_rungs();

        // All 7 canonical rungs must be present.
        for rung_idx in 0u32..7 {
            assert!(
                gt.rungs.contains_key(&rung_idx),
                "rung {rung_idx} must be present after fill_default_rungs"
            );
            let stats = &gt.rungs[&rung_idx];
            assert_eq!(
                stats.total_count, 0,
                "default rung {rung_idx} must have 0 observations"
            );
            assert!(
                stats.ema_pass_rate > 0.0 && stats.ema_pass_rate <= 1.0,
                "default rung {rung_idx} EMA must be in (0, 1]"
            );
        }
    }

    /// Audit #80: `fill_default_rungs` must not clobber rungs that already
    /// have observed data.
    #[test]
    fn fill_default_rungs_preserves_existing_observations() {
        let mut gt = GateThresholds::default();
        // Record 5 successes on rung 0 (Compile).
        for _ in 0..5 {
            gt.observe(0, true);
        }
        let original_stats = gt.rungs[&0].clone();

        gt.fill_default_rungs();

        // Rung 0 must keep its learned EMA and count.
        let after_stats = &gt.rungs[&0];
        assert_eq!(after_stats.total_count, original_stats.total_count);
        assert_eq!(after_stats.pass_count, original_stats.pass_count);
        assert_eq!(after_stats.ema_pass_rate, original_stats.ema_pass_rate);

        // All other rungs must have been filled with defaults.
        for rung_idx in 1u32..7 {
            assert!(gt.rungs.contains_key(&rung_idx));
            assert_eq!(gt.rungs[&rung_idx].total_count, 0);
        }
    }

    /// bug-e0f472: verify runs that update gate-thresholds.json at once each
    /// read what the others saved, so every observation reaches the EMA.
    #[test]
    fn concurrent_verify_updates_keep_every_gate_observation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("learn").join("gate-thresholds.json");
        let updates: Vec<_> = (0..16_u32)
            .map(|index| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let steps = [("test".to_string(), index % 2 == 0)];
                    GateThresholds::update_locked(&path, |thresholds| {
                        thresholds.observe_verify_steps(&steps, None, 0.1)
                    })
                    .expect("locked update");
                })
            })
            .collect();
        for update in updates {
            update.join().expect("update thread");
        }

        let thresholds = GateThresholds::load_or_default(&path).expect("load thresholds");
        let test = &thresholds.rungs[&2];
        assert_eq!(test.total_count, 16, "{thresholds:?}");
        assert_eq!(test.pass_count, 8, "{thresholds:?}");
        assert_eq!(
            thresholds.rungs.len(),
            7,
            "every canonical rung is filled in"
        );
    }

    /// bug-35c901: a gate-thresholds.json roko-acp wrote keeps the fields
    /// only `AdaptiveThresholds` knows (pass streaks, CUSUM state, SPC
    /// detectors) when a Graph run updates it, and roko-acp reads them back.
    #[test]
    fn gate_thresholds_schema_keeps_acp_fields() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("gate-thresholds.json");
        let mut acp = roko_gate::AdaptiveThresholds::default();
        for _ in 0..3 {
            acp.observe(0, true);
        }
        acp.save(&path).expect("acp thresholds");
        let read = |path: &Path| -> serde_json::Value {
            serde_json::from_str(&fs::read_to_string(path).expect("thresholds")).expect("json")
        };
        let before = read(&path);

        GateThresholds::update_locked(&path, |thresholds| thresholds.observe(0, false))
            .expect("graph update");

        let after = read(&path);
        for key in before.as_object().expect("thresholds").keys() {
            assert!(after.get(key).is_some(), "{key} was dropped: {after}");
        }
        // The Graph path names the count `total_count`, which roko-acp reads.
        let rung_keys = before["rungs"]["0"].as_object().expect("rung 0").keys();
        for key in rung_keys.filter(|key| *key != "total_observations") {
            assert!(
                after["rungs"]["0"].get(key).is_some(),
                "rung field {key} was dropped: {after}"
            );
        }
        let acp = roko_gate::AdaptiveThresholds::load(&path).expect("roko-acp reads it");
        let rung = acp.rung_stats(0).expect("rung 0");
        assert_eq!(rung.total_observations, 4);
        assert_eq!(rung.consecutive_passes, 3);
    }

    /// Audit #80: `load_gate_thresholds` on a fresh workspace (no file)
    /// must not error and must return a set that covers all 7 canonical rungs.
    #[test]
    fn load_gate_thresholds_missing_file_returns_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = PersistPaths::from_workdir(tmp.path()).unwrap();

        // File does not exist — must succeed.
        let thresholds = load_gate_thresholds(&paths)
            .expect("load_gate_thresholds must not error on missing file");

        assert_eq!(
            thresholds.rungs.len(),
            7,
            "missing file must produce 7 default rungs"
        );
        for rung_idx in 0u32..7 {
            assert!(thresholds.rungs.contains_key(&rung_idx));
        }
    }

    /// Audit #80: `load_gate_thresholds` on a file with only 3 rungs
    /// must fill in the remaining 4 without clobbering the existing data.
    #[test]
    fn load_gate_thresholds_partial_file_fills_missing_rungs() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = PersistPaths::from_workdir(tmp.path()).unwrap();

        // Write a partial file covering only rungs 0, 1, 2.
        let mut partial = GateThresholds::default();
        partial.observe(0, true);
        partial.observe(1, false);
        partial.observe(2, true);
        save_gate_thresholds(&paths, &partial).unwrap();

        let loaded = load_gate_thresholds(&paths).unwrap();
        assert_eq!(loaded.rungs.len(), 7, "must have 7 rungs after fill");

        // Rungs 0, 1, 2 must keep their observation counts.
        assert_eq!(loaded.rungs[&0].total_count, 1);
        assert_eq!(loaded.rungs[&1].total_count, 1);
        assert_eq!(loaded.rungs[&2].total_count, 1);

        // Rungs 3-6 must be defaults.
        for rung_idx in 3u32..7 {
            assert_eq!(
                loaded.rungs[&rung_idx].total_count, 0,
                "rung {rung_idx} must be a default with 0 observations"
            );
        }
    }

    /// P2-LRN-6 Loop 1: `load_or_default` returns defaults when the file is
    /// missing, and correctly restores existing observations after a round-trip.
    #[test]
    fn p2_lrn6_loop1_load_or_default_and_ema_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let gt_path = tmp.path().join("gate-thresholds.json");

        // Missing file → defaults with all 7 rungs filled.
        let fresh = GateThresholds::load_or_default(&gt_path).unwrap();
        assert_eq!(fresh.rungs.len(), 7, "defaults must cover all 7 rungs");
        for rung_idx in 0u32..7 {
            assert_eq!(
                fresh.rungs[&rung_idx].total_count, 0,
                "fresh defaults must have 0 observations for rung {rung_idx}"
            );
        }

        // Observe compile (rung 0) passing and lint (rung 1) failing.
        let mut gt = GateThresholds::load_or_default(&gt_path).unwrap();
        gt.observe(0, true); // compile pass
        gt.observe(1, false); // lint fail
        gt.save(&gt_path).unwrap();

        // Reload confirms the EMA was updated and persisted.
        let reloaded = GateThresholds::load_or_default(&gt_path).unwrap();
        assert_eq!(
            reloaded.rungs[&0].total_count, 1,
            "compile rung must have 1 observation"
        );
        assert_eq!(
            reloaded.rungs[&0].pass_count, 1,
            "compile rung pass_count must be 1"
        );
        assert_eq!(
            reloaded.rungs[&1].total_count, 1,
            "lint rung must have 1 observation"
        );
        assert_eq!(
            reloaded.rungs[&1].pass_count, 0,
            "lint rung pass_count must be 0 (it failed)"
        );
        // The compile rung EMA should be 1.0 (first observation is the value).
        assert!(
            (reloaded.rungs[&0].ema_pass_rate - 1.0).abs() < 1e-9,
            "compile EMA should be 1.0 after one passing observation"
        );
        // The lint rung EMA should be 0.0 (first observation is the value).
        assert!(
            reloaded.rungs[&1].ema_pass_rate.abs() < 1e-9,
            "lint EMA should be 0.0 after one failing observation"
        );
    }

    #[test]
    fn verify_steps_feed_rung_emas_and_test_rung_forecast_residuals() {
        let mut thresholds = GateThresholds::default();
        for _ in 0..10 {
            thresholds.observe(2, true);
        }
        let steps = [
            ("compile".to_string(), true),
            ("structural".to_string(), true),
            ("test".to_string(), false),
        ];

        // The oracle forecast a 0.8 pass rate; the test step failed.
        let residuals = thresholds.observe_verify_steps(&steps, Some((0.8, 0.5)), 0.1);
        assert_eq!(residuals.len(), 1);
        assert_eq!(residuals[0].0, 2);
        assert!((residuals[0].1 - 0.8).abs() < 1e-9);
        assert_eq!(thresholds.rungs[&0].total_count, 1);
        assert!(
            !thresholds.rungs.contains_key(&5),
            "a phase outside the canonical rungs updates nothing"
        );
        let test = &thresholds.rungs[&2];
        assert_eq!((test.pass_count, test.total_count), (10, 11));
        // observe: 0.9 * 1.0 = 0.9; residual: 0.9 - 0.05 * 0.8 = 0.86.
        assert!((test.ema_pass_rate - 0.86).abs() < 1e-9, "{test:?}");

        // Without a confident forecast only the EMA moves.
        let mut unforecast = GateThresholds::default();
        assert!(
            unforecast
                .observe_verify_steps(&steps, Some((0.8, 0.1)), 0.1)
                .is_empty()
        );
        assert!(
            unforecast
                .observe_verify_steps(&steps, None, 0.1)
                .is_empty()
        );
        assert_eq!(unforecast.rungs[&2].total_count, 2);
    }

    /// gap-e2d2e5: a verify step whose phase is `acceptance`, as the
    /// showcase plans name the steps that run their unit tests, moves the
    /// test rung's EMA; a custom check such as `structural` still moves none.
    #[test]
    fn verify_step_named_acceptance_moves_the_test_rung() {
        let mut thresholds = GateThresholds::default();
        let steps = [
            ("acceptance".to_string(), true),
            ("structural".to_string(), false),
        ];

        thresholds.observe_verify_steps(&steps, None, 0.1);
        thresholds.observe_verify_steps(&[("unit_test".to_string(), false)], None, 0.1);

        let test = &thresholds.rungs[&2];
        assert_eq!((test.pass_count, test.total_count), (1, 2), "{test:?}");
        // The first observation is the value: 1.0, then 0.9 * 1.0 = 0.9.
        assert!((test.ema_pass_rate - 0.9).abs() < 1e-9, "{test:?}");
        assert_eq!(thresholds.rungs.len(), 1, "{:?}", thresholds.rungs);
    }
}

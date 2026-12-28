//! The checkpoint's commit protocol (gap-dc1d16): one [`super::CheckpointCommits`] per open
//! checkpoint file, shared by the run's Activity recorder, its plan budget's cost ledger and its
//! own manifest writes, serialises their commits. Each commit writes the manifest last, atomically,
//! naming the next generation, which holds the Activity log's committed length and BLAKE3 hash and
//! the plan's cost.
//!
//! The manifest is replaced through [`roko_core::io::atomic_write_bytes`], which syncs the new
//! file and its directory, so a power loss leaves the old generation or the new one, never an
//! empty `checkpoint.json` that a resume cannot read (bug-4026d8).
//!
//! What a failed write leaves differs by what changed. The changes the manifest carries itself
//! (a run's manifest, an `interrupted` mark) take effect only once a write lands: a failed one
//! leaves [`CommitState::manifest`] as last committed, so the next attempt writes them again.
//! What [`CommitState::committed`] counts stays counted: an Activity record's bytes are in the
//! log already, so the next generation must name them, and spend once made stays spent. A
//! raised plan ceiling is a decision, not a count: it takes effect only once its write lands, so
//! a raise the operator was told failed is never written by a later commit (bug-f61fca).

use super::*;

pub(super) fn open_commits()
-> std::sync::MutexGuard<'static, BTreeMap<PathBuf, Weak<CheckpointCommits>>> {
    OPEN_COMMITS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl CheckpointCommits {
    /// Open the commit point of the checkpoint whose manifest is `path`, as
    /// last committed in `manifest`, with `committed` and `activity_hash` for
    /// the Activity log's committed prefix.
    pub(super) fn open(
        path: PathBuf,
        manifest: GraphCheckpointManifest,
        committed: CommittedGeneration,
        activity_hash: blake3::Hasher,
    ) -> Arc<Self> {
        let commits = Arc::new(Self {
            path: path.clone(),
            state: parking_lot::Mutex::new(CommitState {
                manifest,
                committed,
                activity_hash,
            }),
        });
        let mut open = open_commits();
        open.retain(|_, weak| weak.strong_count() > 0);
        open.insert(path, Arc::downgrade(&commits));
        commits
    }

    /// What the last commit committed.
    pub(super) fn committed(&self) -> CommittedGeneration {
        self.state.lock().committed.clone()
    }

    /// Commit `manifest`, the run's own copy, as the next generation, and
    /// bring the copy's generation fields up to date. A failed write leaves
    /// the copy as it was.
    pub(super) fn commit_manifest(&self, manifest: &mut GraphCheckpointManifest) -> Result<()> {
        let mut guard = self.state.lock();
        let state = &mut *guard;
        self.write(state, manifest.clone())?;
        manifest.clone_from(&state.manifest);
        Ok(())
    }

    /// Commit a record the Activity recorder appended and synced. The record
    /// is counted even when the write fails: its bytes are in the log, so
    /// the next generation commits it.
    pub(super) fn commit_record(&self, record: &[u8]) -> Result<()> {
        let mut guard = self.state.lock();
        let state = &mut *guard;
        state.activity_hash.update(record);
        state.committed.activity_bytes += record.len() as u64;
        state.committed.activity_blake3 = state.activity_hash.finalize().to_hex().to_string();
        let manifest = state.manifest.clone();
        self.write(state, manifest)
    }

    /// Commit the plan's cost: its spend, reservation, holds and raised
    /// ceiling. A failed write keeps the spend, reservation and holds
    /// counted and the ceiling as last committed (see the module docs).
    pub(super) fn commit_cost(&self, cost: CommittedCost) -> Result<()> {
        let mut guard = self.state.lock();
        let state = &mut *guard;
        state.committed.spent_micro_usd = cost.spent_micro_usd;
        state.committed.reserved_micro_usd = cost.reserved_micro_usd;
        state.committed.holds = cost.holds;
        let ceiling = std::mem::replace(
            &mut state.committed.raised_ceiling_micro_usd,
            cost.raised_ceiling_micro_usd,
        );
        let manifest = state.manifest.clone();
        let written = self.write(state, manifest);
        if written.is_err() {
            state.committed.raised_ceiling_micro_usd = ceiling;
        }
        written
    }

    /// Mark the checkpoint `interrupted` by the stop request `by` if it still
    /// reads `running`, as the next generation. Returns whether it was
    /// marked. A mark whose write fails leaves the checkpoint `running`, so
    /// the next call writes it again.
    pub(super) fn mark_interrupted(&self, by: &str) -> Result<bool> {
        let mut guard = self.state.lock();
        let state = &mut *guard;
        if state.manifest.status != GraphCheckpointStatus::Running {
            return Ok(false);
        }
        let mut manifest = state.manifest.clone();
        manifest.status = GraphCheckpointStatus::Interrupted;
        set_stop_cause(&mut manifest, Some(by))?;
        self.write(state, manifest)?;
        Ok(true)
    }

    /// Write `manifest` as the next generation, which holds the plan's cost:
    /// it names no cost ledger from now on (schema v5). It becomes the
    /// manifest as last committed only once it is on disk.
    pub(super) fn write(
        &self,
        state: &mut CommitState,
        mut manifest: GraphCheckpointManifest,
    ) -> Result<()> {
        manifest.schema_version = CHECKPOINT_SCHEMA_VERSION;
        manifest.cost_ledger.clear();
        manifest.generation = state.manifest.generation + 1;
        manifest.committed = Some(state.committed.clone());
        manifest.updated_at_ms = unix_ms();
        write_manifest_atomic(&self.path, &manifest)?;
        state.manifest = manifest;
        Ok(())
    }
}

/// A recorder commit hook that commits each record at `commits`.
pub(super) fn commit_hook(
    commits: &Arc<CheckpointCommits>,
) -> impl Fn(&[u8]) -> std::io::Result<()> + Send + Sync + 'static {
    let commits = Arc::clone(commits);
    move |record: &[u8]| {
        commits
            .commit_record(record)
            .map_err(|error| std::io::Error::other(format!("{error:#}")))
    }
}

/// Replace the manifest at `path` with `manifest`, durably: the file and its
/// directory are synced (bug-4026d8; see the module docs).
pub(super) fn write_manifest_atomic(path: &Path, manifest: &GraphCheckpointManifest) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(manifest).context("serialize Graph checkpoint")?;
    roko_core::io::atomic_write_bytes(path, &bytes)
        .with_context(|| format!("commit Graph checkpoint {}", path.display()))
}

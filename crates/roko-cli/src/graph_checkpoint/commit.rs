//! The checkpoint's commit protocol (gap-dc1d16): one [`super::CheckpointCommits`] per open
//! checkpoint file, shared by the run's Activity recorder, its plan budget's cost ledger and its
//! own manifest writes, serialises their commits. Each commit writes the manifest last, atomically,
//! naming the next generation, which holds the Activity log's committed length and BLAKE3 hash and
//! the plan's cost.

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
    /// bring the copy's generation fields up to date.
    pub(super) fn commit_manifest(&self, manifest: &mut GraphCheckpointManifest) -> Result<()> {
        let mut guard = self.state.lock();
        let state = &mut *guard;
        let generation = state.manifest.generation;
        state.manifest.clone_from(manifest);
        state.manifest.generation = generation;
        let written = self.write(state);
        manifest.clone_from(&state.manifest);
        written
    }

    /// Commit a record the Activity recorder appended and synced.
    pub(super) fn commit_record(&self, record: &[u8]) -> Result<()> {
        let mut guard = self.state.lock();
        let state = &mut *guard;
        state.activity_hash.update(record);
        state.committed.activity_bytes += record.len() as u64;
        state.committed.activity_blake3 = state.activity_hash.finalize().to_hex().to_string();
        self.write(state)
    }

    /// Commit the plan's cost: its spend, reservation, holds and raised
    /// ceiling.
    pub(super) fn commit_cost(&self, cost: CommittedCost) -> Result<()> {
        let mut guard = self.state.lock();
        let state = &mut *guard;
        state.committed.spent_micro_usd = cost.spent_micro_usd;
        state.committed.reserved_micro_usd = cost.reserved_micro_usd;
        state.committed.raised_ceiling_micro_usd = cost.raised_ceiling_micro_usd;
        state.committed.holds = cost.holds;
        self.write(state)
    }

    /// Mark the checkpoint `interrupted` by the stop request `by` if it still
    /// reads `running`, as the next generation. Returns whether it was
    /// marked.
    pub(super) fn mark_interrupted(&self, by: &str) -> Result<bool> {
        let mut guard = self.state.lock();
        let state = &mut *guard;
        if state.manifest.status != GraphCheckpointStatus::Running {
            return Ok(false);
        }
        state.manifest.status = GraphCheckpointStatus::Interrupted;
        set_stop_cause(&mut state.manifest, Some(by))?;
        self.write(state)?;
        Ok(true)
    }

    /// Write the manifest as the next generation, which holds the plan's
    /// cost: it names no cost ledger from now on (schema v5).
    pub(super) fn write(&self, state: &mut CommitState) -> Result<()> {
        let manifest = &mut state.manifest;
        manifest.schema_version = CHECKPOINT_SCHEMA_VERSION;
        manifest.cost_ledger.clear();
        manifest.generation += 1;
        manifest.committed = Some(state.committed.clone());
        manifest.updated_at_ms = unix_ms();
        write_manifest_atomic(&self.path, manifest)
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

pub(super) fn write_manifest_atomic(path: &Path, manifest: &GraphCheckpointManifest) -> Result<()> {
    let parent = path
        .parent()
        .context("Graph checkpoint manifest has no parent directory")?;
    std::fs::create_dir_all(parent)
        .with_context(|| format!("create Graph checkpoint directory {}", parent.display()))?;
    let temporary = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(manifest).context("serialize Graph checkpoint")?;
    std::fs::write(&temporary, bytes)
        .with_context(|| format!("write Graph checkpoint {}", temporary.display()))?;
    std::fs::rename(&temporary, path)
        .with_context(|| format!("commit Graph checkpoint {}", path.display()))
}

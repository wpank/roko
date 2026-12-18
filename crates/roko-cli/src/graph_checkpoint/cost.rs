//! The plan's cost as its checkpoint holds it: spend, reservation, holds and the raised
//! ceiling in the committed generation (schema v5), and the cost ledger (`costs.json`) older
//! checkpoints kept beside the manifest.

use super::*;

/// What settling `holds` charges, in millionths of one USD: each hold's
/// finished calls the plan's books do not hold yet, and its call in flight at
/// its estimate (bug-b7f6a8).
fn hold_charge(holds: &[CommittedHold]) -> u64 {
    holds.iter().fold(0_u64, |total, hold| {
        total
            .saturating_add(hold.unbooked_micro_usd())
            .saturating_add(hold.in_flight_micro_usd)
    })
}

impl CommittedHold {
    /// What its finished calls cost that the plan's books do not hold yet, in
    /// millionths of one USD: its spend, less the calls of the dispatches
    /// failover settled as refused.
    #[must_use]
    pub const fn unbooked_micro_usd(&self) -> u64 {
        self.spent_micro_usd.saturating_sub(self.booked_micro_usd)
    }
}

/// Read the cost ledger at `path` that `manifest`'s checkpoint, written
/// before schema v5, kept beside it, and check that it belongs to it.
fn read_cost_ledger(
    path: &Path,
    manifest: &GraphCheckpointManifest,
    graph: &GraphIdentity,
) -> Result<GraphCostLedgerState> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("read Graph cost ledger {}", path.display()))?;
    let state: GraphCostLedgerState = serde_json::from_slice(&bytes)
        .with_context(|| format!("parse Graph cost ledger {}", path.display()))?;
    validate_cost_ledger_state(&state, manifest, graph)
        .with_context(|| format!("validate Graph cost ledger {}", path.display()))?;
    Ok(state)
}

impl GraphCostLedgerCheckpoint {
    /// Restored actual spend in millionths of one USD.
    #[must_use]
    pub const fn spent_micro_usd(&self) -> u64 {
        self.spent_micro_usd
    }

    /// The plan ceiling the operator raised during the run, in millionths of
    /// one USD (backlog 2118).
    #[must_use]
    pub const fn raised_ceiling_micro_usd(&self) -> Option<u64> {
        self.raised_ceiling_micro_usd
    }

    /// Keep `ceiling_micro_usd`, the plan ceiling the operator raised to,
    /// with the latest spend, so a resume keeps it (backlog 2118). A raise
    /// that cannot be committed is not kept.
    pub(crate) fn persist_raised_ceiling(
        &mut self,
        ceiling_micro_usd: u64,
        spent_micro_usd: u64,
        reserved_micro_usd: u64,
        holds: Vec<CommittedHold>,
    ) -> Result<()> {
        let previous = self.raised_ceiling_micro_usd.replace(ceiling_micro_usd);
        let persisted = self.persist(spent_micro_usd, reserved_micro_usd, holds);
        if persisted.is_err() {
            self.raised_ceiling_micro_usd = previous;
        }
        persisted
    }

    /// Commit the latest actual spend, with the attempts in flight and what
    /// each has spent (bug-b7f6a8) and the raised ceiling, as the
    /// checkpoint's next generation (gap-dc1d16).
    pub(crate) fn persist(
        &self,
        spent_micro_usd: u64,
        reserved_micro_usd: u64,
        holds: Vec<CommittedHold>,
    ) -> Result<()> {
        match &self.commits {
            Some(commits) => commits.commit_cost(CommittedCost {
                spent_micro_usd,
                reserved_micro_usd,
                raised_ceiling_micro_usd: self.raised_ceiling_micro_usd,
                holds,
            }),
            None => Ok(()),
        }
    }

    /// Settle the holds of the attempts a stopped process left in flight
    /// (bug-b7f6a8). A resume calls this once it holds the runner lock, so
    /// no other process runs the plan: what each dead attempt's finished
    /// calls cost, less those the plan's books hold already (a dispatch
    /// failover settled as refused), and the call it had in flight at the
    /// estimate it was admitted at, become spent, and nothing stays
    /// reserved. A checkpoint that recorded no holds (one written before
    /// holds were kept) has its reservation released with its spend unknown.
    /// The settled cost is committed with the resume's first generation.
    /// `None` when nothing was held.
    pub(super) fn settle_dead_holds(&mut self) -> Option<SettledHolds> {
        if self.reserved_micro_usd == 0 && self.holds.is_empty() {
            return None;
        }
        let holds = std::mem::take(&mut self.holds);
        let charged = hold_charge(&holds);
        let settled = SettledHolds {
            spent_before_micro_usd: self.spent_micro_usd,
            released_micro_usd: self.reserved_micro_usd,
            charged_micro_usd: charged,
            spend_unknown: holds.is_empty(),
            holds,
        };
        self.spent_micro_usd = self.spent_micro_usd.saturating_add(charged);
        self.reserved_micro_usd = 0;
        Some(settled)
    }

    /// What the plan has spent with the holds the checkpoint records settled
    /// as [`Self::settle_dead_holds`] settles them, in millionths of one USD:
    /// the spend a resume carries (bug-b7f6a8).
    pub(super) fn settled_spend_micro_usd(&self) -> u64 {
        self.spent_micro_usd
            .saturating_add(hold_charge(&self.holds))
    }

    /// The cost a resume of `manifest`'s checkpoint takes: what its
    /// generation committed. A v4 checkpoint kept the raised ceiling in its
    /// cost ledger alone, so it comes from there while the ledger is there
    /// and belongs to the checkpoint; else the run caps at its configured
    /// ceiling. A checkpoint from before generations (v2, v3) takes its whole
    /// cost from its ledger, which must be there and belong to it.
    pub(super) fn load(
        paths: &GraphCheckpointPaths,
        manifest: &GraphCheckpointManifest,
        graph: &GraphIdentity,
    ) -> Result<GraphCostLedgerCheckpoint> {
        let Some(committed) = &manifest.committed else {
            let ledger = read_cost_ledger(&paths.costs, manifest, graph)?;
            return Ok(Self {
                spent_micro_usd: ledger.spent_micro_usd,
                reserved_micro_usd: ledger.reserved_micro_usd,
                raised_ceiling_micro_usd: ledger.raised_ceiling_micro_usd,
                holds: ledger.holds,
                commits: None,
            });
        };
        let raised_ceiling_micro_usd = if manifest.schema_version <= LEDGER_SCHEMA_VERSION {
            read_cost_ledger(&paths.costs, manifest, graph)
                .ok()
                .and_then(|ledger| ledger.raised_ceiling_micro_usd)
        } else {
            committed.raised_ceiling_micro_usd
        };
        Ok(Self {
            spent_micro_usd: committed.spent_micro_usd,
            reserved_micro_usd: committed.reserved_micro_usd,
            raised_ceiling_micro_usd,
            holds: committed.holds.clone(),
            commits: None,
        })
    }
}

fn validate_cost_ledger_state(
    state: &GraphCostLedgerState,
    manifest: &GraphCheckpointManifest,
    graph: &GraphIdentity,
) -> Result<()> {
    if state.schema_version != COST_LEDGER_SCHEMA_VERSION {
        bail!(
            "cost ledger schema version {} is unsupported (expected {COST_LEDGER_SCHEMA_VERSION})",
            state.schema_version
        );
    }
    if state.plan_id != manifest.plan_id {
        bail!(
            "cost ledger is for plan '{}' rather than '{}'",
            state.plan_id,
            manifest.plan_id
        );
    }
    // Older roko rebound the ledger to the authored fingerprint before it
    // rewrote the manifest, so either of the graph's fingerprints identifies
    // it.
    if graph.matching(&state.graph_fingerprint) == FingerprintMatch::Mismatch {
        bail!("cost ledger graph fingerprint does not match the plan graph");
    }
    if state.run_id != manifest.run_id {
        bail!("cost ledger run ID does not match the checkpoint manifest");
    }
    // A reservation left when roko stopped while a task was in flight (a
    // crash or a restart) is no reason to refuse: the resume settles it
    // (`GraphCostLedgerCheckpoint::settle_dead_holds`, bug-b7f6a8).
    Ok(())
}

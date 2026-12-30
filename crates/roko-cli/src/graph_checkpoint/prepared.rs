//! What a run does with its prepared checkpoint ([`super::PreparedGraphCheckpoint`]):
//! recording outcomes, extensions, receipts, gate verdicts and safety provenance, and
//! committing them.

use super::*;

/// Build the [`GATE_VERDICT_EXTENSION`] entry for `summary`.
pub(super) fn gate_verdict_extension(summary: &GateVerdictSummary) -> Result<CheckpointExtension> {
    let value = serde_json::to_value(summary).context("serialize gate verdict summary")?;
    host_extension(GATE_VERDICT_EXTENSION, value)
}

/// Build the optional, host-owned extension entry for `key`
/// (`<namespace>@<schema_version>`) holding `value`.
pub(super) fn host_extension(key: &str, value: serde_json::Value) -> Result<CheckpointExtension> {
    let (namespace, version) = key
        .split_once('@')
        .with_context(|| format!("extension key `{key}` has no schema version"))?;
    let bytes =
        serde_json::to_vec(&value).with_context(|| format!("serialize extension `{key}`"))?;
    Ok(CheckpointExtension {
        namespace: namespace.to_string(),
        schema_version: version
            .parse()
            .with_context(|| format!("extension `{key}` schema version"))?,
        required: false,
        fingerprint: blake3::hash(&bytes).to_hex().to_string(),
        value,
    })
}

/// The [`DELIVERY_EXTENSION`] value of `receipt`: its summary, and the whole
/// receipt under `receipt`, which a resume continues the delivery from.
fn delivery_value(
    receipt: &roko_graph::delivery::CompletionDeliveryReceiptV1,
) -> Result<serde_json::Value> {
    let mut delivery = roko_graph::delivery::delivery_extension_value(receipt);
    delivery["receipt"] = serde_json::to_value(receipt).context("serialize delivery receipt")?;
    Ok(delivery)
}

impl PreparedGraphCheckpoint {
    /// Run ID shared by telemetry, the manifest, and JSONL records.
    #[must_use]
    pub fn run_id(&self) -> &str {
        &self.manifest.run_id
    }

    /// Number of previously completed Activities available for replay.
    #[must_use]
    pub const fn replayed_entries(&self) -> usize {
        self.replayed_entries
    }

    /// Resolved checkpoint paths.
    #[must_use]
    pub const fn paths(&self) -> &GraphCheckpointPaths {
        &self.paths
    }

    /// The checkpoint of an earlier run that this run set aside to start the
    /// plan over, which the run's events name (bug-cbdb6b).
    #[must_use]
    pub const fn set_aside(&self) -> Option<&SetAsideCheckpoint> {
        self.set_aside.as_ref()
    }

    /// What this resume settled of the holds a stopped process left in
    /// flight (bug-b7f6a8); `None` when nothing was held.
    #[must_use]
    pub const fn settled_holds(&self) -> Option<&SettledHolds> {
        self.settled_holds.as_ref()
    }

    /// The plan's spend this run took over from its earlier processes, in
    /// millionths of one USD: what it spent before the restart, the dead
    /// attempts' settled spend included (bug-b7f6a8). 0 for a fresh run.
    #[must_use]
    pub fn restored_spend_micro_usd(&self) -> u64 {
        self.cost_ledger
            .as_ref()
            .map_or(0, GraphCostLedgerCheckpoint::spent_micro_usd)
    }

    /// This checkpoint, saying it set `set_aside` aside.
    pub(super) fn setting_aside(mut self, set_aside: Option<SetAsideCheckpoint>) -> Self {
        self.set_aside = set_aside;
        self
    }

    /// Move the prepared recorder into a Graph Engine.
    pub fn take_recorder(&mut self) -> ActivityRecorder {
        self.recorder
            .take()
            .expect("Graph checkpoint recorder may only be taken once")
    }

    /// Move the optional replayer into a Graph Engine.
    pub fn take_replayer(&mut self) -> Option<ActivityReplayer> {
        self.replayer.take()
    }

    /// Move the restored durable cost ledger into the task dispatcher.
    pub fn take_cost_ledger(&mut self) -> GraphCostLedgerCheckpoint {
        self.cost_ledger
            .take()
            .expect("Graph cost ledger may only be taken once")
    }

    /// Persist the terminal state after Graph execution.
    pub fn finish(&mut self, succeeded: bool) -> Result<()> {
        self.finish_with_status(if succeeded {
            GraphCheckpointStatus::Succeeded
        } else {
            GraphCheckpointStatus::Failed
        })
    }

    /// Persist an explicit terminal state, e.g. `Interrupted` after a signal.
    pub fn finish_with_status(&mut self, status: GraphCheckpointStatus) -> Result<()> {
        self.manifest.status = status;
        // Best-effort: a verdict summary failure must not block the terminal write.
        if let Err(error) = self.refresh_gate_verdicts() {
            tracing::warn!(%error, "gate verdict checkpoint summary refresh failed");
        }
        if let Err(error) = self.refresh_safety_provenance() {
            tracing::warn!(%error, "safety provenance checkpoint summary refresh failed");
        }
        self.commit_manifest()
    }

    /// Commit the manifest as the checkpoint's next generation (gap-dc1d16).
    pub(super) fn commit_manifest(&mut self) -> Result<()> {
        self.commits.commit_manifest(&mut self.manifest)
    }

    /// The Activity log's records that count, as of the last commit: the
    /// committed ones, less those a resume refused.
    pub(super) fn counted_records(&self) -> Result<Vec<RecordEntry>> {
        let committed = self.commits.committed();
        counted_records(
            &self.paths.activities,
            &self.manifest.plan_id,
            &self.manifest.run_id,
            Some(&committed),
        )
        .with_context(|| {
            format!(
                "read Graph Activity checkpoint {}",
                self.paths.activities.display()
            )
        })
    }

    /// Last persisted lifecycle state.
    #[must_use]
    pub const fn status(&self) -> GraphCheckpointStatus {
        self.manifest.status
    }

    /// Records refused for replay by this resume; their nodes re-run.
    #[must_use]
    pub fn invalidated_activities(&self) -> &[InvalidatedActivity] {
        &self.invalidated_on_resume
    }

    /// Record how this run left the tasks it did not complete, replacing the
    /// previous run's record. The next terminal write persists it.
    pub fn record_task_outcomes(&mut self, summary: &TaskOutcomeSummary) -> Result<()> {
        if summary == &TaskOutcomeSummary::default() {
            self.manifest.extensions.remove(TASK_OUTCOME_EXTENSION);
            return Ok(());
        }
        let value = serde_json::to_value(summary).context("serialize task outcomes")?;
        self.manifest.extensions.insert(
            TASK_OUTCOME_EXTENSION.to_string(),
            host_extension(TASK_OUTCOME_EXTENSION, value)?,
        );
        Ok(())
    }

    /// Record what stopped this run (`by`, e.g. `deadline`) under
    /// [`STOP_EXTENSION`], or that nothing did, replacing the previous run's
    /// record (gap-fab2cc). The next terminal write persists it.
    pub fn record_stop_cause(&mut self, by: Option<&str>) -> Result<()> {
        set_stop_cause(&mut self.manifest, by)
    }

    /// Name the plan's run batch, `record` (its run, branch and base), under
    /// [`BATCH_EXTENSION`], and commit it now, before any of the plan's work
    /// (bug-f6d1a3): a run that dies before the plan's end then resumes on
    /// that batch, not a new one. A record of the same batch stays as it is,
    /// since it may say how the plan's delivery into it went.
    pub fn record_batch(&mut self, record: serde_json::Value) -> Result<()> {
        let same_batch = self
            .manifest
            .extensions
            .get(BATCH_EXTENSION)
            .is_some_and(|recorded| {
                recorded.value["run_id"] == record["run_id"]
                    && recorded.value["branch"] == record["branch"]
            });
        if same_batch {
            return Ok(());
        }
        self.manifest.extensions.insert(
            BATCH_EXTENSION.to_string(),
            host_extension(BATCH_EXTENSION, record)?,
        );
        self.persist_manifest()
    }

    /// Record how the plan was delivered into its run's batch branch
    /// (spec-f830c4): `batch` under [`BATCH_EXTENSION`], and the whole
    /// `receipt` under [`DELIVERY_EXTENSION`] so a resume can continue that
    /// delivery. The next terminal write persists them.
    pub fn record_batch_delivery(
        &mut self,
        batch: serde_json::Value,
        receipt: &roko_graph::delivery::CompletionDeliveryReceiptV1,
    ) -> Result<()> {
        for (key, value) in [
            (DELIVERY_EXTENSION, delivery_value(receipt)?),
            (BATCH_EXTENSION, batch),
        ] {
            self.manifest
                .extensions
                .insert(key.to_string(), host_extension(key, value)?);
        }
        Ok(())
    }

    /// Record `receipt`, the state the plan's delivery into its run's batch
    /// just reached, under [`DELIVERY_EXTENSION`], and commit it now, before
    /// the delivery's next step (bug-f6d1a3): a run that dies mid-delivery
    /// leaves the step it reached, which its resume continues
    /// ([`Self::recorded_delivery`]). [`Self::record_batch_delivery`] records
    /// how the delivery ended.
    pub fn record_delivery_step(
        &mut self,
        receipt: &roko_graph::delivery::CompletionDeliveryReceiptV1,
    ) -> Result<()> {
        self.manifest.extensions.insert(
            DELIVERY_EXTENSION.to_string(),
            host_extension(DELIVERY_EXTENSION, delivery_value(receipt)?)?,
        );
        self.persist_manifest()
    }

    /// Record what the plan's run left on its plan branch, `work`, under
    /// [`BATCH_EXTENSION`] (bug-db89d4): beside this run's delivery record
    /// when it has one, else in `record`, which names the run's batch. The
    /// next terminal write persists it.
    pub fn record_batch_work(
        &mut self,
        record: serde_json::Value,
        work: serde_json::Value,
    ) -> Result<()> {
        let mut value = self
            .manifest
            .extensions
            .get(BATCH_EXTENSION)
            .map(|extension| extension.value.clone())
            .filter(|recorded| recorded["run_id"] == record["run_id"])
            .unwrap_or(record);
        value["work"] = work;
        self.manifest.extensions.insert(
            BATCH_EXTENSION.to_string(),
            host_extension(BATCH_EXTENSION, value)?,
        );
        Ok(())
    }

    /// Record the plan's whole-plan check in the shared working tree
    /// (gap-60233f) under [`PLAN_VERIFY_EXTENSION`]. The next terminal write
    /// persists it.
    pub fn record_plan_verify(&mut self, record: &PlanVerifyRecord) -> Result<()> {
        let value = serde_json::to_value(record).context("serialize the plan check record")?;
        self.manifest.extensions.insert(
            PLAN_VERIFY_EXTENSION.to_string(),
            host_extension(PLAN_VERIFY_EXTENSION, value)?,
        );
        Ok(())
    }

    /// Record the hand-backs of the plan's failed whole-plan check to its
    /// tasks in this run (find-5bcba7) under [`PLAN_HANDBACKS_EXTENSION`],
    /// replacing an earlier run's; an empty list removes them. The next
    /// terminal write persists it.
    pub fn record_plan_handbacks(&mut self, value: serde_json::Value) -> Result<()> {
        if value.as_array().is_some_and(Vec::is_empty) {
            self.manifest.extensions.remove(PLAN_HANDBACKS_EXTENSION);
            return Ok(());
        }
        self.manifest.extensions.insert(
            PLAN_HANDBACKS_EXTENSION.to_string(),
            host_extension(PLAN_HANDBACKS_EXTENSION, value)?,
        );
        Ok(())
    }

    /// The delivery receipt an earlier process of this checkpoint recorded
    /// with [`Self::record_batch_delivery`], if any.
    #[must_use]
    pub fn recorded_delivery(&self) -> Option<roko_graph::delivery::CompletionDeliveryReceiptV1> {
        let receipt = self
            .manifest
            .extensions
            .get(DELIVERY_EXTENSION)?
            .value
            .get("receipt")?;
        serde_json::from_value(receipt.clone()).ok()
    }

    /// Decode the persisted [`GATE_VERDICT_EXTENSION`] summary, if any.
    #[must_use]
    pub fn gate_verdicts(&self) -> Option<GateVerdictSummary> {
        self.manifest
            .extensions
            .get(GATE_VERDICT_EXTENSION)
            .and_then(|extension| serde_json::from_value(extension.value.clone()).ok())
    }

    /// The gate verdict of each task output recorded so far, replayed outputs
    /// included. The engine records a node's output before it reports the
    /// node complete, so a completed task's verdict is already here. A record
    /// a resume refused does not count.
    #[must_use]
    pub fn recorded_gate_verdicts(&self) -> BTreeMap<String, TaskGateVerdict> {
        match self.counted_records() {
            Ok(records) => recorded_gate_verdicts(&records),
            Err(error) => {
                tracing::warn!(
                    error = %format!("{error:#}"),
                    "recorded gate verdicts unreadable"
                );
                BTreeMap::new()
            }
        }
    }

    /// Rebuild the gate-verdict extension from the durable Activity log.
    ///
    /// The host-owned summary is replaced wholesale, so this bypasses the
    /// write-once fingerprint guard of [`Self::register_extension`].
    pub(super) fn refresh_gate_verdicts(&mut self) -> Result<()> {
        let records = self.counted_records()?;
        let summary = GateVerdictSummary {
            verdicts: recorded_gate_verdicts(&records),
            invalidated_on_resume: self.invalidated_on_resume.clone(),
        };
        if summary == GateVerdictSummary::default() {
            // Nothing verified or invalidated: keep the manifest free of an
            // empty summary (and drop a stale one).
            self.manifest.extensions.remove(GATE_VERDICT_EXTENSION);
            return Ok(());
        }
        let extension = gate_verdict_extension(&summary)?;
        self.manifest
            .extensions
            .insert(GATE_VERDICT_EXTENSION.to_string(), extension);
        Ok(())
    }

    /// Record under [`INTERRUPTED_ATTEMPT_EXTENSION`] the tasks whose latest
    /// attempt of this run a stop cut off, read from the run's attempt log in
    /// `workdir`, replacing the previous resume's record (gap-36f3fb).
    pub(super) fn record_interrupted_attempts(&mut self, workdir: &Path) -> Result<()> {
        let layout = RokoLayout::for_project(workdir);
        let run_dir = layout.run_dir(&self.manifest.run_id);
        let recorded = recorded_nodes(&self.counted_records()?);
        let records = match RunRecords::load(&run_dir) {
            Ok(records) => records,
            Err(error) => {
                tracing::warn!(
                    run_dir = %run_dir.display(),
                    %error,
                    "resume: the run's attempt log is unreadable; interrupted attempts go \
                     unrecorded"
                );
                RunRecords::default()
            }
        };
        let mut attempts = interrupted_attempts(&records, &self.manifest.plan_id, &recorded);
        // What each dead attempt spent, as its settled hold says (bug-b7f6a8).
        if let Some(settled) = &self.settled_holds {
            for attempt in &mut attempts {
                let hold = settled
                    .holds
                    .iter()
                    .find(|hold| hold.attempt_key.as_deref() == Some(attempt.attempt_key.as_str()));
                if let Some(hold) = hold {
                    attempt.spent_micro_usd = Some(hold.unbooked_micro_usd());
                    attempt.estimated_micro_usd =
                        hold.in_flight.then_some(hold.in_flight_micro_usd);
                    attempt.refused_micro_usd =
                        (hold.booked_micro_usd > 0).then_some(hold.booked_micro_usd);
                }
            }
        }
        if attempts.is_empty() {
            self.manifest
                .extensions
                .remove(INTERRUPTED_ATTEMPT_EXTENSION);
            return Ok(());
        }
        for attempt in &attempts {
            tracing::warn!(
                task_id = %attempt.task_id,
                attempt_key = %attempt.attempt_key,
                cancelled = attempt.cancelled,
                spent_micro_usd = attempt.spent_micro_usd,
                estimated_micro_usd = attempt.estimated_micro_usd,
                "resume: the task's last attempt stopped before it settled; anything it wrote \
                 is still in the task's checkout, and the task runs again on top of it"
            );
        }
        self.abandoned_cost_lines = settle_abandoned_attempts(&run_dir, &records, &attempts);
        let value = serde_json::to_value(InterruptedAttempts { attempts })
            .context("serialize interrupted attempts")?;
        self.manifest.extensions.insert(
            INTERRUPTED_ATTEMPT_EXTENSION.to_string(),
            host_extension(INTERRUPTED_ATTEMPT_EXTENSION, value)?,
        );
        Ok(())
    }

    /// Append the `learn/costs.jsonl` rows of the attempts this resume
    /// settled `abandoned` (bug-b7f6a8). Best-effort: a failure is logged.
    pub(super) fn append_abandoned_cost_lines(&mut self, workdir: &Path) {
        let lines = std::mem::take(&mut self.abandoned_cost_lines);
        if lines.is_empty() {
            return;
        }
        let costs =
            roko_learn::costs_log::CostsLog::at(RokoLayout::for_project(workdir).costs_path());
        for line in lines {
            if let Err(error) = costs.append_line_sync(&line) {
                tracing::warn!(
                    path = %costs.path().display(),
                    %error,
                    "resume: an abandoned attempt's cost row was not written"
                );
            }
        }
    }

    // ---- Extension registration ----

    /// Register a namespaced extension in the checkpoint manifest.
    ///
    /// The extension map key is `<namespace>@<schema_version>`. Duplicate
    /// registration with the same fingerprint is a no-op success. Duplicate
    /// registration with a different fingerprint fails closed.
    ///
    /// # Errors
    ///
    /// Returns an error if an extension with the same key but a different
    /// fingerprint is already registered.
    pub fn register_extension(&mut self, ext: CheckpointExtension) -> Result<()> {
        let key = format!("{}@{}", ext.namespace, ext.schema_version);
        if let Some(existing) = self.manifest.extensions.get(&key) {
            if existing.fingerprint != ext.fingerprint {
                bail!(
                    "extension '{key}' already registered with fingerprint '{}', \
                     cannot re-register with different fingerprint '{}'",
                    existing.fingerprint,
                    ext.fingerprint
                );
            }
            // Same fingerprint: idempotent success.
            return Ok(());
        }
        self.manifest.extensions.insert(key, ext);
        Ok(())
    }

    /// Look up a registered extension by its full key (`namespace@version`).
    #[must_use]
    pub fn extension(&self, key: &str) -> Option<&CheckpointExtension> {
        self.manifest.extensions.get(key)
    }

    /// Return a read-only view of all registered extensions.
    #[must_use]
    pub fn extensions(&self) -> &BTreeMap<String, CheckpointExtension> {
        &self.manifest.extensions
    }

    // ---- Receipt ledger ----

    /// Prepare a new receipt in the ledger.
    ///
    /// If a receipt with this idempotency key already exists and is in the
    /// same state, this is a no-op success. If it exists in a later state,
    /// the existing receipt is returned (forward-only transitions).
    ///
    /// # Errors
    ///
    /// Returns an error only if the ledger invariants are violated (which
    /// should not happen in normal operation).
    pub fn prepare_receipt(
        &mut self,
        idempotency_key: String,
        owner: String,
        correlation_id: String,
    ) -> Result<&ReceiptLedgerEntry> {
        let now = unix_ms();
        if self.manifest.receipts.contains_key(&idempotency_key) {
            // Already at or past Prepared: idempotent success.
            return Ok(self.manifest.receipts.get(&idempotency_key).unwrap());
        }
        let entry = ReceiptLedgerEntry {
            idempotency_key: idempotency_key.clone(),
            owner,
            correlation_id,
            state: ReceiptState::Prepared,
            evidence_ref: None,
            updated_at_ms: now,
            last_error: None,
        };
        self.manifest
            .receipts
            .insert(idempotency_key.clone(), entry);
        Ok(self.manifest.receipts.get(&idempotency_key).unwrap())
    }

    /// Transition a receipt from `Prepared` to `Committed`.
    ///
    /// Repeating `commit_receipt` on an already-`Committed` or `Settled`
    /// receipt is a no-op success. Calling it on a nonexistent receipt or
    /// attempting a reverse transition fails closed.
    ///
    /// # Errors
    ///
    /// Returns an error if the receipt does not exist or a reverse transition
    /// is attempted.
    pub fn commit_receipt(
        &mut self,
        idempotency_key: &str,
        evidence_ref: Option<String>,
    ) -> Result<&ReceiptLedgerEntry> {
        let entry = self
            .manifest
            .receipts
            .get_mut(idempotency_key)
            .ok_or_else(|| anyhow::anyhow!("receipt '{idempotency_key}' not found in ledger"))?;

        match entry.state {
            ReceiptState::Prepared => {
                entry.state = ReceiptState::Committed;
                entry.evidence_ref = evidence_ref;
                entry.updated_at_ms = unix_ms();
                entry.last_error = None;
            }
            ReceiptState::Committed | ReceiptState::Settled => {
                // Already at or past Committed: idempotent success.
            }
        }

        Ok(self
            .manifest
            .receipts
            .get(idempotency_key)
            .expect("entry exists"))
    }

    /// Transition a receipt from `Committed` to `Settled`.
    ///
    /// Repeating `settle_receipt` on an already-`Settled` receipt is a no-op.
    /// Calling it on a `Prepared` receipt (skipping `Committed`) fails closed.
    ///
    /// # Errors
    ///
    /// Returns an error if the receipt does not exist, is still `Prepared`
    /// (skipped transition), or the idempotency key is unknown.
    pub fn settle_receipt(&mut self, idempotency_key: &str) -> Result<&ReceiptLedgerEntry> {
        let entry = self
            .manifest
            .receipts
            .get_mut(idempotency_key)
            .ok_or_else(|| anyhow::anyhow!("receipt '{idempotency_key}' not found in ledger"))?;

        match entry.state {
            ReceiptState::Prepared => {
                bail!(
                    "cannot settle receipt '{idempotency_key}': still in Prepared state \
                     (must commit first)"
                );
            }
            ReceiptState::Committed => {
                entry.state = ReceiptState::Settled;
                entry.updated_at_ms = unix_ms();
                entry.last_error = None;
            }
            ReceiptState::Settled => {
                // Already settled: idempotent success.
            }
        }

        Ok(self
            .manifest
            .receipts
            .get(idempotency_key)
            .expect("entry exists"))
    }

    /// Look up a receipt by its idempotency key.
    #[must_use]
    pub fn receipt(&self, idempotency_key: &str) -> Option<&ReceiptLedgerEntry> {
        self.manifest.receipts.get(idempotency_key)
    }

    /// Return a read-only view of all receipts in the ledger.
    #[must_use]
    pub fn receipts(&self) -> &BTreeMap<String, ReceiptLedgerEntry> {
        &self.manifest.receipts
    }

    /// Record an error on a receipt without changing its state.
    ///
    /// This is used by the reconciliation owner when a `Prepared` receipt's
    /// external call fails: the error is stored, and the receipt remains
    /// `Prepared` for retry.
    pub fn record_receipt_error(
        &mut self,
        idempotency_key: &str,
        error: impl Into<String>,
    ) -> Result<()> {
        let entry = self
            .manifest
            .receipts
            .get_mut(idempotency_key)
            .ok_or_else(|| anyhow::anyhow!("receipt '{idempotency_key}' not found in ledger"))?;
        entry.last_error = Some(error.into());
        entry.updated_at_ms = unix_ms();
        Ok(())
    }

    /// Persist the current manifest (with extensions and receipts) atomically.
    ///
    /// Call this after registering extensions or transitioning receipts to
    /// make the change durable before the next external call.
    pub fn persist_manifest(&mut self) -> Result<()> {
        self.refresh_safety_provenance()?;
        self.commit_manifest()
    }

    /// Keep the run's safety provenance (gap-ff95f5): every later manifest
    /// write stores `sink`'s summary under [`EXT_SAFETY_PROVENANCE`].
    pub fn attach_safety_provenance(&mut self, sink: Arc<GraphProvenanceSink>) {
        self.safety_provenance = Some(sink);
    }

    /// The run's safety provenance as the checkpoint stored it under
    /// [`EXT_SAFETY_PROVENANCE`]; `None` when it stored none, as for a fresh
    /// run or a checkpoint from before gap-ff95f5.
    ///
    /// # Errors
    ///
    /// Fails closed on a version of the extension this build cannot read, or
    /// a value it cannot decode.
    pub fn stored_safety_provenance(&self) -> Result<Option<SafetyProvenanceSummary>> {
        let unknown = self.manifest.extensions.iter().find(|(key, extension)| {
            extension.namespace == SAFETY_PROVENANCE_NAMESPACE
                && (key.as_str() != EXT_SAFETY_PROVENANCE || extension.schema_version != 1)
        });
        if let Some((key, _)) = unknown {
            bail!("safety provenance: this build cannot read the checkpoint's `{key}`");
        }
        let Some(extension) = self.manifest.extensions.get(EXT_SAFETY_PROVENANCE) else {
            return Ok(None);
        };
        serde_json::from_value(extension.value.clone())
            .map(Some)
            .context("safety provenance: decode the checkpoint's summary")
    }

    /// Open the run's safety provenance sink, attach it, and store its
    /// summary (gap-ff95f5). A run whose checkpoint stored no provenance
    /// starts fresh, whatever history the workspace's logs hold. A resumed
    /// run's sink comes back from what the checkpoint stored, its own records
    /// checked against the witness and custody logs, so call this before any
    /// task runs; see [`GraphProvenanceSink::resume`].
    ///
    /// # Errors
    ///
    /// Fails closed when the stored provenance or the run's records do not
    /// check out.
    pub fn open_safety_provenance(&mut self, workdir: &Path) -> Result<Arc<GraphProvenanceSink>> {
        let sink = match self.stored_safety_provenance()? {
            Some(stored) => GraphProvenanceSink::resume(workdir, &self.manifest.run_id, &stored)?,
            None => GraphProvenanceSink::start(workdir)?,
        };
        let sink = Arc::new(sink);
        self.attach_safety_provenance(Arc::clone(&sink));
        self.persist_manifest()?;
        Ok(sink)
    }

    /// Rebuild the [`EXT_SAFETY_PROVENANCE`] extension from the attached
    /// sink, replacing what an earlier write stored. Without a sink the
    /// extension stays as it is.
    pub(super) fn refresh_safety_provenance(&mut self) -> Result<()> {
        let Some(sink) = &self.safety_provenance else {
            return Ok(());
        };
        let value = serde_json::to_value(sink.summary()).context("serialize safety provenance")?;
        self.manifest.extensions.insert(
            EXT_SAFETY_PROVENANCE.to_string(),
            host_extension(EXT_SAFETY_PROVENANCE, value)?,
        );
        Ok(())
    }
}

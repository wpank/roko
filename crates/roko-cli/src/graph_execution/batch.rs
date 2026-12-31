//! Batch integration of a plan run (spec-f830c4, #404).
//!
//! Under `--worktree-per-task` each passed attempt is accepted onto its plan's
//! branch `roko/plan/<plan>` (gap-3b5361). A run also gets one batch branch,
//! started at the operator's `HEAD` and named from its plans: `roko/work/<slug>`
//! (gap-b67fdd), so the merge command a run ends with reads like a person wrote
//! it. Runs before that named it `roko/batch/<run-id>`. Every plan's
//! attempts start from the batch, and each plan whose tasks all passed is
//! delivered into it: [`CliCompletionDeliveryService`] merges the plan
//! branch's verified tip by plumbing and runs the regression check on the
//! merge in the repository's regression checkout, never the operator's.
//! The batch moves to the merge only once that check passed (bug-700d7c), so
//! an attempt that starts while another plan's check runs starts from checked
//! work, and a plan whose check failed never reaches the batch. A failed check
//! handed back to the plan's tasks (find-5bcba7) is followed by a delivery of
//! its own, of the plan branch's new tip, which supersedes the failed one.
//! Deliveries run one at a time, since the
//! batch has one tip, so a plan sees every plan delivered before it started.
//!
//! A run that dies leaves its batch for its resume (bug-f6d1a3): each plan's
//! checkpoint names the batch before the plan's work starts, and holds each
//! step of the plan's delivery before the next one is taken
//! ([`BatchIntegration::deliver`]). A run that does not start its plans over
//! continues that batch ([`resumed_batch`]) and the delivery where it stopped.
//!
//! Nothing here checks out, merges or commits in the operator's checkout. The
//! batch branch is never checked out, so it moves only by compare-and-swap.

use std::path::{Path, PathBuf};

use roko_graph::delivery::{
    CompletionDeliveryReceiptV1, CompletionDeliveryRequest, CompletionDeliveryService,
    DeliveryError, DeliveryReceiptStore,
};

use super::delivery::{
    CliCompletionDeliveryService, DeliveryJournal, GitDeliveryBackend, is_ancestor,
};
use crate::orchestrator::worktree::format_branch_name;
use crate::runner::merge::git_output;

/// Namespace of a run's batch branch, named from its plans (gap-b67fdd):
/// `roko/work/<slug>`, or `roko/work/<slug>-2` and on while the name is
/// taken. See [`batch_slug`].
pub const WORK_BRANCH_PREFIX: &str = "roko/work/";

/// Namespace of the batch branches named by run, before gap-b67fdd:
/// `roko/batch/<run-id>`. A batch recorded under it still resumes, and a run
/// that can't make its `roko/work/` name falls back to it.
pub const BATCH_BRANCH_PREFIX: &str = "roko/batch/";

/// The most characters of a batch branch's slug.
const SLUG_MAX: usize = 40;

/// The most `roko/work/<slug>-<n>` names a run tries before it falls back to
/// `roko/batch/<run-id>`.
const MAX_NAME_SUFFIX: usize = 99;

/// Namespace of the tags on promoted runs: `roko/run/<run-id>`.
pub const RUN_TAG_PREFIX: &str = "roko/run/";

/// Receipt extension recording what a delivered plan's attempt cleanup did
/// (gap-415c54): the checkouts it removed and the branches it kept.
pub const ATTEMPT_CLEANUP_EXTENSION: &str = "roko.attempt_cleanup";

/// Receipt extension marking a partial delivery (bug-74164c): the verified tasks
/// of a plan that did not finish, whose work it holds.
pub const PARTIAL_EXTENSION: &str = "roko.partial";

/// What promoting a run's batch did (see [`BatchIntegration::promote`]).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Promotion {
    /// The branch promoted into.
    pub target: String,
    /// The commit the target now has, or would have when it did not move.
    pub commit: String,
    /// Whether the target moved. A target checked out anywhere never moves:
    /// the commit is parked at `refs/roko/delivered/run-<run-id>`, and the
    /// summary says how to take it.
    pub moved: bool,
    /// The annotated tag on `commit`: `roko/run/<run-id>`.
    pub tag: String,
    /// What happened, for the operator.
    pub summary: String,
}

/// What a batch changed since the run began: files, lines added, lines
/// removed (gap-2c87f0).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BatchChanges {
    /// Files changed.
    pub files: usize,
    /// Lines added.
    pub added: usize,
    /// Lines removed.
    pub removed: usize,
}

impl std::fmt::Display for BatchChanges {
    /// `+120 −14 in 5 files`, as roko's design system writes changes.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "+{} \u{2212}{} in {} {}",
            self.added,
            self.removed,
            self.files,
            if self.files == 1 { "file" } else { "files" }
        )
    }
}

/// The batch branch of one plan run, and the deliveries into it.
#[derive(Debug)]
pub struct BatchIntegration {
    repo: PathBuf,
    run_id: String,
    branch: String,
    /// Where the batch started: the operator's `HEAD` when the run created
    /// it, its tip when a resumed run continued it.
    base_oid: String,
    /// Whether this run created the branch, rather than continuing it.
    created: bool,
    store: DeliveryReceiptStore,
    /// Deliveries whose failed check was handed back to the plan's tasks
    /// (find-5bcba7): the plan's later delivery stands in for each, so
    /// [`Self::receipts`] leaves them out.
    superseded: parking_lot::Mutex<std::collections::BTreeSet<String>>,
    /// Deliveries take turns: each merges into the tip the last one left.
    queue: tokio::sync::Mutex<()>,
}

impl BatchIntegration {
    /// Open run `run_id`'s batch branch `branch` in `repo`: continue it when
    /// it exists (a resumed run), else create it at `HEAD`, which must not
    /// move it if someone else created it in the meantime.
    ///
    /// # Errors
    ///
    /// `repo` has no `HEAD` commit, or the branch could not be created.
    pub async fn open(repo: &Path, run_id: &str, branch: &str) -> Result<Self, String> {
        let branch_ref = format!("refs/heads/{branch}");
        if let Some(tip) = commit_of(repo, &branch_ref).await {
            return Ok(Self::at(repo, run_id, branch, tip, false));
        }
        let head = head_commit(repo).await?;
        create_branch(repo, branch, &head)
            .await
            .map_err(|e| format!("could not create {branch}: {e}"))?;
        Ok(Self::at(repo, run_id, branch, head, true))
    }

    /// Start a new run's batch branch at `HEAD`, named from `slug`
    /// (gap-b67fdd; see [`batch_slug`]): `roko/work/<slug>`, else
    /// `roko/work/<slug>-2` and on, the first name nothing holds. Making a
    /// branch fails when the name is taken, so two runs starting at once get
    /// two names. When no such name can be made (a ref in the way), the
    /// branch is `roko/batch/<run-id>`, as before.
    ///
    /// # Errors
    ///
    /// `repo` has no `HEAD` commit, or no branch could be created.
    pub async fn create(repo: &Path, run_id: &str, slug: &str) -> Result<Self, String> {
        let head = head_commit(repo).await?;
        let names = (1..=MAX_NAME_SUFFIX)
            .map(|n| {
                if n == 1 {
                    format!("{WORK_BRANCH_PREFIX}{slug}")
                } else {
                    format!("{WORK_BRANCH_PREFIX}{slug}-{n}")
                }
            })
            .chain(std::iter::once(format!("{BATCH_BRANCH_PREFIX}{run_id}")));
        let mut last_error = String::new();
        for branch in names {
            match create_branch(repo, &branch, &head).await {
                Ok(()) => return Ok(Self::at(repo, run_id, &branch, head, true)),
                Err(error) => last_error = error,
            }
        }
        Err(format!(
            "could not create a batch branch for {slug}: {last_error}"
        ))
    }

    fn at(repo: &Path, run_id: &str, branch: &str, base_oid: String, created: bool) -> Self {
        Self {
            repo: repo.to_path_buf(),
            run_id: run_id.to_string(),
            branch: branch.to_string(),
            base_oid,
            created,
            store: DeliveryReceiptStore::new(),
            superseded: parking_lot::Mutex::default(),
            queue: tokio::sync::Mutex::new(()),
        }
    }

    /// The repository the batch lives in.
    #[must_use]
    pub fn repo(&self) -> &Path {
        &self.repo
    }

    /// The batch branch: `roko/work/<slug>`, or `roko/batch/<run-id>` for a
    /// run that continues a batch named before gap-b67fdd.
    #[must_use]
    pub fn branch(&self) -> &str {
        &self.branch
    }

    /// The run the batch belongs to.
    #[must_use]
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// Delete the batch branch when this run created it and it is still at
    /// its base, so that a run that left no work leaves no branch behind
    /// (bug-58329f). A branch that moved, or that an earlier run made, is kept.
    /// Returns whether it was deleted.
    pub async fn discard_if_unused(&self) -> bool {
        let branch_ref = format!("refs/heads/{}", self.branch);
        if !self.created || !self.receipts().is_empty() {
            return false;
        }
        let deleted = git_output(
            &self.repo,
            &[
                "update-ref",
                "-m",
                "roko: the run left no work",
                "-d",
                &branch_ref,
                &self.base_oid,
            ],
        )
        .await
        .is_ok();
        if deleted {
            // Its description goes with it; a branch never described has none.
            let section = format!("branch.{}", self.branch);
            let _ = git_output(&self.repo, &["config", "--remove-section", &section]).await;
        }
        deleted
    }

    /// Describe the batch branch as `description`, the run's plans' titles
    /// (gap-c2efe7), in `branch.<batch>.description`, which `git branch` and hosts
    /// read. Only a branch this run created; a failure is logged.
    pub async fn describe(&self, description: &str) {
        if !self.created || description.trim().is_empty() {
            return;
        }
        let key = format!("branch.{}.description", self.branch);
        if let Err(error) = git_output(&self.repo, &["config", &key, description.trim()]).await {
            tracing::warn!(branch = %self.branch, %error, "the batch branch has no description");
        }
    }

    /// The command that takes the batch into the operator's checkout, which
    /// the run never changes (gap-4ec59f); see [`merge_command`].
    pub async fn merge_command(&self) -> Option<String> {
        merge_command(&self.repo, &self.branch).await
    }

    /// What the batch changed since the run began, as `git diff --numstat`
    /// counts it: files, lines added and lines removed, for the run's summary
    /// (gap-2c87f0). `None` when git cannot say.
    pub async fn changes(&self) -> Option<BatchChanges> {
        let tip = format!("refs/heads/{}", self.branch);
        let numstat = git_output(&self.repo, &["diff", "--numstat", &self.base_oid, &tip])
            .await
            .ok()?;
        let mut changes = BatchChanges::default();
        for line in numstat.lines().filter(|line| !line.trim().is_empty()) {
            let mut fields = line.split('\t');
            changes.files += 1;
            // A binary file counts "-" lines.
            changes.added += fields
                .next()
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(0);
            changes.removed += fields
                .next()
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(0);
        }
        Some(changes)
    }

    /// The deliveries' receipts, shared by every service that delivers into
    /// this batch.
    #[must_use]
    pub fn store(&self) -> &DeliveryReceiptStore {
        &self.store
    }

    /// [`Self::record`] of `receipt`, with what the delivered plan's attempt
    /// cleanup did, for the run summary (gap-415c54).
    #[must_use]
    pub fn summary_record(&self, receipt: &CompletionDeliveryReceiptV1) -> serde_json::Value {
        let mut record = self.record(receipt);
        if let Some(cleanup) = receipt.extensions.get(ATTEMPT_CLEANUP_EXTENSION) {
            record["attempt_cleanup"] = cleanup.clone();
        }
        record
    }

    /// The receipt of each delivery into the batch in this process, by plan
    /// id, for the run summary (gap-415c54). A delivery whose failed check
    /// was handed back is left out: the plan's next delivery stands in for it
    /// (find-5bcba7).
    #[must_use]
    pub fn receipts(&self) -> Vec<CompletionDeliveryReceiptV1> {
        let superseded = self.superseded.lock().clone();
        let mut receipts: Vec<_> = self
            .store
            .delivery_ids()
            .iter()
            .filter(|id| !superseded.contains(*id))
            .filter_map(|id| self.store.get(id))
            .collect();
        receipts.sort_by(|left, right| left.request.plan_id.cmp(&right.request.plan_id));
        receipts
    }

    /// The request that delivers plan `plan_id`'s branch at `verified`, the
    /// commit its accepted attempts left, into the batch.
    #[must_use]
    pub fn request(&self, plan_id: &str, verified: String) -> CompletionDeliveryRequest {
        CompletionDeliveryRequest {
            delivery_id: format!("{}:{plan_id}", self.run_id),
            run_id: self.run_id.clone(),
            plan_id: plan_id.to_string(),
            lease_id: String::new(),
            branch: format_branch_name(plan_id),
            commit_oid: verified,
            target_branch: self.branch.clone(),
            changed_files: Vec::new(),
            publish: false,
        }
    }

    /// The request that delivers plan `plan_id` at `verified` after its
    /// whole-plan check failed and was handed back to its tasks `handbacks`
    /// times (find-5bcba7): [`Self::request`] at first, and then a delivery
    /// of its own each time, since a failed delivery is terminal. Delivering
    /// it supersedes the one before ([`Self::supersede_handed_back`]).
    #[must_use]
    pub fn recheck_request(
        &self,
        plan_id: &str,
        verified: String,
        handbacks: usize,
    ) -> CompletionDeliveryRequest {
        let mut request = self.request(plan_id, verified);
        if handbacks > 0 {
            request
                .delivery_id
                .push_str(&format!(":recheck-{handbacks}"));
        }
        request
    }

    /// Leave plan `plan_id`'s delivery before hand-back `handbacks` out of
    /// [`Self::receipts`], now that its failed check was handed back and the
    /// plan is delivered again (find-5bcba7).
    pub fn supersede_handed_back(&self, plan_id: &str, handbacks: usize) {
        if handbacks == 0 {
            return;
        }
        let earlier = self
            .recheck_request(plan_id, String::new(), handbacks - 1)
            .delivery_id;
        self.superseded.lock().insert(earlier);
    }

    /// The request that delivers `verified`, the tip of the verified part of
    /// plan `plan_id`'s work, when the plan did not finish (bug-74164c). Its
    /// delivery id is not the whole plan's, so delivering the whole plan
    /// later in the same process is a delivery of its own.
    #[must_use]
    pub fn partial_request(&self, plan_id: &str, verified: String) -> CompletionDeliveryRequest {
        let mut request = self.request(plan_id, verified);
        request.delivery_id.push_str(":partial");
        request
    }

    /// Deliver `request` through `service`, which must use this batch's
    /// [`Self::store`], one delivery at a time. Each state the delivery
    /// reaches goes to `record`, which the caller makes durable in the
    /// plan's checkpoint, before the delivery takes its next step
    /// ([`super::delivery::DeliveryJournal`], bug-f6d1a3).
    ///
    /// A `recorded` receipt of the same request, left by an earlier process of
    /// the run, is continued from its next step: a delivered plan is not
    /// merged again, one that stopped after its merge only reruns its
    /// regression check, and one whose check passed only moves the batch,
    /// which already has the merge when that process died after moving it. A
    /// recorded failure, or a receipt of another request, is delivered
    /// afresh.
    ///
    /// The batch moves to a merge only once its regression check passed
    /// (bug-700d7c): while the check runs, plans that start attempts from the
    /// batch get its old tip, and a merge whose check failed, or was cut short
    /// by a stop (bug-7b62ff), never reaches it.
    ///
    /// # Errors
    ///
    /// The service could not run the delivery at all; a merge conflict or a
    /// failed regression is a terminal receipt, not an error.
    pub async fn deliver(
        &self,
        service: CliCompletionDeliveryService,
        request: CompletionDeliveryRequest,
        recorded: Option<CompletionDeliveryReceiptV1>,
        mut record: impl FnMut(&CompletionDeliveryReceiptV1),
    ) -> Result<CompletionDeliveryReceiptV1, DeliveryError> {
        let _turn = self.queue.lock().await;
        let (journal, mut steps) = DeliveryJournal::channel();
        let service = service.with_journal(journal);
        let resumable = recorded.filter(|receipt| {
            receipt.request.delivery_id == request.delivery_id
                && receipt.request_fingerprint == request.fingerprint()
                && !receipt.state.is_failed()
        });
        let delivering = async {
            match resumable {
                None => service.deliver(request).await,
                Some(receipt) => {
                    let delivery_id = receipt.request.delivery_id.clone();
                    if self.store.get(&delivery_id).is_none() {
                        self.store.insert_or_get(&receipt.request)?;
                        self.store.update(&receipt);
                    }
                    service.reconcile(&delivery_id).await
                }
            }
        };
        tokio::pin!(delivering);
        loop {
            tokio::select! {
                biased;
                Some(step) = steps.recv() => {
                    record(step.receipt());
                    step.recorded();
                }
                delivered = &mut delivering => return delivered,
            }
        }
    }

    /// Promote the batch into `target` once every plan is delivered: merge
    /// its tip with the same plumbing deliveries use (a fast-forward when the
    /// target has not moved), and tag the promoted commit `roko/run/<run-id>`.
    /// Never pushes. A target checked out anywhere is left alone and the
    /// commit parked (see [`Promotion::moved`]).
    ///
    /// # Errors
    ///
    /// The batch has no tip, its merge into `target` conflicts or fails, or
    /// the run's tag already names another commit. No ref moved.
    pub async fn promote(&self, target: &str) -> Result<Promotion, String> {
        let tip = commit_of(&self.repo, &format!("refs/heads/{}", self.branch))
            .await
            .ok_or_else(|| format!("{} does not resolve to a commit", self.branch))?;
        let target_ref = format!("refs/heads/{target}");
        let checked_out = git_output(
            &self.repo,
            &["for-each-ref", "--format=%(worktreepath)", &target_ref],
        )
        .await
        .map_err(|e| format!("could not tell whether {target} is checked out: {e}"))?
        .lines()
        .any(|path| !path.trim().is_empty());
        let park = format!("run-{}", self.run_id);
        let request = CompletionDeliveryRequest {
            delivery_id: format!("{}:promote", self.run_id),
            run_id: self.run_id.clone(),
            plan_id: park.clone(),
            lease_id: String::new(),
            branch: self.branch.clone(),
            commit_oid: tip,
            target_branch: target.to_string(),
            changed_files: Vec::new(),
            publish: false,
        };
        let outcome = GitDeliveryBackend::new(self.repo.clone())
            .merge_into_target(&request)
            .await;
        let (commit, moved) = match outcome.merge_commit {
            Some(commit) if outcome.merged => (commit, true),
            _ if checked_out => {
                let parked = commit_of(&self.repo, &format!("refs/roko/delivered/{park}"))
                    .await
                    .ok_or_else(|| outcome.summary.clone())?;
                (parked, false)
            }
            _ => return Err(outcome.summary),
        };
        let tag = format!("{RUN_TAG_PREFIX}{}", self.run_id);
        match commit_of(&self.repo, &format!("refs/tags/{tag}")).await {
            Some(tagged) if tagged == commit => {}
            Some(tagged) => {
                return Err(format!("tag {tag} already names another commit, {tagged}"));
            }
            None => {
                let message = format!(
                    "roko run {}: {} promoted into {target}",
                    self.run_id, self.branch
                );
                git_output(
                    &self.repo,
                    &[
                        "-c",
                        "user.name=roko",
                        "-c",
                        "user.email=roko@localhost",
                        "tag",
                        "--annotate",
                        "--no-sign",
                        "--message",
                        &message,
                        &tag,
                        &commit,
                    ],
                )
                .await
                .map_err(|e| format!("could not tag {commit} as {tag}: {e}"))?;
            }
        }
        Ok(Promotion {
            target: target.to_string(),
            commit,
            moved,
            tag,
            summary: outcome.summary,
        })
    }

    /// The batch record of plan `plan_id` when it delivered nothing, kept in
    /// the plan's checkpoint under `roko.batch@1` like [`Self::record`], with
    /// no delivery `state` (bug-db89d4).
    #[must_use]
    pub fn plan_record(&self, plan_id: &str) -> serde_json::Value {
        serde_json::json!({
            "run_id": self.run_id,
            "branch": self.branch,
            "base_oid": self.base_oid,
            "plan_id": plan_id,
            "plan_branch": format_branch_name(plan_id),
        })
    }

    /// The batch record of a plan's delivery, kept in the plan's checkpoint
    /// under `roko.batch@1`.
    #[must_use]
    pub fn record(&self, receipt: &CompletionDeliveryReceiptV1) -> serde_json::Value {
        let mut record = serde_json::json!({
            "run_id": self.run_id,
            "branch": self.branch,
            "base_oid": self.base_oid,
            "plan_id": receipt.request.plan_id,
            "plan_branch": receipt.request.branch,
            "verified_commit": receipt.request.commit_oid,
            "state": receipt.state,
            "merge_commit": receipt.merge_commit,
            "error": receipt.error,
            "partial": receipt.extensions.contains_key(PARTIAL_EXTENSION),
        });
        // The hand-backs of a failed check before this delivery
        // (find-5bcba7).
        if let Some(handbacks) = receipt
            .extensions
            .get(super::plan_handback::HANDBACKS_EXTENSION)
        {
            record["handbacks"] = handbacks.clone();
        }
        record
    }
}

/// The verified commit of plan `plan_id` in `repo`: the tip of its plan
/// branch, which only the acceptance of passed attempts moves (gap-3b5361).
/// `None` when no attempt of the plan was accepted.
pub async fn plan_branch_tip(repo: &Path, plan_id: &str) -> Option<String> {
    commit_of(repo, &format!("refs/heads/{}", format_branch_name(plan_id))).await
}

/// How many commits [`PlanWork::read`] walks back along a plan branch at
/// most.
const MAX_PLAN_WORK_COMMITS: usize = 512;

/// One commit a run accepted onto a plan branch (gap-3b5361): an attempt's
/// commit, or the commit that folded one in, with the task and the verdict
/// its trailers name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedCommit {
    /// The commit.
    pub commit: String,
    /// The task whose attempt it holds.
    pub task_id: String,
    /// The attempt's settled verdict, such as `passed` or `unverified`.
    pub verdict: String,
}

impl AcceptedCommit {
    /// Whether its task's checks passed (bug-db89d4): every verify step
    /// passed, passed but for failures the run's base already had, or passed
    /// on work that was already there. An `unverified` task ran none.
    #[must_use]
    pub fn verified(&self) -> bool {
        use roko_graph::cells::task_executor::TaskGateVerdict;
        matches!(
            TaskGateVerdict::parse(&self.verdict),
            Some(
                TaskGateVerdict::Passed
                    | TaskGateVerdict::PassedWithPreexistingFailures
                    | TaskGateVerdict::AlreadySatisfied
            )
        )
    }
}

/// The work one run accepted onto a plan's branch (bug-db89d4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanWork {
    /// The commit the run's first accepted commit builds on.
    pub base: String,
    /// The run's accepted commits, oldest first, along the branch's first
    /// parents.
    pub commits: Vec<AcceptedCommit>,
}

impl PlanWork {
    /// What run `run_id` accepted onto plan `plan_id`'s branch in `repo`: the
    /// branch's commits from its tip back along first parents, as long as
    /// their trailers name the plan and the run. `None` when the branch does
    /// not exist or its tip is not the run's.
    pub async fn read(repo: &Path, plan_id: &str, run_id: &str) -> Option<Self> {
        let tip = plan_branch_tip(repo, plan_id).await?;
        let log = git_output(
            repo,
            &[
                "log",
                "--first-parent",
                &format!("--max-count={MAX_PLAN_WORK_COMMITS}"),
                "--format=%H%x1f%P%x1f%B%x1e",
                &tip,
            ],
        )
        .await
        .ok()?;
        let mut commits = Vec::new();
        let mut base = None;
        for record in log.split('\x1e') {
            let mut fields = record.trim_start_matches('\n').splitn(3, '\x1f');
            let (Some(commit), Some(parents), Some(body)) =
                (fields.next(), fields.next(), fields.next())
            else {
                break;
            };
            if trailer(body, "Roko-Plan") != Some(plan_id)
                || trailer(body, "Roko-Run") != Some(run_id)
            {
                break;
            }
            let (Some(task_id), Some(verdict)) =
                (trailer(body, "Roko-Task"), trailer(body, "Roko-Verdict"))
            else {
                break;
            };
            commits.push(AcceptedCommit {
                commit: commit.trim().to_string(),
                task_id: task_id.to_string(),
                verdict: verdict.to_string(),
            });
            base = parents.split_whitespace().next().map(str::to_string);
        }
        commits.reverse();
        Some(Self {
            base: base?,
            commits,
        })
    }

    /// How many of the commits, oldest first, are verified. A commit after an
    /// unverified one builds on work no check ran on, so it does not count.
    #[must_use]
    pub fn verified_len(&self) -> usize {
        self.commits
            .iter()
            .take_while(|commit| commit.verified())
            .count()
    }

    /// The last of the verified commits, if any.
    #[must_use]
    pub fn verified_tip(&self) -> Option<&str> {
        self.commits[..self.verified_len()]
            .last()
            .map(|accepted| accepted.commit.as_str())
    }

    /// The commits after the verified ones: work no check ran on, and work
    /// built on it.
    #[must_use]
    pub fn unverified(&self) -> &[AcceptedCommit] {
        &self.commits[self.verified_len()..]
    }

    /// The unverified work as a plan's batch record keeps it (bug-db89d4):
    /// the commit it ends at, the commit it starts from (the verified work's
    /// tip, else [`Self::base`]) and its tasks with their verdicts. `None`
    /// when every commit is verified.
    #[must_use]
    pub fn unverified_record(&self) -> Option<serde_json::Value> {
        let unverified = self.unverified();
        let last = unverified.last()?;
        let tasks = unverified
            .iter()
            .map(|accepted| {
                serde_json::json!({ "task_id": accepted.task_id, "verdict": accepted.verdict })
            })
            .collect::<Vec<_>>();
        Some(serde_json::json!({
            "commit": last.commit,
            "base": self.verified_tip().unwrap_or(&self.base),
            "tasks": tasks,
        }))
    }
}

/// The value of the last `<key>: <value>` trailer line in a commit message.
fn trailer<'a>(message: &'a str, key: &str) -> Option<&'a str> {
    message
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
        .map(str::trim)
}

/// The batch a resumed run continues: its run and its branch, as an earlier
/// process recorded them in the checkpoint of one of `plan_ids` when the plan
/// started there (bug-f6d1a3), while that branch still exists in `repo`. A
/// record without its run, written before gap-b67fdd, names the run in its
/// `roko/batch/<run-id>` branch.
pub async fn resumed_batch(repo: &Path, plan_ids: &[&str]) -> Option<(String, String)> {
    for plan_id in plan_ids {
        let Some((run_id, branch)) = crate::graph_checkpoint::recorded_batch_run(repo, plan_id)
        else {
            continue;
        };
        let Some(run_id) =
            run_id.or_else(|| Some(branch.strip_prefix(BATCH_BRANCH_PREFIX)?.to_string()))
        else {
            continue;
        };
        if commit_of(repo, &format!("refs/heads/{branch}"))
            .await
            .is_some()
        {
            return Some((run_id, branch));
        }
    }
    None
}

/// The slug a run's batch branch is named from (gap-b67fdd): a one-task
/// run's request, one plan's id, or the directory of several plans, as the
/// plan generator slugs a request, cut at a `-` to at most [`SLUG_MAX`]
/// characters; `run` when nothing is left. `plans_dir` is
/// the directory the run was given, under `workdir`.
#[must_use]
pub fn batch_slug(
    plans: &[crate::runner::plan_loader::Plan],
    plans_dir: &Path,
    workdir: &Path,
) -> String {
    let one_task_run = plans_dir.starts_with(roko_fs::RokoLayout::for_project(workdir).runs_dir());
    let named = match plans {
        [plan] if one_task_run => plan
            .tasks
            .meta
            .title
            .clone()
            .unwrap_or_else(|| plan.id.clone()),
        [plan] => plan.id.clone(),
        _ => plans_dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    slug(&named)
}

/// `text` as the last part of a branch name: see [`batch_slug`]. The plan
/// generator's [`slugify`](crate::plan_generate::slugify), cut at a `-` to at
/// most [`SLUG_MAX`] characters.
fn slug(text: &str) -> String {
    let slug = crate::plan_generate::slugify(text);
    let slug = if slug.chars().count() > SLUG_MAX {
        let head: String = slug.chars().take(SLUG_MAX).collect();
        match head.rfind('-') {
            Some(at) if at >= head.len() / 2 => head[..at].to_string(),
            _ => head,
        }
    } else {
        slug
    };
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "run".to_string()
    } else {
        slug.to_string()
    }
}

/// The command that takes batch branch `branch` into the checkout at `repo`
/// (gap-4ec59f): `git merge --ff-only <branch>` while the checkout's `HEAD`
/// is behind the branch, as it is when nothing moved it since the run
/// started, and `git merge <branch>` once it has moved. `None` when `HEAD`
/// already has the branch's tip, or either does not resolve: there is
/// nothing to take.
pub async fn merge_command(repo: &Path, branch: &str) -> Option<String> {
    let tip = format!("refs/heads/{branch}");
    if is_ancestor(repo, &tip, "HEAD").await.ok()? {
        return None;
    }
    Some(if is_ancestor(repo, "HEAD", &tip).await.ok()? {
        format!("git merge --ff-only {branch}")
    } else {
        format!("git merge {branch}")
    })
}

/// What [`merge_command`] answers for every branch of the checkout at a
/// repository, read with three git calls whatever their number. `roko
/// status` asks it of every delivered run on record (PERF-06), where a call
/// per run grew with every run that ever delivered.
#[derive(Debug, Default)]
pub struct MergeCommands {
    /// Every branch, as `refs/heads/<branch>`.
    branches: std::collections::HashSet<String>,
    /// The branches whose tip `HEAD` already has.
    merged: std::collections::HashSet<String>,
    /// The branches whose tip has `HEAD`: a fast-forward takes them.
    ahead: std::collections::HashSet<String>,
}

impl MergeCommands {
    /// Read the branches of the checkout at `repo`. When git can't tell (no
    /// checkout, or no commit at `HEAD`), no branch has anything to take, as
    /// [`merge_command`] says then. It only reads (bug-62760a).
    pub async fn read(repo: &Path) -> Self {
        let refs = |filter: Option<&'static str>| async move {
            let mut args = vec!["--no-optional-locks", "for-each-ref", "--format=%(refname)"];
            args.extend(filter);
            args.push("refs/heads/");
            git_output(repo, &args).await.ok().map(|listed| {
                listed
                    .lines()
                    .map(str::to_string)
                    .collect::<std::collections::HashSet<_>>()
            })
        };
        let (Some(branches), Some(merged), Some(ahead)) = (
            refs(None).await,
            refs(Some("--merged=HEAD")).await,
            refs(Some("--contains=HEAD")).await,
        ) else {
            return Self::default();
        };
        Self {
            branches,
            merged,
            ahead,
        }
    }

    /// The command that takes batch branch `branch` into the checkout:
    /// [`merge_command`]'s answer.
    #[must_use]
    pub fn of(&self, branch: &str) -> Option<String> {
        let tip = format!("refs/heads/{branch}");
        if !self.branches.contains(&tip) || self.merged.contains(&tip) {
            return None;
        }
        Some(if self.ahead.contains(&tip) {
            format!("git merge --ff-only {branch}")
        } else {
            format!("git merge {branch}")
        })
    }
}

/// A new run id for a batch: when it started, and a random suffix.
#[must_use]
pub fn new_batch_run_id() -> String {
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    format!(
        "{}-{}",
        chrono::Utc::now().format("%Y%m%dT%H%M%SZ"),
        &suffix[..8]
    )
}

/// Why the workdir `repo` cannot run each task in its own git worktree, or
/// `None` when it can (gap-4ec59f). A run's batch branch and worktrees start
/// from the commit at `HEAD`, and each attempt runs at the top level of its
/// worktree, so `repo` must be the top level of a git checkout with a commit.
#[must_use]
pub fn worktree_isolation_blocker(repo: &Path) -> Option<&'static str> {
    let Some(prefix) = git_probe(repo, &["rev-parse", "--show-prefix"]) else {
        return Some("is not a git checkout");
    };
    if !prefix.stdout.trim_ascii().is_empty() {
        return Some("is a subdirectory of a git checkout, not its top level");
    }
    if git_probe(repo, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).is_none() {
        return Some("is a git checkout with no commit yet");
    }
    None
}

/// Whether a run in `workdir` isolates each task in its own git worktree:
/// `--worktree-per-task` / `--no-worktree-per-task` (`flag`) win, otherwise
/// `[runner] worktree_per_task` decides (gap-4ec59f). The setting alone does
/// not isolate a workdir that cannot be isolated, such as one that is not
/// the top level of a git checkout with a commit
/// ([`worktree_isolation_blocker`]); an explicit flag there fails the run.
///
/// Every entry point that runs a plan resolves the setting here: `roko plan
/// run`, and `roko run`, with no flag (backlog 3112).
#[must_use]
pub fn resolve_worktree_per_task(flag: Option<bool>, workdir: &Path) -> bool {
    if let Some(flag) = flag {
        return flag;
    }
    let configured = roko_core::config::loader::load_config_unified(workdir)
        .unwrap_or_default()
        .runner
        .worktree_per_task;
    isolates_when_configured(configured, workdir)
}

/// Whether a run in `workdir` isolates each task when `[runner]
/// worktree_per_task` reads `configured`: only where the workdir can be
/// isolated ([`worktree_isolation_blocker`]); a setting that cannot be
/// honoured is logged, and the tasks run in the shared working tree.
#[must_use]
pub fn isolates_when_configured(configured: bool, workdir: &Path) -> bool {
    if configured && let Some(blocker) = worktree_isolation_blocker(workdir) {
        tracing::warn!(
            workdir = %workdir.display(),
            "[runner] worktree_per_task is on, but the workdir {blocker}: the tasks run in the \
             shared working tree"
        );
        return false;
    }
    configured
}

/// The output of `git <args>` in `repo` when it succeeds, run without the
/// invoking environment's `GIT_DIR` and `GIT_WORK_TREE`.
fn git_probe(repo: &Path, args: &[&str]) -> Option<std::process::Output> {
    std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
}

/// The commit `rev` names in `repo`, if it names one.
/// The commit at `HEAD` in `repo`.
async fn head_commit(repo: &Path) -> Result<String, String> {
    commit_of(repo, "HEAD")
        .await
        .ok_or_else(|| format!("{} has no HEAD commit", repo.display()))
}

/// Create branch `branch` at `commit` in `repo`, only if nothing holds the
/// name: `update-ref` with an old value of zero fails when the branch exists.
async fn create_branch(repo: &Path, branch: &str, commit: &str) -> Result<(), String> {
    let absent = "0".repeat(commit.len());
    git_output(
        repo,
        &[
            "update-ref",
            "-m",
            "roko: start the run's batch",
            &format!("refs/heads/{branch}"),
            commit,
            &absent,
        ],
    )
    .await
    .map(|_| ())
}

async fn commit_of(repo: &Path, rev: &str) -> Option<String> {
    let spec = format!("{rev}^{{commit}}");
    git_output(repo, &["rev-parse", "--verify", "--quiet", &spec])
        .await
        .ok()
        .map(|oid| oid.trim().to_string())
        .filter(|oid| !oid.is_empty())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use roko_graph::delivery::CompletionDeliveryState;

    use super::*;
    use crate::graph_execution::delivery::{
        DeliveryBackend, DeliveryMergeOutcome, DeliveryMoveOutcome, DeliveryPublicationOutcome,
        DeliveryRegressionOutcome, GitDeliveryBackend,
    };
    use crate::graph_execution::plan_verify::shell_steps;
    use crate::orchestrator::worktree::{WorktreeConfig, WorktreeManager};

    fn git(repo: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// gap-4ec59f: a workdir can isolate its tasks only as the top level of
    /// a git checkout, with a commit for the batch and the worktrees to start
    /// from.
    #[test]
    fn worktree_isolation_needs_the_top_level_of_a_checkout_with_a_commit() {
        let dir = tempfile::tempdir().expect("dir");
        assert_eq!(
            worktree_isolation_blocker(dir.path()),
            Some("is not a git checkout")
        );
        git(dir.path(), &["init", "--quiet"]);
        assert_eq!(
            worktree_isolation_blocker(dir.path()),
            Some("is a git checkout with no commit yet")
        );
        let repo = repo_with_plan_branches();
        assert_eq!(worktree_isolation_blocker(repo.path()), None);
        let subdirectory = repo.path().join("sub");
        std::fs::create_dir(&subdirectory).expect("subdirectory");
        assert_eq!(
            worktree_isolation_blocker(&subdirectory),
            Some("is a subdirectory of a git checkout, not its top level")
        );
    }

    /// gap-4ec59f: a run's worktree mode is the flag when one is given, and
    /// `[runner] worktree_per_task` otherwise, which isolates only a git
    /// checkout with a commit to start worktrees from.
    #[test]
    fn worktree_per_task_follows_the_flag_then_the_runner_config() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("roko.toml"),
            "[runner]\nworktree_per_task = true\n",
        )
        .expect("write roko.toml");
        assert!(
            !resolve_worktree_per_task(None, dir.path()),
            "not a git checkout: the setting falls back to the shared tree"
        );
        assert!(resolve_worktree_per_task(Some(true), dir.path()));

        git(dir.path(), &["init", "--quiet"]);
        git(
            dir.path(),
            &[
                "-c",
                "user.name=Operator",
                "-c",
                "user.email=operator@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "base",
            ],
        );
        assert!(resolve_worktree_per_task(None, dir.path()));
        assert!(!resolve_worktree_per_task(Some(false), dir.path()));
    }

    /// A repository on `main`, with plan branches `roko/plan/plan-a` and
    /// `roko/plan/plan-b` that each added a file of their own.
    fn repo_with_plan_branches() -> tempfile::TempDir {
        let repo = tempfile::tempdir().expect("repo");
        let path = repo.path();
        git(path, &["init", "--quiet", "--initial-branch=main"]);
        for (key, value) in [
            ("user.name", "Operator"),
            ("user.email", "operator@example.test"),
            ("commit.gpgsign", "false"),
        ] {
            git(path, &["config", key, value]);
        }
        // Roko's state, the regression checkout included, stays out of git.
        std::fs::write(path.join(".git/info/exclude"), ".roko/\n").expect("exclude");
        std::fs::write(path.join("shared.txt"), "base\n").expect("write");
        git(path, &["add", "-A"]);
        git(path, &["commit", "--quiet", "-m", "base"]);
        for plan in ["plan-a", "plan-b"] {
            git(
                path,
                &[
                    "checkout",
                    "--quiet",
                    "-b",
                    &format!("roko/plan/{plan}"),
                    "main",
                ],
            );
            std::fs::write(path.join(format!("{plan}.txt")), format!("{plan}\n")).expect("write");
            git(path, &["add", "-A"]);
            git(path, &["commit", "--quiet", "-m", plan]);
        }
        git(path, &["checkout", "--quiet", "main"]);
        repo
    }

    fn service(
        batch: &BatchIntegration,
        backend: GitDeliveryBackend,
    ) -> CliCompletionDeliveryService {
        CliCompletionDeliveryService::with_store(batch.store().clone(), Arc::new(backend))
    }

    /// spec-f830c4: finished plans are merged into the run's batch branch, the
    /// second by a real merge, and each merge's regression check runs in the
    /// repository's regression checkout, never the operator's. The
    /// operator's checkout, uncommitted edit and all, and the plan branches
    /// stay as they were.
    #[tokio::test]
    async fn batch_branch_merges_plan_in_temp_worktree() {
        let repo = repo_with_plan_branches();
        let path = repo.path();
        std::fs::write(path.join("shared.txt"), "base\noperator edit\n").expect("edit");
        let (head, status) = (
            git(path, &["rev-parse", "HEAD"]),
            git(path, &["status", "--porcelain"]),
        );
        let record = tempfile::tempdir().expect("record");
        let ran_in = record.path().join("ran-in");
        let batch = BatchIntegration::open(path, "run-1", "roko/batch/run-1")
            .await
            .expect("batch");
        assert_eq!(batch.branch(), "roko/batch/run-1");
        assert_eq!(git(path, &["rev-parse", "roko/batch/run-1"]), head);

        let mut receipts = Vec::new();
        for plan in ["plan-b", "plan-a"] {
            let backend =
                GitDeliveryBackend::new(path.to_path_buf()).with_regression_steps(shell_steps([
                    format!("pwd -P >> '{}'", ran_in.display()),
                    format!("test -f {plan}.txt"),
                ]));
            let tip = plan_branch_tip(path, plan).await.expect("plan branch");
            let request = batch.request(plan, tip);
            let receipt = batch
                .deliver(service(&batch, backend), request, None, |_| {})
                .await
                .expect("delivery runs");
            assert_eq!(
                receipt.state,
                CompletionDeliveryState::Delivered,
                "{:?}",
                receipt.error
            );
            receipts.push(receipt);
        }

        // plan-b fast-forwarded the batch; plan-a was merged into it.
        let tip = git(path, &["rev-parse", "roko/batch/run-1"]);
        assert_eq!(receipts[1].merge_commit.as_deref(), Some(tip.as_str()));
        assert_eq!(
            git(path, &["rev-parse", "roko/batch/run-1^1"]),
            git(path, &["rev-parse", "roko/plan/plan-b"])
        );
        assert_eq!(
            git(path, &["rev-parse", "roko/batch/run-1^2"]),
            git(path, &["rev-parse", "roko/plan/plan-a"])
        );
        let files = git(path, &["ls-tree", "--name-only", "roko/batch/run-1"]);
        assert!(
            files.contains("plan-a.txt") && files.contains("plan-b.txt"),
            "{files}"
        );
        // Each regression ran in the regression checkout (bug-8cf581).
        let checkouts = std::fs::read_to_string(&ran_in).expect("ran");
        let regression_checkout = super::super::delivery::regression_checkout_path(path)
            .canonicalize()
            .expect("canonical");
        for checkout in checkouts.lines().map(PathBuf::from) {
            assert_eq!(checkout, regression_checkout);
        }
        // The operator's checkout never moved.
        assert_eq!(git(path, &["rev-parse", "HEAD"]), head);
        assert_eq!(git(path, &["symbolic-ref", "--short", "HEAD"]), "main");
        assert_eq!(git(path, &["status", "--porcelain"]), status);
        assert!(!path.join("plan-a.txt").exists());
        // The record names the batch and the delivered commit.
        let record = batch.record(&receipts[1]);
        assert_eq!(record["branch"], "roko/batch/run-1");
        assert_eq!(record["base_oid"], head.as_str());
        assert_eq!(record["state"], "delivered");
    }

    /// spec-f830c4: a run creates its batch at `HEAD`, and a resumed run
    /// continues the batch its checkpoints recorded, while that branch exists.
    #[tokio::test]
    async fn batch_branch_is_created_at_head_and_continued_on_resume() {
        let repo = repo_with_plan_branches();
        let path = repo.path();
        let head = git(path, &["rev-parse", "HEAD"]);
        let batch = BatchIntegration::open(path, "run-2", "roko/batch/run-2")
            .await
            .expect("batch");
        let tip = plan_branch_tip(path, "plan-a").await.expect("plan branch");
        let backend = GitDeliveryBackend::new(path.to_path_buf()).with_regression_steps(Vec::new());
        let receipt = batch
            .deliver(
                service(&batch, backend),
                batch.request("plan-a", tip.clone()),
                None,
                |_| {},
            )
            .await
            .expect("delivery runs");
        assert_eq!(receipt.state, CompletionDeliveryState::Delivered);
        assert_eq!(git(path, &["rev-parse", "roko/batch/run-2"]), tip);
        assert_ne!(tip, head);

        // Opening the run's batch again continues it where it is.
        let resumed = BatchIntegration::open(path, "run-2", "roko/batch/run-2")
            .await
            .expect("batch");
        assert_eq!(git(path, &["rev-parse", "roko/batch/run-2"]), tip);
        assert_eq!(resumed.record(&receipt)["base_oid"], tip.as_str());

        // A resumed run finds the batch its checkpoints recorded.
        for (plan, branch) in [
            ("plan-a", "roko/batch/run-2"),
            ("plan-b", "roko/batch/gone"),
        ] {
            let dir = path.join(".roko/state/graph").join(plan);
            std::fs::create_dir_all(&dir).expect("checkpoint dir");
            let manifest = serde_json::json!({
                "extensions": {"roko.batch@1": {"value": {"branch": branch}}}
            });
            std::fs::write(dir.join("checkpoint.json"), manifest.to_string()).expect("checkpoint");
        }
        assert_eq!(
            resumed_batch(path, &["plan-b", "plan-a"]).await,
            Some(("run-2".to_string(), "roko/batch/run-2".to_string()))
        );
        assert_eq!(resumed_batch(path, &["plan-b"]).await, None);
    }

    /// gap-b67fdd: a new run's batch branch is named from its plans,
    /// `roko/work/<slug>`, so the merge command it ends with reads like a
    /// person wrote it. A run that starts while that branch exists gets
    /// `roko/work/<slug>-2`; a resumed run continues the branch its batch
    /// record names, with the record's run, though the name doesn't say it;
    /// and a run that can't make the name keeps `roko/batch/<run-id>`.
    #[tokio::test]
    async fn a_batch_branch_is_named_from_its_plans() {
        use crate::runner::plan_loader::Plan;
        use crate::task_parser::TasksFile;

        let repo = repo_with_plan_branches();
        let path = repo.path();
        let plan = |id: &str, title: Option<&str>| Plan {
            id: id.to_string(),
            dir: path.join("plans").join(id),
            tasks: TasksFile::parse_str(&format!(
                "[meta]\nplan = \"{id}\"\n{}\n[[task]]\nid = \"T1\"\ntitle = \"One task\"\n",
                title
                    .map(|title| format!("title = \"{title}\""))
                    .unwrap_or_default()
            ))
            .expect("tasks.toml"),
        };
        assert_eq!(
            batch_slug(
                &[plan("greeting", None)],
                &path.join("plans/greeting"),
                path
            ),
            "greeting"
        );
        assert_eq!(
            batch_slug(
                &[plan("01-alpha", None), plan("02-beta", None)],
                &path.join("plans/Portal Programme"),
                path
            ),
            "portal-programme"
        );
        // A one-task run is named by its request.
        let request = "Give greeting.py a farewell(name) function that returns 'goodbye, <name>'";
        assert_eq!(
            batch_slug(
                &[plan("run-20261112-093324-232", Some(request))],
                &path.join(".roko/runs/run-20261112-093324-232"),
                path
            ),
            "give-greeting-py-a-farewell-name"
        );
        assert_eq!(slug("…"), "run");

        let head = git(path, &["rev-parse", "HEAD"]);
        let first = BatchIntegration::create(path, "graph-dd2189fe", "greeting")
            .await
            .expect("batch");
        assert_eq!(first.branch(), "roko/work/greeting");
        assert_eq!(first.run_id(), "graph-dd2189fe");
        assert_eq!(git(path, &["rev-parse", "roko/work/greeting"]), head);
        let second = BatchIntegration::create(path, "graph-0b7c2f9e", "greeting")
            .await
            .expect("batch");
        assert_eq!(second.branch(), "roko/work/greeting-2");

        let tip = plan_branch_tip(path, "plan-a").await.expect("plan branch");
        let backend = GitDeliveryBackend::new(path.to_path_buf()).with_regression_steps(Vec::new());
        let receipt = first
            .deliver(
                service(&first, backend),
                first.request("plan-a", tip),
                None,
                |_| {},
            )
            .await
            .expect("delivery runs");
        assert_eq!(receipt.state, CompletionDeliveryState::Delivered);
        assert_eq!(
            merge_command(path, first.branch()).await.as_deref(),
            Some("git merge --ff-only roko/work/greeting")
        );

        let dir = path.join(".roko/state/graph/greeting");
        std::fs::create_dir_all(&dir).expect("checkpoint dir");
        let manifest = serde_json::json!({
            "extensions": {"roko.batch@1": {"value": first.record(&receipt)}}
        });
        std::fs::write(dir.join("checkpoint.json"), manifest.to_string()).expect("checkpoint");
        let (run_id, branch) = resumed_batch(path, &["greeting"])
            .await
            .expect("resumed batch");
        assert_eq!(
            (run_id.as_str(), branch.as_str()),
            ("graph-dd2189fe", "roko/work/greeting")
        );
        let resumed = BatchIntegration::open(path, &run_id, &branch)
            .await
            .expect("batch");
        assert!(!resumed.created);
        assert_eq!(resumed.branch(), "roko/work/greeting");

        // A branch named `roko/work` leaves no room under it.
        let other = repo_with_plan_branches();
        git(other.path(), &["branch", "roko/work"]);
        let fallback = BatchIntegration::create(other.path(), "run-x", "greeting")
            .await
            .expect("batch");
        assert_eq!(fallback.branch(), "roko/batch/run-x");
    }

    /// spec-f830c4: promoting a delivered batch moves a target that is not
    /// checked out and tags the promoted commit `roko/run/<run-id>`. A target
    /// checked out in the operator's checkout never moves: the promotion is
    /// parked, and still tagged.
    #[tokio::test]
    async fn promotion_moves_the_target_and_tags_the_run() {
        let repo = repo_with_plan_branches();
        let path = repo.path();
        let main = git(path, &["rev-parse", "main"]);
        git(path, &["branch", "release", "main"]);
        for (run, target) in [("run-p1", "release"), ("run-p2", "main")] {
            let branch = format!("{BATCH_BRANCH_PREFIX}{run}");
            let batch = BatchIntegration::open(path, run, &branch)
                .await
                .expect("batch");
            let tip = plan_branch_tip(path, "plan-a").await.expect("plan branch");
            let backend =
                GitDeliveryBackend::new(path.to_path_buf()).with_regression_steps(Vec::new());
            let receipt = batch
                .deliver(
                    service(&batch, backend),
                    batch.request("plan-a", tip.clone()),
                    None,
                    |_| {},
                )
                .await
                .expect("delivery runs");
            assert_eq!(receipt.state, CompletionDeliveryState::Delivered);

            let promotion = batch.promote(target).await.expect("promotion");

            let tag = format!("roko/run/{run}");
            assert_eq!(promotion.tag, tag);
            assert_eq!(promotion.commit, tip);
            assert_eq!(git(path, &["rev-parse", &format!("{tag}^{{commit}}")]), tip);
            assert_eq!(
                git(path, &["cat-file", "-t", &tag]),
                "tag",
                "an annotated tag"
            );
            if target == "release" {
                assert!(promotion.moved, "{}", promotion.summary);
                assert_eq!(git(path, &["rev-parse", "release"]), tip);
            } else {
                assert!(!promotion.moved, "{}", promotion.summary);
                assert_eq!(git(path, &["rev-parse", "main"]), main);
                let parked = format!("refs/roko/delivered/run-{run}");
                assert_eq!(git(path, &["rev-parse", &parked]), tip);
            }
            // Promoting again changes nothing.
            assert_eq!(batch.promote(target).await.expect("again").commit, tip);
        }
    }

    /// gap-4ec59f: the end of a run names the command that takes its batch
    /// into the operator's checkout: a fast-forward while the checkout is
    /// still behind the batch, a merge once it moved, and nothing once the
    /// checkout has the batch's work or the branch is gone.
    #[tokio::test]
    async fn merge_command_fast_forwards_until_the_checkout_moves() {
        let repo = repo_with_plan_branches();
        let path = repo.path();
        let batch = BatchIntegration::open(path, "run-m", "roko/batch/run-m")
            .await
            .expect("batch");
        assert_eq!(batch.merge_command().await, None, "nothing delivered yet");

        let tip = plan_branch_tip(path, "plan-a").await.expect("plan branch");
        let backend = GitDeliveryBackend::new(path.to_path_buf()).with_regression_steps(Vec::new());
        let receipt = batch
            .deliver(
                service(&batch, backend),
                batch.request("plan-a", tip),
                None,
                |_| {},
            )
            .await
            .expect("delivery runs");
        assert_eq!(receipt.state, CompletionDeliveryState::Delivered);
        assert_eq!(
            batch.merge_command().await.as_deref(),
            Some("git merge --ff-only roko/batch/run-m")
        );

        // The operator committed since the run started.
        std::fs::write(path.join("operator.txt"), "operator\n").expect("write");
        git(path, &["add", "operator.txt"]);
        git(path, &["commit", "--quiet", "-m", "operator"]);
        assert_eq!(
            batch.merge_command().await.as_deref(),
            Some("git merge roko/batch/run-m")
        );

        git(path, &["merge", "--quiet", "--no-edit", "roko/batch/run-m"]);
        assert_eq!(batch.merge_command().await, None, "already taken");
        assert_eq!(merge_command(path, "roko/batch/gone").await, None);
    }

    /// PERF-06: the merge commands read for every branch at once are
    /// [`merge_command`]'s, branch by branch: nothing for a branch the
    /// checkout has or that is gone, a fast-forward for one ahead of it, a
    /// merge for one that went its own way; and nothing anywhere outside a
    /// checkout.
    #[tokio::test]
    async fn merge_commands_read_at_once_are_merge_commands() {
        let repo = repo_with_plan_branches();
        let path = repo.path();
        let branches = [
            "main",
            "roko/plan/plan-a",
            "roko/plan/plan-b",
            "roko/batch/gone",
        ];
        let answers = || async {
            let read = MergeCommands::read(path).await;
            let mut answers = Vec::new();
            for branch in branches {
                let one = merge_command(path, branch).await;
                assert_eq!(read.of(branch), one, "{branch}");
                answers.push(one);
            }
            answers
        };
        let ff = |branch: &str| Some(format!("git merge --ff-only {branch}"));
        let merge = |branch: &str| Some(format!("git merge {branch}"));

        assert_eq!(
            answers().await,
            [None, ff("roko/plan/plan-a"), ff("roko/plan/plan-b"), None]
        );
        // The operator committed, then took plan-a's work.
        std::fs::write(path.join("operator.txt"), "operator\n").expect("write");
        git(path, &["add", "operator.txt"]);
        git(path, &["commit", "--quiet", "-m", "operator"]);
        assert_eq!(
            answers().await,
            [
                None,
                merge("roko/plan/plan-a"),
                merge("roko/plan/plan-b"),
                None
            ]
        );
        git(path, &["merge", "--quiet", "--no-edit", "roko/plan/plan-a"]);
        assert_eq!(
            answers().await,
            [None, None, merge("roko/plan/plan-b"), None]
        );

        let elsewhere = tempfile::tempdir().expect("not a checkout");
        let read = MergeCommands::read(elsewhere.path()).await;
        assert_eq!(read.of("roko/plan/plan-a"), None);
    }

    /// Counts the merges, regression checks, target moves and publications
    /// it is asked for; each succeeds.
    #[derive(Debug, Default)]
    struct CountingBackend {
        merges: AtomicUsize,
        regressions: AtomicUsize,
        moves: AtomicUsize,
        publishes: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl DeliveryBackend for CountingBackend {
        async fn merge(&self, request: &CompletionDeliveryRequest) -> DeliveryMergeOutcome {
            self.merges.fetch_add(1, Ordering::SeqCst);
            DeliveryMergeOutcome {
                merged: true,
                merge_commit: Some(request.commit_oid.clone()),
                target_tip: None,
                summary: "merged".to_string(),
            }
        }

        async fn move_target(
            &self,
            _request: &CompletionDeliveryRequest,
            _merge_commit: &str,
            _target_tip: Option<&str>,
        ) -> DeliveryMoveOutcome {
            self.moves.fetch_add(1, Ordering::SeqCst);
            DeliveryMoveOutcome {
                moved: true,
                summary: "moved".to_string(),
            }
        }

        async fn run_regression(
            &self,
            _request: &CompletionDeliveryRequest,
            _merge_commit: &str,
        ) -> DeliveryRegressionOutcome {
            self.regressions.fetch_add(1, Ordering::SeqCst);
            DeliveryRegressionOutcome {
                passed: true,
                summary: "passed".to_string(),
                evidence_ref: None,
                checks: Vec::new(),
                stopped_by: None,
                build_trees: None,
            }
        }

        async fn publish(
            &self,
            request: &CompletionDeliveryRequest,
            _merge_commit: &str,
        ) -> DeliveryPublicationOutcome {
            self.publishes.fetch_add(1, Ordering::SeqCst);
            DeliveryPublicationOutcome {
                published: true,
                publication_ref: Some(format!("refs/heads/{}", request.branch)),
                summary: "published".to_string(),
            }
        }
    }

    /// spec-f830c4: a resumed run continues a recorded delivery. One that
    /// stopped after its merge only reruns its regression check before it
    /// moves the batch, one whose check passed only moves the batch
    /// (bug-700d7c), a delivered one does nothing, and a failed one is
    /// delivered afresh. A publishing delivery publishes once: one whose
    /// check passed moves the batch and publishes, and one that died after
    /// its push or pull request, before it recorded `Delivered`, publishes
    /// nothing again (TQ-10).
    #[tokio::test]
    async fn a_resumed_delivery_continues_after_its_merge() {
        let repo = repo_with_plan_branches();
        let batch = BatchIntegration::open(repo.path(), "run-3", "roko/batch/run-3")
            .await
            .expect("batch");
        let request = |publish: bool| CompletionDeliveryRequest {
            publish,
            ..batch.request("plan-a", "a".repeat(40))
        };
        let recorded = |states: &[CompletionDeliveryState], publish: bool| {
            let mut receipt = CompletionDeliveryReceiptV1::prepared(request(publish));
            for state in states {
                receipt.advance(*state).expect("advance");
            }
            receipt.merge_commit = Some("b".repeat(40));
            receipt
        };
        use CompletionDeliveryState::{
            Conflict, Delivered, Merged, Published, Queued, RegressionPassed,
        };
        for (states, publish, merges, regressions, moves, publishes) in [
            (vec![Queued, Merged], false, 0, 1, 1, 0),
            (vec![Queued, Merged, RegressionPassed], false, 0, 0, 1, 0),
            (
                vec![Queued, Merged, RegressionPassed, Delivered],
                false,
                0,
                0,
                0,
                0,
            ),
            (vec![Queued, Conflict], false, 1, 1, 1, 0),
            (vec![Queued, Merged, RegressionPassed], true, 0, 0, 1, 1),
            (
                vec![Queued, Merged, RegressionPassed, Published],
                true,
                0,
                0,
                0,
                0,
            ),
        ] {
            let batch = BatchIntegration::open(repo.path(), "run-3", "roko/batch/run-3")
                .await
                .expect("batch");
            let backend = Arc::new(CountingBackend::default());
            let service = CliCompletionDeliveryService::with_store(
                batch.store().clone(),
                Arc::clone(&backend) as Arc<dyn DeliveryBackend>,
            );
            let receipt = batch
                .deliver(
                    service,
                    request(publish),
                    Some(recorded(&states, publish)),
                    |_| {},
                )
                .await
                .expect("delivery runs");
            assert_eq!(receipt.state, Delivered, "{states:?}");
            assert_eq!(
                (
                    backend.merges.load(Ordering::SeqCst),
                    backend.regressions.load(Ordering::SeqCst),
                    backend.moves.load(Ordering::SeqCst),
                    backend.publishes.load(Ordering::SeqCst)
                ),
                (merges, regressions, moves, publishes),
                "{states:?}, publish: {publish}"
            );
        }
        drop(batch);
    }

    /// bug-f6d1a3: each state a delivery reaches is recorded before it takes
    /// its next step: the merge before its regression check runs, the passed
    /// check before the batch moves. A run that dies between two steps so
    /// leaves the first on record for its resume.
    #[tokio::test]
    async fn a_delivery_records_each_step_before_it_takes_the_next() {
        use CompletionDeliveryState::{Delivered, Merged, Queued, RegressionPassed};

        let repo = repo_with_plan_branches();
        let batch = BatchIntegration::open(repo.path(), "run-4", "roko/batch/run-4")
            .await
            .expect("batch");
        let backend = Arc::new(CountingBackend::default());
        let service = CliCompletionDeliveryService::with_store(
            batch.store().clone(),
            Arc::clone(&backend) as Arc<dyn DeliveryBackend>,
        );
        let mut steps = Vec::new();

        let receipt = batch
            .deliver(
                service,
                batch.request("plan-a", "a".repeat(40)),
                None,
                |step| {
                    steps.push((
                        step.state,
                        backend.regressions.load(Ordering::SeqCst),
                        backend.moves.load(Ordering::SeqCst),
                    ));
                },
            )
            .await
            .expect("delivery runs");

        assert_eq!(receipt.state, Delivered);
        assert_eq!(
            steps,
            [
                (Queued, 0, 0),
                (Merged, 0, 0),
                (RegressionPassed, 1, 0),
                (Delivered, 1, 1)
            ]
        );
    }

    /// Wait until `path` exists, for at most 60 s.
    async fn wait_for_file(path: &Path) {
        for _ in 0..1200 {
            if path.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{} never appeared", path.display());
    }

    /// bug-700d7c: a delivery moves the run's batch branch only once the
    /// plan's whole-plan check passed. While the check runs, the branch is at
    /// its old tip, so an attempt that another plan starts from it then starts
    /// there, not from the unchecked merge. A check that fails leaves the
    /// branch where it was: it never points at the failed merge, so nothing
    /// can start from it. A check that passes moves the branch to the merge.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn delivery_moves_the_run_branch_only_after_its_check_passes() {
        let repo = repo_with_plan_branches();
        let path = repo.path();
        let scratch = tempfile::tempdir().expect("scratch");
        let batch = BatchIntegration::open(path, "run-order", "roko/batch/run-order")
            .await
            .expect("batch");
        let branch_ref = "refs/heads/roko/batch/run-order";
        let base = git(path, &["rev-parse", branch_ref]);
        // As in a plan run, an attempt of a plan with no accepted work starts
        // from the batch branch.
        let worktrees = WorktreeManager::new(WorktreeConfig {
            repo_root: path.to_path_buf(),
            base_branch: batch.branch().to_string(),
            worktrees_root: scratch.path().join("worktrees"),
            max_live: None,
            idle_ttl: Duration::from_secs(3600),
        });

        // plan-a's check passes, and then plan-b's fails. Each records where
        // the batch branch is while it runs, and waits until another plan's
        // attempt has started.
        let mut delivered = Vec::new();
        for (attempt, plan, passes) in [(1, "plan-a", true), (2, "plan-b", false)] {
            let [seen, running, release] = ["seen", "running", "release"]
                .map(|name| scratch.path().join(format!("{plan}.{name}")));
            let step = format!(
                "git rev-parse {branch_ref} > '{seen}' && touch '{running}' && i=0 && \
                 while [ ! -e '{release}' ] && [ $i -lt 1200 ]; do sleep 0.05; i=$((i+1)); done; \
                 test -e '{release}' && {verdict}",
                seen = seen.display(),
                running = running.display(),
                release = release.display(),
                verdict = if passes { "true" } else { "false" },
            );
            let backend = GitDeliveryBackend::new(path.to_path_buf())
                .with_regression_steps(shell_steps([step]));
            let delivering = service(&batch, backend);
            let before = git(path, &["rev-parse", branch_ref]);
            let verified = plan_branch_tip(path, plan).await.expect("plan branch");

            let delivery = batch.deliver(delivering, batch.request(plan, verified), None, |_| {});
            let other_plan = async {
                wait_for_file(&running).await;
                let started = worktrees
                    .create_for_attempt("plan-c", "T1", attempt)
                    .await
                    .expect("another plan's attempt starts during the check");
                std::fs::write(&release, "").expect("let the check end");
                started
            };
            let (receipt, started) = tokio::join!(delivery, other_plan);

            let receipt = receipt.expect("delivery runs");
            let merge = receipt.merge_commit.clone().expect("the merge");
            assert_ne!(merge, before, "{plan}");
            let during = std::fs::read_to_string(&seen).expect("the check ran");
            assert_eq!(
                during.trim(),
                before,
                "{plan}: the batch moved during its check"
            );
            assert_eq!(
                started.base_commit.as_deref(),
                Some(before.as_str()),
                "{plan}: an attempt that started during the check got the unchecked merge"
            );
            let after = git(path, &["rev-parse", branch_ref]);
            if passes {
                assert_eq!(
                    receipt.state,
                    CompletionDeliveryState::Delivered,
                    "{plan}: {:?}",
                    receipt.error
                );
                assert_eq!(after, merge, "{plan}: a passed check moves the batch");
                delivered.push(merge);
            } else {
                assert_eq!(
                    receipt.state,
                    CompletionDeliveryState::RegressionFailed,
                    "{plan}: {:?}",
                    receipt.error
                );
                assert_eq!(
                    after, before,
                    "{plan}: a failed check leaves the batch alone"
                );
                let reached = std::process::Command::new("git")
                    .args(["merge-base", "--is-ancestor", &merge, branch_ref])
                    .current_dir(path)
                    .env_remove("GIT_DIR")
                    .env_remove("GIT_WORK_TREE")
                    .status()
                    .expect("git merge-base");
                assert!(
                    !reached.success(),
                    "{plan}: the failed merge is in the batch"
                );
            }
        }

        // Every commit the batch branch ever pointed at is its base or a merge
        // whose check passed: its reflog never names plan-b's merge.
        let held = git(path, &["log", "--walk-reflogs", "--format=%H", branch_ref]);
        let held: Vec<&str> = held.lines().collect();
        assert_eq!(held, [delivered[0].as_str(), base.as_str()]);
    }
}

//! CLI adapter implementing [`CompletionDeliveryService`] for graph-executed plans.
//!
//! This module bridges the graph-layer delivery port to git: a merge computed
//! with plumbing, a regression check of that merge in the repository's
//! regression checkout, a compare-and-swap that moves the target branch to the
//! merge once the check passed, and a `git push` for publication. None of them
//! touches the user's checkout (see [`GitDeliveryBackend`]).
//!
//! The service advances through the fixed state sequence:
//!   `Prepared -> Queued -> Merged -> RegressionPassed -> Published -> Delivered`
//!
//! A `Merged` delivery holds its merge commit while the target stays where it
//! was. The target moves to the merge in `RegressionPassed`, so it never points
//! at a merge whose check has not passed, and nothing can start from one
//! (bug-700d7c).
//!
//! When `publish=false`, the `Published` state is skipped. Conflict, regression
//! failure, and publication failure are terminal. The service hands every
//! state transition to its [`DeliveryJournal`] and waits until the journal's
//! reader recorded it, the plan's checkpoint under `roko.delivery@1`, before
//! it takes the next step (bug-f6d1a3). A run that dies mid-delivery so
//! leaves the step it reached on record, and its resume continues at the
//! first unproved step: a merge whose check never ended runs the check
//! again, and a checked merge the target already moved to is not checked
//! again. A delivery's start and the state it ended in are published on the
//! run's hub ([`DeliveryEvents`]).
//!
//! The adapter never writes the execution terminal state or releases a workspace
//! lease -- those are outer-controller concerns.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use roko_core::DashboardEvent;
use roko_graph::delivery::{
    CompletionDeliveryReceiptV1, CompletionDeliveryRequest, CompletionDeliveryService,
    CompletionDeliveryState, DELIVERY_EXTENSION_KEY, DeliveryError, DeliveryReceiptStore,
    delivery_extension_value,
};

#[cfg(test)]
use roko_graph::delivery::ReleasePolicy;
use tracing::{debug, info, warn};

use super::plan_check_events::PlanCheckEvents;
use super::plan_runner::PlanRunInterruptHandle;
use super::plan_verify::{CheckRun, StepEnd, run_steps, timed_out, with_fail_msg};
use crate::runner::merge::{MergeTree, git_command, git_merge_tree, git_output};
use crate::runner::tui_bridge::TuiBridge;
use crate::task_parser::VerifyStep;

// ---------------------------------------------------------------------------
// Merge backend port (subset of runner::merge for this service)
// ---------------------------------------------------------------------------

/// Outcome of a merge-phase operation.
#[derive(Debug, Clone)]
pub struct DeliveryMergeOutcome {
    /// Whether the merge was made. The target has not moved to it yet: it
    /// moves only once the merge's regression check passed
    /// ([`DeliveryBackend::move_target`]).
    pub merged: bool,
    /// Git OID of the merge commit (if successful).
    pub merge_commit: Option<String>,
    /// The target's tip the merge was made on, which the target moves from
    /// (bug-700d7c).
    pub target_tip: Option<String>,
    /// Human-readable summary.
    pub summary: String,
}

/// Outcome of moving the target branch to a checked merge.
#[derive(Debug, Clone)]
pub struct DeliveryMoveOutcome {
    /// Whether the target has the merge now: it moved there, or already had
    /// it.
    pub moved: bool,
    /// Human-readable summary.
    pub summary: String,
}

/// Receipt extension holding the target's tip a delivery's merge was made on
/// ([`DeliveryMergeOutcome::target_tip`]): once the merge's check passed, the
/// target moves from it to the merge by compare-and-swap, which a resumed run
/// still can (bug-700d7c).
pub const DELIVERY_TARGET_TIP_EXTENSION: &str = "roko.delivery.target_tip@1";

/// Outcome of a regression-phase operation.
#[derive(Debug, Clone)]
pub struct DeliveryRegressionOutcome {
    /// Whether the regression gate passed.
    pub passed: bool,
    /// Human-readable summary.
    pub summary: String,
    /// Optional path to regression evidence (log file, etc.).
    pub evidence_ref: Option<String>,
    /// The checks that ran, in order, up to the first that failed; the
    /// receipt keeps them under [`DELIVERY_CHECKS_EXTENSION`].
    pub checks: Vec<DeliveryCheck>,
    /// What stopped the check before it ended, such as `cancel` (bug-7b62ff):
    /// the delivery is then cancelled, not failed.
    pub stopped_by: Option<String>,
    /// What the check started from, when it ran; the receipt keeps it under
    /// [`DELIVERY_BUILD_TREES_EXTENSION`], passed or failed (bug-2f70cd).
    pub build_trees: Option<DeliveryBuildTrees>,
}

/// Receipt extension holding the [`DeliveryCheck`]s of a delivery's
/// whole-plan check (backlog 3111).
pub const DELIVERY_CHECKS_EXTENSION: &str = "roko.delivery.checks@1";

/// Receipt extension holding what a delivery's whole-plan check started
/// from, a [`DeliveryBuildTrees`] (bug-2f70cd).
pub const DELIVERY_BUILD_TREES_EXTENSION: &str = "roko.delivery.build_trees@1";

/// What a delivery's whole-plan check started from (gap-dc24dd), as its
/// receipt records it, whether the check passed or failed (bug-2f70cd).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeliveryBuildTrees {
    /// Whether it was a cold check (`[meta] cold_verify`): from no build
    /// trees and an empty cargo target dir.
    pub cold: bool,
    /// The build trees it started from, as its check log's first line says
    /// them.
    pub started_from: String,
}

/// The most output lines a [`DeliveryCheck`] keeps; its evidence log keeps
/// all of them.
const CHECK_TAIL_LINES: usize = 40;

/// One command of a delivery's whole-plan check, as its receipt records it
/// (backlog 3111).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeliveryCheck {
    /// The step's shell command, as it ran.
    pub command: String,
    /// Where it came from: `authored` (the plan's `[meta] verify`),
    /// `cargo-default` (the default whole-plan check of a Cargo workspace),
    /// or `default` when the backend was not told.
    pub source: String,
    /// Its exit code; `None` when a signal ended it, its timeout among them
    /// (its `output_tail` then says `timed out after Ns`).
    pub exit_code: Option<i32>,
    /// How long it ran, in milliseconds.
    pub duration_ms: u64,
    /// The last [`CHECK_TAIL_LINES`] lines it wrote, stdout then stderr.
    pub output_tail: String,
    /// What stopped it before it ended, such as `cancel` or `SIGINT`, when
    /// the run was asked to stop (bug-7b62ff); its `exit_code` is then
    /// `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<String>,
}

/// Outcome of a publication-phase operation.
#[derive(Debug, Clone)]
pub struct DeliveryPublicationOutcome {
    /// Whether publication succeeded.
    pub published: bool,
    /// Remote reference (PR URL, branch push ref, etc.).
    pub publication_ref: Option<String>,
    /// Human-readable summary.
    pub summary: String,
}

/// Backend trait for the merge/regression/publication phases.
///
/// This lets tests inject fakes without depending on git or GitHub.
#[async_trait::async_trait]
pub trait DeliveryBackend: Send + Sync + std::fmt::Debug {
    /// Make the merge of the request's verified commit (`commit_oid`) into
    /// the target branch's tip, without moving the target: it moves only once
    /// the merge's regression check passed (bug-700d7c).
    async fn merge(&self, request: &CompletionDeliveryRequest) -> DeliveryMergeOutcome;

    /// Run the post-merge regression gate against `merge_commit`.
    async fn run_regression(
        &self,
        request: &CompletionDeliveryRequest,
        merge_commit: &str,
    ) -> DeliveryRegressionOutcome;

    /// Move the target branch to `merge_commit`, whose regression check
    /// passed, from `target_tip`, the tip the merge was made on
    /// (bug-700d7c). A target that already has `merge_commit` stays where it
    /// is.
    async fn move_target(
        &self,
        request: &CompletionDeliveryRequest,
        merge_commit: &str,
        target_tip: Option<&str>,
    ) -> DeliveryMoveOutcome;

    /// Publish to GitHub (push branch, create/update PR, etc.).
    async fn publish(
        &self,
        request: &CompletionDeliveryRequest,
        merge_commit: &str,
    ) -> DeliveryPublicationOutcome;
}

// ---------------------------------------------------------------------------
// Git backend
// ---------------------------------------------------------------------------

/// Production backend: merges with git plumbing, runs the regression check in
/// the repository's detached regression checkout, and publishes with
/// `git push`.
///
/// It never runs `checkout`, `switch`, `merge` or `reset` in `workdir`, and
/// never changes the files, index or HEAD of any existing worktree:
///
/// - The merge is computed in the object database (`merge-tree`,
///   `commit-tree`) and checked in the regression checkout while the target
///   branch stays where it was. Only once the check passed does the target
///   move, by compare-and-swap (`update-ref <ref> <new> <old>`) from the tip
///   the merge was made on (bug-700d7c). So the target never points at a
///   merge whose check failed, and nothing that starts from the target while
///   the check runs, such as another plan's attempt, gets the unchecked
///   merge. A target that moved in the meantime is left alone.
/// - A target that is checked out anywhere never moves, because its checkout
///   would no longer match its HEAD. The merge fails closed, and the result
///   is parked at `refs/roko/delivered/<plan_id>`.
///
/// The service's merge slot serializes deliveries; the compare-and-swap
/// guards against every other writer.
#[derive(Debug)]
pub struct GitDeliveryBackend {
    workdir: PathBuf,
    /// The regression check: the plan's whole-plan check steps, run in order
    /// through [`run_steps`], each within its own timeout. Empty when no
    /// check is configured.
    regression: Vec<VerifyStep>,
    /// Where the regression's cargo builds (`CARGO_TARGET_DIR`): outside its
    /// checkout, which it outlives, so the next delivery starts warm, and
    /// used by no other checkout ([`regression_target_dir`], bug-be2a53). A
    /// cold check empties it first.
    regression_target_dir: PathBuf,
    /// Where the regression commands came from, for their
    /// [`DeliveryCheck::source`].
    regression_source: String,
    /// What the regression commands inherit beyond the gate allowlist
    /// (`[gates] env_passthrough`).
    env_passthrough: Vec<String>,
    /// The environment the regression commands inherit from in place of
    /// roko's own, in tests.
    parent_env: Option<Vec<(String, OsString)>>,
    /// Publishes each regression command's start, heartbeats and end
    /// (gap-6b6ec1).
    check_events: PlanCheckEvents,
    /// The run's stop request: a regression command still running when it
    /// comes is killed with its process group (bug-7b62ff).
    stop: PlanRunInterruptHandle,
    /// `[gates] warm_build_dirs`: the person's checkout's build trees a
    /// regression checkout gets a warm copy of (gap-dc24dd). `None` gives
    /// every git-ignored CMake build tree, `[]` none.
    warm_build_dirs: Option<Vec<String>>,
    /// Whether the regression check starts from no build trees at all, and an
    /// empty cargo target dir (`[meta] cold_verify`, gap-dc24dd).
    cold: bool,
}

impl GitDeliveryBackend {
    /// Create a git-backed delivery backend for the repository at `workdir`,
    /// with no regression check until [`Self::with_regression_steps`] gives
    /// it one.
    ///
    /// The regression builds in a target dir of its own,
    /// [`regression_target_dir`], whatever `CARGO_TARGET_DIR` says
    /// (bug-be2a53).
    #[must_use]
    pub fn new(workdir: PathBuf) -> Self {
        let regression_target_dir = regression_target_dir(&workdir);
        Self {
            workdir,
            regression: Vec::new(),
            regression_target_dir,
            regression_source: "default".to_string(),
            env_passthrough: Vec::new(),
            parent_env: None,
            check_events: PlanCheckEvents::none(),
            stop: PlanRunInterruptHandle::default(),
            warm_build_dirs: None,
            cold: false,
        }
    }

    /// Give the regression checkout a warm copy of the person's checkout's
    /// build trees `dirs` names (`[gates] warm_build_dirs`, gap-dc24dd):
    /// `None`, every git-ignored CMake build tree; `[]`, none.
    #[must_use]
    pub fn with_warm_build_dirs(mut self, dirs: Option<Vec<String>>) -> Self {
        self.warm_build_dirs = dirs;
        self
    }

    /// Run the regression check from no build trees at all, when `cold`
    /// (`[meta] cold_verify`, gap-dc24dd): none given, the checkout's own
    /// removed, and the regression's cargo target dir emptied.
    #[must_use]
    pub const fn with_cold_check(mut self, cold: bool) -> Self {
        self.cold = cold;
        self
    }

    /// Stop the regression check when `stop` asks the run to stop: the
    /// running command and everything it started are killed, and the check
    /// ends with what stopped it (bug-7b62ff).
    #[must_use]
    pub fn with_stop(mut self, stop: PlanRunInterruptHandle) -> Self {
        self.stop = stop;
        self
    }

    /// Publish each regression command's start, heartbeats and end through
    /// `events` (gap-6b6ec1).
    #[must_use]
    pub fn with_check_events(mut self, events: PlanCheckEvents) -> Self {
        self.check_events = events;
        self
    }

    /// Say where the regression commands came from, `authored` or
    /// `cargo-default`, for the receipt's [`DeliveryCheck`]s.
    #[must_use]
    pub fn with_regression_source(mut self, source: impl Into<String>) -> Self {
        self.regression_source = source.into();
        self
    }

    /// Give the post-merge regression `steps`, a plan's whole-plan check
    /// (its `[meta] verify`, or the Cargo default): run in order (`sh -c`) in
    /// the regression checkout, at the merge commit, each within its timeout
    /// and with its `fail_msg` in the receipt's error (bug-f72838). With
    /// none, the delivery runs no regression check, and its summary says so.
    #[must_use]
    pub fn with_regression_steps(mut self, steps: Vec<VerifyStep>) -> Self {
        self.regression = steps;
        self
    }

    /// Replace the regression's target dir: one no other checkout builds in
    /// (bug-be2a53), which a cold check ([`Self::with_cold_check`]) empties.
    /// A relative dir is taken from `workdir`, never from the regression
    /// checkout; an empty one keeps the default.
    #[must_use]
    pub fn with_regression_target_dir(mut self, target_dir: PathBuf) -> Self {
        self.regression_target_dir = if target_dir.as_os_str().is_empty() {
            regression_target_dir(&self.workdir)
        } else if target_dir.is_relative() {
            self.workdir.join(target_dir)
        } else {
            target_dir
        };
        self
    }

    /// Let the regression commands inherit `names` (`[gates]
    /// env_passthrough`) beyond what the gate policy admits.
    #[must_use]
    pub fn with_env_passthrough(mut self, names: Vec<String>) -> Self {
        self.env_passthrough = names;
        self
    }

    /// Make the regression commands inherit from `vars` instead of roko's own
    /// environment. The gate policy filters them just the same.
    #[cfg(test)]
    #[must_use]
    fn with_parent_env(mut self, vars: Vec<(String, OsString)>) -> Self {
        self.parent_env = Some(vars);
        self
    }

    /// Make the merge of the request's verified commit into its target's tip
    /// with git plumbing only, and leave the target where it is: it moves to
    /// the merge only once the merge's check passed ([`Self::git_move_target`],
    /// bug-700d7c). The outcome names the tip the merge was made on.
    ///
    /// The merged commit is `request.commit_oid`, the one the plan's gates
    /// verified, never whatever the branch holds now: commits added to the
    /// branch after verification wait for a delivery of their own. The
    /// verified commit must be on the branch; a branch rewritten since
    /// verification fails closed.
    ///
    /// No ref changes, apart from the parked result for a checked-out target.
    /// `Err` carries the summary of a merge that did not happen.
    async fn git_merge(
        &self,
        request: &CompletionDeliveryRequest,
    ) -> Result<DeliveryMergeOutcome, String> {
        let workdir = self.workdir.as_path();
        let (branch, target) = (&request.branch, &request.target_branch);
        let target_ref = format!("refs/heads/{target}");
        let old = resolve_commit(workdir, &target_ref)
            .await
            .map_err(|e| format!("target branch '{target}' does not resolve to a commit: {e}"))?;
        let head = resolve_commit(workdir, branch)
            .await
            .map_err(|e| format!("branch '{branch}' does not resolve to a commit: {e}"))?;
        let theirs = verified_commit(workdir, request, &head).await?;
        let later = if theirs == head {
            String::new()
        } else {
            format!(
                "; branch '{branch}' has moved on to {head}, and its later commits wait for a \
                 verified delivery of their own"
            )
        };

        if is_ancestor(workdir, &theirs, &old).await? {
            return Ok(DeliveryMergeOutcome {
                merged: true,
                merge_commit: Some(old.clone()),
                target_tip: Some(old),
                summary: format!(
                    "'{target}' already contains {theirs} of branch '{branch}'{later}"
                ),
            });
        }
        let merge = if is_ancestor(workdir, &old, &theirs).await? {
            theirs.clone()
        } else {
            let tree = match git_merge_tree(workdir, &old, &theirs).await {
                Ok(MergeTree::Clean { tree }) => tree,
                Ok(MergeTree::Conflicted { paths, .. }) => {
                    return Err(format!(
                        "merge conflict: branch '{branch}' into '{target}'; conflicted paths: {}",
                        paths.join(", ")
                    ));
                }
                Err(e) => return Err(format!("git merge-tree failed (needs git 2.38+): {e}")),
            };
            let message = format!("Merge {theirs} of branch '{branch}' into {target}");
            git_output(
                workdir,
                &[
                    "commit-tree",
                    &tree,
                    "-p",
                    &old,
                    "-p",
                    &theirs,
                    "-m",
                    &message,
                ],
            )
            .await
            .map_err(|e| format!("git commit-tree failed: {e}"))?
            .trim()
            .to_string()
        };

        if let Some(checkout) = checked_out_at(workdir, &target_ref).await? {
            return Err(park_merge(workdir, request, &checkout, &merge).await);
        }

        Ok(DeliveryMergeOutcome {
            merged: true,
            merge_commit: Some(merge),
            target_tip: Some(old),
            summary: format!("merged {theirs} of branch '{branch}' into '{target}'{later}"),
        })
    }

    /// Move the request's target to `merge`, whose check passed, by
    /// compare-and-swap from `from`, the tip [`Self::git_merge`] made it on
    /// (bug-700d7c). A target that already has `merge` stays where it is: a
    /// merge that changed nothing, or a delivery a resumed run finishes. A
    /// target that moved since, or whose tip `from` is not known, is left
    /// alone, and one checked out anywhere is too, with the merge parked as
    /// [`Self::git_merge`] parks it.
    ///
    /// `Err` carries the summary of a move that did not happen. Apart from
    /// the parked merge, no ref has changed.
    async fn git_move_target(
        &self,
        request: &CompletionDeliveryRequest,
        merge: &str,
        from: Option<&str>,
    ) -> Result<String, String> {
        let workdir = self.workdir.as_path();
        let target = &request.target_branch;
        let target_ref = format!("refs/heads/{target}");
        let tip = resolve_commit(workdir, &target_ref)
            .await
            .map_err(|e| format!("target branch '{target}' does not resolve to a commit: {e}"))?;
        if is_ancestor(workdir, merge, &tip).await? {
            return Ok(format!("'{target}' already has {merge}"));
        }
        let Some(from) = from else {
            return Err(format!(
                "the tip of '{target}' that {merge} was made on is not recorded, so '{target}' \
                 was left alone"
            ));
        };
        if tip != from {
            return Err(format!(
                "'{target}' moved from {from} to {tip} during the delivery, so it was left alone"
            ));
        }
        if let Some(checkout) = checked_out_at(workdir, &target_ref).await? {
            return Err(park_merge(workdir, request, &checkout, merge).await);
        }
        let reflog = format!("roko delivery: merge {}", request.branch);
        git_output(
            workdir,
            &["update-ref", "-m", &reflog, &target_ref, merge, from],
        )
        .await
        .map_err(|e| format!("'{target}' moved during the delivery, so it was left alone: {e}"))?;
        Ok(format!("moved '{target}' to {merge}"))
    }

    /// Merge the request's verified commit into its target and move the
    /// target there at once, with no check in between. Promoting a run's
    /// batch, whose plans each passed their check, merges this way
    /// ([`super::batch::BatchIntegration::promote`]).
    pub(super) async fn merge_into_target(
        &self,
        request: &CompletionDeliveryRequest,
    ) -> DeliveryMergeOutcome {
        let merged = self.merge(request).await;
        let (true, Some(merge)) = (merged.merged, merged.merge_commit.clone()) else {
            return merged;
        };
        let moved = self
            .move_target(request, &merge, merged.target_tip.as_deref())
            .await;
        if moved.moved {
            return merged;
        }
        DeliveryMergeOutcome {
            merged: false,
            merge_commit: None,
            target_tip: merged.target_tip,
            summary: moved.summary,
        }
    }

    /// Run the regression steps, in order, in the repository's regression
    /// checkout ([`regression_checkout_path`]) reset to `commit`, never in
    /// `workdir`, through the plan check's step runner ([`run_steps`]).
    /// Returns a [`DeliveryCheck`] for each step that ran, stopping after the
    /// first that fails or runs out of time, and the full text of their
    /// output for the evidence log. The steps run the merged code the agents
    /// wrote, so they start from the environment verify steps get, without
    /// provider keys or the person's GitHub login. One whose environment
    /// cannot be set up does not run, and the delivery fails.
    ///
    /// The checkout stays for the next delivery (bug-8cf581): Cargo keys
    /// workspace crates by path, so at a stable path the next build reuses
    /// this one's output for every crate the commits share, and the target
    /// dir holds one set of artifacts instead of one per delivery. One
    /// delivery at a time uses it, across processes. The target dir is the
    /// checkout's alone ([`regression_target_dir`], bug-be2a53): in one that
    /// gates or the person's checkout build in too, cargo would take their
    /// build of a crate for the merge's whenever the checkout's copy is older.
    ///
    /// Each step leads a process group of its own. A stop request
    /// (`with_stop`) kills the running step's group and ends the check with a
    /// [`DeliveryCheck`] that says what stopped it; one that comes while
    /// another delivery holds the checkout ends the wait (bug-7b62ff). A step
    /// that runs past its timeout is killed the same way and fails the check
    /// (bug-f72838).
    async fn regression_output(
        &self,
        commit: &str,
    ) -> Result<(Vec<DeliveryCheck>, String, DeliveryBuildTrees), String> {
        let checkout = regression_checkout_path(&self.workdir);
        let _held = tokio::select! {
            held = lock_regression_checkout(&checkout) => held?,
            interrupt = self.stop.stopped() => {
                return Err(format!(
                    "{} stopped the post-merge regression check before it started",
                    interrupt.cause()
                ));
            }
        };
        self.reset_regression_checkout(&checkout, commit).await?;
        let build_trees = self.prepare_build_trees(&checkout).await?;

        let parent_env = self
            .parent_env
            .clone()
            .unwrap_or_else(roko_core::child_env::process_env);
        // The build output of earlier deliveries carries over, never that of
        // another checkout (bug-be2a53).
        let check = CheckRun {
            dir: &checkout,
            parent_env: &parent_env,
            passthrough: &self.env_passthrough,
            cargo_target_dir: Some(&self.regression_target_dir),
            events: &self.check_events,
            stop: &self.stop,
        };
        let runs = run_steps(&self.regression, &check).await;
        let mut checks = Vec::new();
        // The evidence log says which build trees the check started from
        // (gap-dc24dd).
        let mut log = format!("[{build_trees}]\n\n");
        for (step, run) in self.regression.iter().zip(&runs) {
            let ran = |exit_code, output_tail, stopped_by| DeliveryCheck {
                command: step.command.clone(),
                source: self.regression_source.clone(),
                exit_code,
                duration_ms: u64::try_from(run.elapsed.as_millis()).unwrap_or(u64::MAX),
                output_tail,
                stopped_by,
            };
            let (check, entry) = match &run.end {
                StepEnd::Exited(output) => {
                    let check = ran(output.status.code(), check_tail(output), None);
                    let entry = check_log(&check, output);
                    (check, entry)
                }
                // Its log entry reads as printing nothing, so it is not
                // handed back: it wrote nothing a try could go on.
                StepEnd::TimedOut(timeout) => (
                    ran(None, timed_out(*timeout), None),
                    format!(
                        "$ {}\n[timed out after {} ms]\n\n",
                        step.command,
                        timeout.as_millis()
                    ),
                ),
                StepEnd::Stopped(interrupt, reason) => (
                    ran(None, reason.clone(), Some(interrupt.label().to_string())),
                    format!("$ {}\n[{reason}]\n\n", step.command),
                ),
                StepEnd::NotRun(reason) => return Err(reason.clone()),
            };
            log.push_str(&entry);
            checks.push(check);
        }
        let build_trees = DeliveryBuildTrees {
            cold: self.cold,
            started_from: build_trees,
        };
        Ok((checks, log, build_trees))
    }

    /// The build trees the regression check at `checkout` starts from
    /// (gap-dc24dd), as its evidence log says them. Warm, the default: the
    /// checkout keeps the trees earlier deliveries built there and gets a
    /// warm copy of each of the person's checkout's trees it lacks
    /// (`give_build_trees`, as attempt worktrees get them, gap-6754ab), so the
    /// first delivery in a workspace does not build from nothing. Cold
    /// ([`Self::with_cold_check`]): every git-ignored file of the checkout is
    /// removed first, its build trees with it, and so is the regression's
    /// cargo target dir, and nothing is given, so the check builds the way a
    /// clean checkout does. What it builds warms the next delivery.
    async fn prepare_build_trees(&self, checkout: &Path) -> Result<String, String> {
        if self.cold {
            git_output(checkout, &["clean", "-ffdxq"])
                .await
                .map_err(|e| {
                    format!("failed to clear the regression checkout's build trees: {e}")
                })?;
            if let Err(e) = tokio::fs::remove_dir_all(&self.regression_target_dir).await
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(format!(
                    "failed to clear the regression's cargo target dir {}: {e}",
                    self.regression_target_dir.display()
                ));
            }
            return Ok(
                "a cold check: the regression checkout starts from no build trees and \
                       an empty cargo target dir"
                    .to_string(),
            );
        }
        let source = self.workdir.clone();
        let target = checkout.to_path_buf();
        let dirs = self.warm_build_dirs.clone();
        let given = tokio::task::spawn_blocking(move || {
            crate::orchestrator::worktree::give_build_trees(&source, &target, dirs.as_deref())
        })
        .await
        .unwrap_or_default();
        if !given.is_empty() {
            return Ok(format!(
                "a warm check: given warm copies of your checkout's build trees {}",
                tree_names(given.iter().map(|tree| tree.dir.as_path()))
            ));
        }
        let kept = crate::orchestrator::worktree::warm_build_dirs(checkout, None);
        Ok(if kept.is_empty() {
            "a warm check: neither the regression checkout nor your checkout has build trees"
                .to_string()
        } else {
            format!(
                "a warm check: the regression checkout's own build trees {}",
                tree_names(kept.iter().map(PathBuf::as_path))
            )
        })
    }

    /// Point the regression checkout at `commit`, with none of an earlier
    /// delivery's untracked files: reuse it when it is a checkout of this
    /// repository, else add it. Something else at its path is left alone,
    /// and the delivery fails saying so.
    async fn reset_regression_checkout(&self, checkout: &Path, commit: &str) -> Result<(), String> {
        let reset_failed =
            |e: String| format!("failed to check out {commit} for the regression: {e}");
        if checkout.join(".git").is_file() {
            let ours = git_common_dir(&self.workdir).await.map_err(reset_failed)?;
            if git_common_dir(checkout).await.ok() != Some(ours) {
                return Err(format!(
                    "{} is not a regression checkout of this repository; remove it",
                    checkout.display()
                ));
            }
            for args in [
                &["checkout", "--quiet", "--detach", "--force", commit][..],
                &["clean", "-ffdq"][..],
            ] {
                git_output(checkout, args).await.map_err(reset_failed)?;
            }
            return Ok(());
        }
        if checkout.exists() {
            return Err(format!(
                "{} is not a regression checkout of this repository; remove it",
                checkout.display()
            ));
        }
        // `--force` re-registers a checkout that was deleted but not pruned.
        let added = git_command(&self.workdir)
            .args(["worktree", "add", "--force", "--detach"])
            .arg(checkout)
            .arg(commit)
            .output()
            .await
            .map_err(|e| reset_failed(format!("failed to spawn git worktree add: {e}")))?;
        if !added.status.success() {
            return Err(reset_failed(
                String::from_utf8_lossy(&added.stderr).trim().to_string(),
            ));
        }
        Ok(())
    }
}

/// Build tree directories as the evidence log names them: in backquotes,
/// comma-separated (gap-dc24dd).
fn tree_names<'a>(dirs: impl Iterator<Item = &'a Path>) -> String {
    dirs.map(|dir| format!("`{}`", dir.display()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The detached checkout the regression checks of `workdir`'s deliveries
/// run in (bug-8cf581).
#[must_use]
pub fn regression_checkout_path(workdir: &Path) -> PathBuf {
    roko_fs::RokoLayout::for_project(&workdir)
        .state_dir()
        .join("regression-checkout")
}

/// The target dir the regression checks of `workdir`'s deliveries build in:
/// beside their checkout ([`regression_checkout_path`]), and used by no other
/// checkout (bug-be2a53). Cargo names a workspace crate's build alike in every
/// checkout of a repository and takes it as fresh whenever the checkout's
/// sources are older, so in a target dir shared with the gates' or the
/// person's checkout, their build of a crate would stand in for the merge's.
#[must_use]
pub fn regression_target_dir(workdir: &Path) -> PathBuf {
    roko_fs::RokoLayout::for_project(&workdir)
        .state_dir()
        .join("regression-target")
}

/// Hold `checkout` for one delivery: an exclusive lock on its `.lock` file,
/// released when the returned guard drops. It serializes deliveries within a
/// process and across processes.
async fn lock_regression_checkout(checkout: &Path) -> Result<RegressionCheckoutLock, String> {
    use fs2::FileExt as _;
    let lock = checkout.with_extension("lock");
    let failed = |e: std::io::Error| format!("failed to lock the regression checkout: {e}");
    if let Some(parent) = lock.parent() {
        std::fs::create_dir_all(parent).map_err(failed)?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock)
        .map_err(failed)?;
    tokio::task::spawn_blocking(move || {
        file.lock_exclusive().map(|()| RegressionCheckoutLock(file))
    })
    .await
    .map_err(|e| format!("failed to lock the regression checkout: {e}"))?
    .map_err(failed)
}

/// The regression checkout's lock, held for one delivery
/// ([`lock_regression_checkout`]). It lets go of the lock as it drops, before
/// its file closes: a process forked meanwhile shares the open file until it
/// execs (a gate that enters its own process group forks first), and closing
/// the file alone left the lock held until that process let go too, past a
/// check that the checkout was free (bug-3203c4).
struct RegressionCheckoutLock(std::fs::File);

impl Drop for RegressionCheckoutLock {
    fn drop(&mut self) {
        if let Err(error) = fs2::FileExt::unlock(&self.0) {
            warn!(%error, "could not unlock the regression checkout");
        }
    }
}

/// The canonical common git directory of the repository `dir` belongs to.
async fn git_common_dir(dir: &Path) -> Result<PathBuf, String> {
    let common = git_output(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await?;
    std::fs::canonicalize(common.trim()).map_err(|e| e.to_string())
}

/// The commit that `rev` names.
async fn resolve_commit(workdir: &Path, rev: &str) -> Result<String, String> {
    let spec = format!("{rev}^{{commit}}");
    git_output(
        workdir,
        &["rev-parse", "--verify", "--end-of-options", &spec],
    )
    .await
    .map(|oid| oid.trim().to_string())
}

/// The last [`CHECK_TAIL_LINES`] lines `output` holds, stdout then stderr.
fn check_tail(output: &std::process::Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<&str> = stdout.lines().chain(stderr.lines()).collect();
    lines[lines.len().saturating_sub(CHECK_TAIL_LINES)..].join("\n")
}

/// `check`'s entry in a delivery's evidence log: the command, everything it
/// wrote, and how it ended.
fn check_log(check: &DeliveryCheck, output: &std::process::Output) -> String {
    let exit = check
        .exit_code
        .map_or_else(|| "a signal".to_string(), |code| format!("exit {code}"));
    format!(
        "$ {}\n{}{}[{exit} after {} ms]\n\n",
        check.command,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
        check.duration_ms
    )
}

/// Write a delivery's check log to `path`, creating its directory.
fn write_check_log(path: &Path, log: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, log)
}

/// The commit `request` verified, resolved in `workdir`: `request.commit_oid`
/// must name a commit, by its id, that is on the request's branch, whose head
/// is `head`.
async fn verified_commit(
    workdir: &Path,
    request: &CompletionDeliveryRequest,
    head: &str,
) -> Result<String, String> {
    let (oid, branch) = (&request.commit_oid, &request.branch);
    if oid.is_empty() || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!(
            "the verified commit '{oid}' is not a commit id, so nothing was merged"
        ));
    }
    let verified = resolve_commit(workdir, oid).await.map_err(|e| {
        format!("the verified commit '{oid}' does not resolve, so nothing was merged: {e}")
    })?;
    if !is_ancestor(workdir, &verified, head).await? {
        return Err(format!(
            "the verified commit {verified} is not on branch '{branch}' (its head is {head}): \
             the branch was rewritten after verification, so nothing was merged"
        ));
    }
    Ok(verified)
}

/// Whether `ancestor` is `descendant` or one of its ancestors. It only reads,
/// so `roko plan status` can ask it (bug-62760a).
pub(super) async fn is_ancestor(
    workdir: &Path,
    ancestor: &str,
    descendant: &str,
) -> Result<bool, String> {
    let output = git_command(workdir)
        .args([
            "--no-optional-locks",
            "merge-base",
            "--is-ancestor",
            ancestor,
            descendant,
        ])
        .output()
        .await
        .map_err(|e| format!("failed to spawn git merge-base: {e}"))?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!(
            "git merge-base --is-ancestor failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )),
    }
}

/// The path of the worktree that has `branch_ref` checked out, if any.
async fn checked_out_at(workdir: &Path, branch_ref: &str) -> Result<Option<String>, String> {
    let listed = git_output(
        workdir,
        &["for-each-ref", "--format=%(worktreepath)", branch_ref],
    )
    .await
    .map_err(|e| format!("could not tell whether {branch_ref} is checked out: {e}"))?;
    Ok(listed
        .lines()
        .map(str::trim)
        .find(|path| !path.is_empty())
        .map(ToOwned::to_owned))
}

/// Park `merge` for a target that is checked out at `checkout`, and say how
/// to take it. The target branch itself never moves.
async fn park_merge(
    workdir: &Path,
    request: &CompletionDeliveryRequest,
    checkout: &str,
    merge: &str,
) -> String {
    let target = &request.target_branch;
    let parked = format!("refs/roko/delivered/{}", request.plan_id);
    let left_alone = format!(
        "target branch '{target}' is checked out at {checkout}, so it was left alone \
         (moving it would put that checkout out of step with its HEAD)"
    );
    // Compare-and-swap against the parked ref's current value, or require
    // that it does not exist yet.
    let current = git_output(workdir, &["rev-parse", "--verify", "--quiet", &parked])
        .await
        .map_or_else(|_| "0".repeat(merge.len()), |oid| oid.trim().to_string());
    let parked_write = git_output(
        workdir,
        &[
            "update-ref",
            "-m",
            "roko delivery: park merge",
            &parked,
            merge,
            &current,
        ],
    )
    .await;
    match parked_write {
        Ok(_) => format!(
            "{left_alone}; the merge is parked at {parked} ({merge}): run \
             `git merge --ff-only {parked}` in that checkout to take it"
        ),
        Err(e) => format!(
            "{left_alone}; the merge is commit {merge} (writing {parked} failed: {e}): run \
             `git merge --ff-only {merge}` in that checkout to take it"
        ),
    }
}

#[async_trait::async_trait]
impl DeliveryBackend for GitDeliveryBackend {
    async fn merge(&self, request: &CompletionDeliveryRequest) -> DeliveryMergeOutcome {
        self.git_merge(request)
            .await
            .unwrap_or_else(|summary| DeliveryMergeOutcome {
                merged: false,
                merge_commit: None,
                target_tip: None,
                summary,
            })
    }

    async fn move_target(
        &self,
        request: &CompletionDeliveryRequest,
        merge_commit: &str,
        target_tip: Option<&str>,
    ) -> DeliveryMoveOutcome {
        match self
            .git_move_target(request, merge_commit, target_tip)
            .await
        {
            Ok(summary) => DeliveryMoveOutcome {
                moved: true,
                summary,
            },
            Err(summary) => DeliveryMoveOutcome {
                moved: false,
                summary,
            },
        }
    }

    async fn run_regression(
        &self,
        request: &CompletionDeliveryRequest,
        merge_commit: &str,
    ) -> DeliveryRegressionOutcome {
        let plan_id = &request.plan_id;
        if self.regression.is_empty() {
            return DeliveryRegressionOutcome {
                passed: true,
                summary: format!("no post-merge regression check is configured for {plan_id}"),
                evidence_ref: None,
                checks: Vec::new(),
                stopped_by: None,
                build_trees: None,
            };
        }
        let (checks, log, build_trees) = match self.regression_output(merge_commit).await {
            Ok(ran) => ran,
            Err(summary) => {
                return DeliveryRegressionOutcome {
                    passed: false,
                    summary,
                    evidence_ref: None,
                    checks: Vec::new(),
                    // A check that ends while the run stops, before a step
                    // or between them, was stopped (bug-7b62ff).
                    stopped_by: self.stop.requested().map(|stop| stop.label().to_string()),
                    build_trees: None,
                };
            }
        };
        // The full output goes to a log beside the plan's checkpoint; the
        // receipt keeps each check's tail (backlog 3111).
        let log_path = crate::graph_checkpoint::delivery_check_log(&self.workdir, plan_id);
        let evidence_ref = match write_check_log(&log_path, &log) {
            Ok(()) => Some(log_path.display().to_string()),
            Err(error) => {
                warn!(%plan_id, %error, "could not write the delivery's check log");
                None
            }
        };
        let not_passed = checks
            .iter()
            .position(|check| check.exit_code != Some(0))
            .map(|index| (&checks[index], &self.regression[index]));
        let summary = match not_passed {
            None if self.cold => format!(
                "post-merge regression passed for {plan_id}, from no build trees (a cold check)"
            ),
            None => format!("post-merge regression passed for {plan_id}"),
            Some((stopped, _)) if stopped.stopped_by.is_some() => format!(
                "post-merge regression stopped for {plan_id}: `{}`: {}",
                stopped.command, stopped.output_tail
            ),
            Some((failed, step)) => {
                let lines: Vec<&str> = failed
                    .output_tail
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .collect();
                let tail = lines[lines.len().saturating_sub(5)..].join(" | ");
                let cold = if self.cold {
                    ", from no build trees (a cold check)"
                } else {
                    ""
                };
                format!(
                    "post-merge regression failed for {plan_id}{cold}: `{}`: {}",
                    failed.command,
                    with_fail_msg(step, tail)
                )
            }
        };
        DeliveryRegressionOutcome {
            passed: checks.iter().all(|check| check.exit_code == Some(0)),
            summary,
            evidence_ref,
            stopped_by: checks.iter().find_map(|check| check.stopped_by.clone()),
            checks,
            build_trees: Some(build_trees),
        }
    }

    async fn publish(
        &self,
        request: &CompletionDeliveryRequest,
        merge_commit: &str,
    ) -> DeliveryPublicationOutcome {
        let workdir = self.workdir.clone();
        let branch = request.branch.clone();
        let commit = merge_commit.to_string();

        let refspec = format!("{commit}:refs/heads/{branch}");
        let output = tokio::process::Command::new("git")
            .args(["push", "--porcelain", "origin", &refspec])
            .current_dir(&workdir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .kill_on_drop(true)
            .output()
            .await;

        match output {
            Ok(ref out) if out.status.success() => DeliveryPublicationOutcome {
                published: true,
                publication_ref: Some(format!("refs/heads/{branch}")),
                summary: format!("published {branch} to origin"),
            },
            Ok(ref out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                DeliveryPublicationOutcome {
                    published: false,
                    publication_ref: None,
                    summary: format!("git push failed: {}", stderr.trim()),
                }
            }
            Err(e) => DeliveryPublicationOutcome {
                published: false,
                publication_ref: None,
                summary: format!("failed to spawn git push: {e}"),
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Delivery events
// ---------------------------------------------------------------------------

/// Publishes a delivery's start and its end on the run's hub (gap-4f6cbe).
///
/// `delivery_started` comes when [`CliCompletionDeliveryService`] starts
/// driving a delivery, and `delivery_finished` with the state it ended in,
/// so that `roko serve`'s run summary and a chat host can tell a delivered
/// plan from one whose merge conflicted, whose check failed or that a stop
/// cut short. Without a hub ([`Self::none`]) it publishes nothing.
#[derive(Clone, Default)]
pub struct DeliveryEvents {
    tui: Option<TuiBridge>,
}

impl std::fmt::Debug for DeliveryEvents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeliveryEvents")
            .field("publishes", &self.tui.is_some())
            .finish_non_exhaustive()
    }
}

impl DeliveryEvents {
    /// Events published through `tui`.
    #[must_use]
    pub fn new(tui: TuiBridge) -> Self {
        Self { tui: Some(tui) }
    }

    /// Events published nowhere.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    fn started(&self, request: &CompletionDeliveryRequest) {
        self.publish(|| DashboardEvent::DeliveryStarted {
            plan_id: request.plan_id.clone(),
            delivery_id: request.delivery_id.clone(),
            target: request.target_branch.clone(),
            branch: request.branch.clone(),
            commit: request.commit_oid.clone(),
        });
    }

    /// `receipt`'s delivery ended in `state`, for `reason`; `stopped_by` says
    /// what stopped a cancelled one.
    fn finished(
        &self,
        receipt: &CompletionDeliveryReceiptV1,
        state: CompletionDeliveryState,
        reason: Option<String>,
        stopped_by: Option<String>,
    ) {
        self.publish(|| DashboardEvent::DeliveryFinished {
            plan_id: receipt.request.plan_id.clone(),
            delivery_id: receipt.request.delivery_id.clone(),
            target: receipt.request.target_branch.clone(),
            state: serde_json::to_value(state)
                .ok()
                .and_then(|state| state.as_str().map(str::to_string))
                .unwrap_or_else(|| format!("{state:?}")),
            merge_commit: receipt.merge_commit.clone(),
            reason,
            stopped_by,
        });
    }

    fn publish(&self, event: impl FnOnce() -> DashboardEvent) {
        if let Some(tui) = &self.tui {
            tui.publish_event(event());
        }
    }
}

// ---------------------------------------------------------------------------
// Delivery journal
// ---------------------------------------------------------------------------

/// Hands each state a delivery reaches to its reader, which makes it durable,
/// and holds the delivery until the reader says it has (bug-f6d1a3): the
/// `roko.delivery@1` contract of [`CompletionDeliveryService`]. A run that
/// dies between two steps then has the first on record: a merge before its
/// check runs, a passed check before the target moves. Without a reader
/// ([`Self::default`]) it records nothing and holds nothing.
#[derive(Clone, Debug, Default)]
pub struct DeliveryJournal {
    steps: Option<tokio::sync::mpsc::Sender<DeliveryStep>>,
}

/// One state a delivery reached, for its journal's reader to record.
#[derive(Debug)]
pub struct DeliveryStep {
    receipt: CompletionDeliveryReceiptV1,
    recorded: tokio::sync::oneshot::Sender<()>,
}

impl DeliveryStep {
    /// The delivery's receipt in the state it reached.
    #[must_use]
    pub const fn receipt(&self) -> &CompletionDeliveryReceiptV1 {
        &self.receipt
    }

    /// Say the step is on record, which lets its delivery go on.
    pub fn recorded(self) {
        let _ = self.recorded.send(());
    }
}

impl DeliveryJournal {
    /// A journal, and the receiver its steps reach.
    #[must_use]
    pub fn channel() -> (Self, tokio::sync::mpsc::Receiver<DeliveryStep>) {
        let (steps, reader) = tokio::sync::mpsc::channel(1);
        (Self { steps: Some(steps) }, reader)
    }

    /// Hand `receipt`'s state to the reader and wait until it is recorded;
    /// at once without a reader, or when the reader is gone.
    async fn record(&self, receipt: &CompletionDeliveryReceiptV1) {
        let Some(steps) = &self.steps else {
            return;
        };
        let (recorded, done) = tokio::sync::oneshot::channel();
        let step = DeliveryStep {
            receipt: receipt.clone(),
            recorded,
        };
        if steps.send(step).await.is_ok() {
            let _ = done.await;
        }
    }
}

// ---------------------------------------------------------------------------
// CliCompletionDeliveryService
// ---------------------------------------------------------------------------

/// CLI adapter that implements [`CompletionDeliveryService`] by delegating to
/// a pluggable [`DeliveryBackend`].
///
/// The service:
/// - Enforces the fixed state transition order.
/// - Uses `DeliveryReceiptStore` for in-memory receipt tracking with merge
///   serialization.
/// - Hands every transition to its journal ([`Self::with_journal`]) and goes
///   on once the journal's reader recorded it.
/// - Publishes the delivery's start and end ([`Self::with_events`]).
/// - Never writes the plan terminal state or releases workspace leases.
///
/// # Resume semantics
///
/// `reconcile` continues a delivery the receipt store holds from the state
/// its receipt reached. A resumed run puts the receipt its checkpoint
/// recorded back in the store, and reconciles
/// ([`super::batch::BatchIntegration::deliver`]).
#[derive(Debug)]
pub struct CliCompletionDeliveryService {
    store: DeliveryReceiptStore,
    backend: Arc<dyn DeliveryBackend>,
    events: DeliveryEvents,
    journal: DeliveryJournal,
}

impl CliCompletionDeliveryService {
    /// Create a new delivery service.
    #[must_use]
    pub fn new(backend: Arc<dyn DeliveryBackend>) -> Self {
        Self::with_store(DeliveryReceiptStore::new(), backend)
    }

    /// Create a delivery service with a pre-populated store (for resume).
    #[must_use]
    pub fn with_store(store: DeliveryReceiptStore, backend: Arc<dyn DeliveryBackend>) -> Self {
        Self {
            store,
            backend,
            events: DeliveryEvents::none(),
            journal: DeliveryJournal::default(),
        }
    }

    /// Publish each delivery's start and end through `events` (gap-4f6cbe).
    #[must_use]
    pub fn with_events(mut self, events: DeliveryEvents) -> Self {
        self.events = events;
        self
    }

    /// Hand each state a delivery reaches to `journal`, and take the next
    /// step only once its reader recorded it (bug-f6d1a3).
    #[must_use]
    pub fn with_journal(mut self, journal: DeliveryJournal) -> Self {
        self.journal = journal;
        self
    }

    /// Return a reference to the underlying receipt store.
    #[must_use]
    pub fn store(&self) -> &DeliveryReceiptStore {
        &self.store
    }

    /// `receipt` reached a new state: the store has it, and the journal has
    /// recorded it before the delivery takes its next step.
    async fn took_step(&self, receipt: &CompletionDeliveryReceiptV1) {
        self.store.update(receipt);
        self.journal.record(receipt).await;
    }

    /// Drive the delivery state machine from its current state to terminal,
    /// publishing its start and how it ended (gap-4f6cbe).
    async fn drive_delivery(
        &self,
        receipt: &mut CompletionDeliveryReceiptV1,
    ) -> Result<(), DeliveryError> {
        if receipt.state.is_terminal() {
            return Ok(());
        }
        self.events.started(&receipt.request);
        let mut stopped_by = None;
        let driven = self.advance_delivery(receipt, &mut stopped_by).await;
        if receipt.state.is_terminal() {
            self.events
                .finished(receipt, receipt.state, receipt.error.clone(), stopped_by);
        } else if let Err(error) = &driven {
            // It could not reach a terminal state.
            self.events.finished(
                receipt,
                CompletionDeliveryState::TerminalFailed,
                Some(error.to_string()),
                None,
            );
        }
        driven
    }

    /// Advance the delivery state machine from its current state to
    /// terminal. `stopped_by` gets what stopped a cancelled one.
    async fn advance_delivery(
        &self,
        receipt: &mut CompletionDeliveryReceiptV1,
        stopped_by: &mut Option<String>,
    ) -> Result<(), DeliveryError> {
        loop {
            if receipt.state.is_terminal() {
                return Ok(());
            }

            match receipt.state {
                CompletionDeliveryState::Prepared => {
                    // Acquire merge slot
                    self.store
                        .merge_slot()
                        .try_acquire(&receipt.request.delivery_id)
                        .map_err(|e| DeliveryError::QueueRejected {
                            delivery_id: receipt.request.delivery_id.clone(),
                            reason: e.to_string(),
                        })?;

                    receipt
                        .advance(CompletionDeliveryState::Queued)
                        .map_err(DeliveryError::Transition)?;
                    self.took_step(receipt).await;
                    debug!(
                        delivery_id = %receipt.request.delivery_id,
                        "delivery advanced to Queued"
                    );
                }

                CompletionDeliveryState::Queued => {
                    let outcome = self.backend.merge(&receipt.request).await;

                    if !outcome.merged {
                        receipt.error = Some(outcome.summary.clone());
                        receipt
                            .advance(CompletionDeliveryState::Conflict)
                            .map_err(DeliveryError::Transition)?;
                        self.store
                            .merge_slot()
                            .release(&receipt.request.delivery_id);
                        self.took_step(receipt).await;
                        warn!(
                            delivery_id = %receipt.request.delivery_id,
                            error = %outcome.summary,
                            "delivery merge conflict (terminal)"
                        );
                        return Err(DeliveryError::MergeConflict {
                            delivery_id: receipt.request.delivery_id.clone(),
                            details: outcome.summary,
                        });
                    }

                    receipt.merge_commit = outcome.merge_commit;
                    // The target moves from this tip to the merge once the
                    // merge's check passed (bug-700d7c).
                    if let Some(tip) = outcome.target_tip {
                        receipt.extensions.insert(
                            DELIVERY_TARGET_TIP_EXTENSION.to_string(),
                            serde_json::Value::String(tip),
                        );
                    }
                    receipt
                        .advance(CompletionDeliveryState::Merged)
                        .map_err(DeliveryError::Transition)?;
                    self.took_step(receipt).await;
                    info!(
                        delivery_id = %receipt.request.delivery_id,
                        merge_commit = ?receipt.merge_commit,
                        "delivery merged; the target moves once the merge's check passes"
                    );
                }

                CompletionDeliveryState::Merged => {
                    let merge_commit = receipt
                        .merge_commit
                        .as_deref()
                        .unwrap_or(&receipt.request.commit_oid);
                    let outcome = self
                        .backend
                        .run_regression(&receipt.request, merge_commit)
                        .await;

                    // A delivery whose check passed keeps the merge slot
                    // until its target moved; one whose check did not pass
                    // ends here, its target where it was (bug-700d7c).
                    if !outcome.passed {
                        self.store
                            .merge_slot()
                            .release(&receipt.request.delivery_id);
                    }
                    // Which checks ran, from where, and how each ended
                    // (backlog 3111).
                    if !outcome.checks.is_empty()
                        && let Ok(checks) = serde_json::to_value(&outcome.checks)
                    {
                        receipt
                            .extensions
                            .insert(DELIVERY_CHECKS_EXTENSION.to_string(), checks);
                    }
                    // What the check started from, passed or failed: a passed
                    // cold check is otherwise recorded only in the plan's
                    // check log, which its next delivery overwrites
                    // (bug-2f70cd).
                    if let Some(build_trees) = &outcome.build_trees
                        && let Ok(build_trees) = serde_json::to_value(build_trees)
                    {
                        receipt
                            .extensions
                            .insert(DELIVERY_BUILD_TREES_EXTENSION.to_string(), build_trees);
                    }

                    // A stop request that cut the check short cancels the
                    // delivery: the check did not fail (bug-7b62ff).
                    if !outcome.passed && outcome.stopped_by.is_some() {
                        *stopped_by = outcome.stopped_by;
                        receipt.error = Some(outcome.summary.clone());
                        receipt.regression_evidence_ref = outcome.evidence_ref;
                        receipt
                            .advance(CompletionDeliveryState::Cancelled)
                            .map_err(DeliveryError::Transition)?;
                        self.took_step(receipt).await;
                        warn!(
                            delivery_id = %receipt.request.delivery_id,
                            reason = %outcome.summary,
                            "delivery cancelled during its regression check (terminal)"
                        );
                        return Err(DeliveryError::Cancelled {
                            delivery_id: receipt.request.delivery_id.clone(),
                            details: outcome.summary,
                        });
                    }

                    if !outcome.passed {
                        receipt.error = Some(outcome.summary.clone());
                        receipt.regression_evidence_ref = outcome.evidence_ref;
                        receipt
                            .advance(CompletionDeliveryState::RegressionFailed)
                            .map_err(DeliveryError::Transition)?;
                        self.took_step(receipt).await;
                        warn!(
                            delivery_id = %receipt.request.delivery_id,
                            error = %outcome.summary,
                            "delivery regression failed (terminal)"
                        );
                        return Err(DeliveryError::RegressionFailed {
                            delivery_id: receipt.request.delivery_id.clone(),
                            details: outcome.summary,
                        });
                    }

                    receipt.regression_evidence_ref = outcome.evidence_ref;
                    receipt
                        .advance(CompletionDeliveryState::RegressionPassed)
                        .map_err(DeliveryError::Transition)?;
                    self.took_step(receipt).await;
                    info!(
                        delivery_id = %receipt.request.delivery_id,
                        summary = %outcome.summary,
                        "delivery regression passed"
                    );
                }

                CompletionDeliveryState::RegressionPassed => {
                    // Only now that its check passed does the target move to
                    // the merge (bug-700d7c). A resumed delivery whose target
                    // already moved finds it there.
                    let merge_commit = receipt
                        .merge_commit
                        .clone()
                        .unwrap_or_else(|| receipt.request.commit_oid.clone());
                    let target_tip = receipt
                        .extensions
                        .get(DELIVERY_TARGET_TIP_EXTENSION)
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string);
                    let moved = self
                        .backend
                        .move_target(&receipt.request, &merge_commit, target_tip.as_deref())
                        .await;
                    self.store
                        .merge_slot()
                        .release(&receipt.request.delivery_id);
                    if !moved.moved {
                        receipt.error = Some(moved.summary.clone());
                        receipt
                            .advance(CompletionDeliveryState::Conflict)
                            .map_err(DeliveryError::Transition)?;
                        self.took_step(receipt).await;
                        warn!(
                            delivery_id = %receipt.request.delivery_id,
                            error = %moved.summary,
                            "delivery could not move its target to the checked merge (terminal)"
                        );
                        return Err(DeliveryError::MergeConflict {
                            delivery_id: receipt.request.delivery_id.clone(),
                            details: moved.summary,
                        });
                    }
                    debug!(
                        delivery_id = %receipt.request.delivery_id,
                        summary = %moved.summary,
                        "delivery moved its target to the checked merge"
                    );

                    if receipt.request.publish {
                        let outcome = self.backend.publish(&receipt.request, &merge_commit).await;

                        if !outcome.published {
                            receipt.error = Some(outcome.summary.clone());
                            receipt
                                .advance(CompletionDeliveryState::TerminalFailed)
                                .map_err(DeliveryError::Transition)?;
                            self.took_step(receipt).await;
                            warn!(
                                delivery_id = %receipt.request.delivery_id,
                                error = %outcome.summary,
                                "delivery publication failed (terminal)"
                            );
                            return Err(DeliveryError::PublicationFailed {
                                delivery_id: receipt.request.delivery_id.clone(),
                                details: outcome.summary,
                            });
                        }

                        receipt.publication_ref = outcome.publication_ref;
                        receipt
                            .advance(CompletionDeliveryState::Published)
                            .map_err(DeliveryError::Transition)?;
                        self.took_step(receipt).await;
                        info!(
                            delivery_id = %receipt.request.delivery_id,
                            publication_ref = ?receipt.publication_ref,
                            "delivery published"
                        );
                    } else {
                        // Skip Published, go straight to Delivered
                        receipt
                            .advance(CompletionDeliveryState::Delivered)
                            .map_err(DeliveryError::Transition)?;
                        self.took_step(receipt).await;
                        info!(
                            delivery_id = %receipt.request.delivery_id,
                            "delivery completed (no publish)"
                        );
                        return Ok(());
                    }
                }

                CompletionDeliveryState::Published => {
                    receipt
                        .advance(CompletionDeliveryState::Delivered)
                        .map_err(DeliveryError::Transition)?;
                    self.took_step(receipt).await;
                    info!(
                        delivery_id = %receipt.request.delivery_id,
                        "delivery completed"
                    );
                    return Ok(());
                }

                // Terminal states are already handled by the loop guard.
                CompletionDeliveryState::Delivered
                | CompletionDeliveryState::Conflict
                | CompletionDeliveryState::RegressionFailed
                | CompletionDeliveryState::Cancelled
                | CompletionDeliveryState::TerminalFailed => {
                    return Ok(());
                }
            }
        }
    }
}

#[async_trait::async_trait]
impl CompletionDeliveryService for CliCompletionDeliveryService {
    async fn deliver(
        &self,
        request: CompletionDeliveryRequest,
    ) -> Result<CompletionDeliveryReceiptV1, DeliveryError> {
        // Check for existing delivery (idempotent or fingerprint conflict).
        match self.store.insert_or_get(&request)? {
            Some(existing) => {
                // Same fingerprint: return stored receipt.
                debug!(
                    delivery_id = %request.delivery_id,
                    state = ?existing.state,
                    "returning existing delivery receipt"
                );
                return Ok(existing);
            }
            None => {
                // New delivery: the store created a Prepared receipt.
                debug!(
                    delivery_id = %request.delivery_id,
                    "new delivery created in Prepared state"
                );
            }
        }

        let mut receipt = self.store.get(&request.delivery_id).ok_or_else(|| {
            DeliveryError::Other(format!(
                "delivery '{}' vanished from store after insert",
                request.delivery_id
            ))
        })?;

        // Drive the state machine to terminal.
        let result = self.drive_delivery(&mut receipt).await;

        // On error, return the receipt with the failure state already set.
        match result {
            Ok(()) => Ok(receipt),
            Err(DeliveryError::MergeConflict { .. })
            | Err(DeliveryError::RegressionFailed { .. })
            | Err(DeliveryError::Cancelled { .. })
            | Err(DeliveryError::PublicationFailed { .. }) => {
                // The receipt is already in a terminal failure state.
                Ok(self.store.get(&request.delivery_id).unwrap_or(receipt))
            }
            Err(e) => Err(e),
        }
    }

    async fn reconcile(
        &self,
        delivery_id: &str,
    ) -> Result<CompletionDeliveryReceiptV1, DeliveryError> {
        let receipt = self.store.get(delivery_id).ok_or_else(|| {
            DeliveryError::Other(format!("delivery '{delivery_id}' not found in store"))
        })?;

        if receipt.state.is_terminal() {
            debug!(
                delivery_id = %delivery_id,
                state = ?receipt.state,
                "reconcile: delivery already terminal"
            );
            return Ok(receipt);
        }

        // Resume from current state.
        let mut receipt = receipt;
        let result = self.drive_delivery(&mut receipt).await;
        match result {
            Ok(()) => Ok(receipt),
            Err(DeliveryError::MergeConflict { .. })
            | Err(DeliveryError::RegressionFailed { .. })
            | Err(DeliveryError::Cancelled { .. })
            | Err(DeliveryError::PublicationFailed { .. }) => {
                Ok(self.store.get(delivery_id).unwrap_or(receipt))
            }
            Err(e) => Err(e),
        }
    }
}

/// Build the checkpoint extension value for the `roko.delivery@1` namespace.
///
/// Callers (e.g. the outer drive_controller) should persist this after each
/// delivery state transition.
#[must_use]
pub fn build_delivery_checkpoint_extension(
    receipt: &CompletionDeliveryReceiptV1,
) -> serde_json::Value {
    delivery_extension_value(receipt)
}

/// The checkpoint extension key used by delivery state persistence.
///
/// Callers persist this key in the graph checkpoint to enable resume.
pub const DELIVERY_CHECKPOINT_KEY: &str = DELIVERY_EXTENSION_KEY;

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::super::plan_verify::shell_steps;
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    // ── Fake backend ─────────────────────────────────────────────────────

    #[derive(Debug)]
    struct FakeDeliveryBackend {
        merge_succeeds: AtomicBool,
        regression_succeeds: AtomicBool,
        /// Whether a stop request cuts the regression check short.
        regression_stopped: AtomicBool,
        move_succeeds: AtomicBool,
        publish_succeeds: AtomicBool,
        /// The steps it was asked for, in order.
        calls: std::sync::Mutex<Vec<&'static str>>,
    }

    impl FakeDeliveryBackend {
        fn all_pass() -> Self {
            Self {
                merge_succeeds: AtomicBool::new(true),
                regression_succeeds: AtomicBool::new(true),
                regression_stopped: AtomicBool::new(false),
                move_succeeds: AtomicBool::new(true),
                publish_succeeds: AtomicBool::new(true),
                calls: std::sync::Mutex::default(),
            }
        }

        fn merge_fails() -> Self {
            Self {
                merge_succeeds: AtomicBool::new(false),
                ..Self::all_pass()
            }
        }

        fn regression_fails() -> Self {
            Self {
                regression_succeeds: AtomicBool::new(false),
                ..Self::all_pass()
            }
        }

        fn move_fails() -> Self {
            Self {
                move_succeeds: AtomicBool::new(false),
                ..Self::all_pass()
            }
        }

        fn publish_fails() -> Self {
            Self {
                publish_succeeds: AtomicBool::new(false),
                ..Self::all_pass()
            }
        }

        fn regression_stopped() -> Self {
            Self {
                regression_succeeds: AtomicBool::new(false),
                regression_stopped: AtomicBool::new(true),
                ..Self::all_pass()
            }
        }

        fn called(&self, step: &'static str) {
            self.calls.lock().expect("calls").push(step);
        }

        fn calls(&self) -> Vec<&'static str> {
            self.calls.lock().expect("calls").clone()
        }
    }

    #[async_trait::async_trait]
    impl DeliveryBackend for FakeDeliveryBackend {
        async fn merge(&self, _request: &CompletionDeliveryRequest) -> DeliveryMergeOutcome {
            self.called("merge");
            if self.merge_succeeds.load(Ordering::Relaxed) {
                DeliveryMergeOutcome {
                    merged: true,
                    merge_commit: Some("abc123def456".to_string()),
                    target_tip: Some("old-tip".to_string()),
                    summary: "merge succeeded".to_string(),
                }
            } else {
                DeliveryMergeOutcome {
                    merged: false,
                    merge_commit: None,
                    target_tip: None,
                    summary: "merge conflict in src/lib.rs".to_string(),
                }
            }
        }

        async fn move_target(
            &self,
            _request: &CompletionDeliveryRequest,
            merge_commit: &str,
            target_tip: Option<&str>,
        ) -> DeliveryMoveOutcome {
            self.called("move");
            assert_eq!(
                (merge_commit, target_tip),
                ("abc123def456", Some("old-tip")),
                "the target moves from the tip the merge was made on"
            );
            if self.move_succeeds.load(Ordering::Relaxed) {
                DeliveryMoveOutcome {
                    moved: true,
                    summary: "moved main to abc123def456".to_string(),
                }
            } else {
                DeliveryMoveOutcome {
                    moved: false,
                    summary: "'main' moved during the delivery, so it was left alone".to_string(),
                }
            }
        }

        async fn run_regression(
            &self,
            _request: &CompletionDeliveryRequest,
            _merge_commit: &str,
        ) -> DeliveryRegressionOutcome {
            self.called("regression");
            if self.regression_stopped.load(Ordering::Relaxed) {
                return DeliveryRegressionOutcome {
                    passed: false,
                    summary: "post-merge regression stopped for p: `cargo test`: a cancel request \
                              stopped it"
                        .to_string(),
                    evidence_ref: None,
                    checks: Vec::new(),
                    stopped_by: Some("cancel".to_string()),
                    build_trees: None,
                };
            }
            if self.regression_succeeds.load(Ordering::Relaxed) {
                DeliveryRegressionOutcome {
                    passed: true,
                    summary: "regression passed".to_string(),
                    evidence_ref: Some("/tmp/regression.log".to_string()),
                    checks: Vec::new(),
                    stopped_by: None,
                    build_trees: None,
                }
            } else {
                DeliveryRegressionOutcome {
                    passed: false,
                    summary: "cargo check failed: error[E0308]".to_string(),
                    evidence_ref: Some("/tmp/regression-fail.log".to_string()),
                    checks: Vec::new(),
                    stopped_by: None,
                    build_trees: None,
                }
            }
        }

        async fn publish(
            &self,
            _request: &CompletionDeliveryRequest,
            _merge_commit: &str,
        ) -> DeliveryPublicationOutcome {
            self.called("publish");
            if self.publish_succeeds.load(Ordering::Relaxed) {
                DeliveryPublicationOutcome {
                    published: true,
                    publication_ref: Some("https://github.com/org/repo/pull/42".to_string()),
                    summary: "published to origin".to_string(),
                }
            } else {
                DeliveryPublicationOutcome {
                    published: false,
                    publication_ref: None,
                    summary: "git push rejected".to_string(),
                }
            }
        }
    }

    fn test_request(id: &str) -> CompletionDeliveryRequest {
        CompletionDeliveryRequest {
            delivery_id: id.to_string(),
            run_id: "run-1".to_string(),
            plan_id: "plan-a".to_string(),
            lease_id: "lease-1".to_string(),
            branch: "roko/plan-a".to_string(),
            commit_oid: "abc123".to_string(),
            target_branch: "main".to_string(),
            changed_files: vec!["src/lib.rs".to_string()],
            publish: true,
        }
    }

    fn test_request_no_publish(id: &str) -> CompletionDeliveryRequest {
        CompletionDeliveryRequest {
            publish: false,
            ..test_request(id)
        }
    }

    // ── Happy path: full delivery with publish ──────────────────────────

    #[tokio::test]
    async fn happy_path_with_publish() {
        let backend = Arc::new(FakeDeliveryBackend::all_pass());
        let service = CliCompletionDeliveryService::new(backend);
        let request = test_request("d-happy");

        let receipt = service.deliver(request).await.unwrap();

        assert_eq!(receipt.state, CompletionDeliveryState::Delivered);
        assert_eq!(receipt.release_policy, ReleasePolicy::Delete);
        assert!(receipt.merge_commit.is_some());
        assert!(receipt.publication_ref.is_some());
        assert!(receipt.error.is_none());
    }

    // ── Happy path: delivery without publish ────────────────────────────

    #[tokio::test]
    async fn happy_path_without_publish() {
        let backend = Arc::new(FakeDeliveryBackend::all_pass());
        let service = CliCompletionDeliveryService::new(backend);
        let request = test_request_no_publish("d-no-pub");

        let receipt = service.deliver(request).await.unwrap();

        assert_eq!(receipt.state, CompletionDeliveryState::Delivered);
        assert_eq!(receipt.release_policy, ReleasePolicy::Delete);
        assert!(receipt.merge_commit.is_some());
        assert!(receipt.publication_ref.is_none());
    }

    // ── Merge conflict: terminal ────────────────────────────────────────

    #[tokio::test]
    async fn merge_conflict_is_terminal() {
        let backend = Arc::new(FakeDeliveryBackend::merge_fails());
        let service = CliCompletionDeliveryService::new(backend);
        let request = test_request("d-conflict");

        let receipt = service.deliver(request).await.unwrap();

        assert_eq!(receipt.state, CompletionDeliveryState::Conflict);
        assert_eq!(receipt.release_policy, ReleasePolicy::RetainForReview);
        assert!(receipt.error.is_some());
        assert!(receipt.merge_commit.is_none());
    }

    // ── Regression failure: terminal ────────────────────────────────────

    #[tokio::test]
    async fn regression_failure_is_terminal() {
        let backend = Arc::new(FakeDeliveryBackend::regression_fails());
        let service = CliCompletionDeliveryService::new(backend);
        let request = test_request("d-reg-fail");

        let receipt = service.deliver(request).await.unwrap();

        assert_eq!(receipt.state, CompletionDeliveryState::RegressionFailed);
        assert_eq!(receipt.release_policy, ReleasePolicy::RetainForFailure);
        assert!(receipt.error.is_some());
        assert!(receipt.regression_evidence_ref.is_some());
    }

    // ── Regression stopped: cancelled ───────────────────────────────────

    /// bug-7b62ff: a regression check a stop request cut short cancels the
    /// delivery. It ends, keeps its workspace, and is not a failed
    /// regression.
    #[tokio::test]
    async fn a_stopped_regression_cancels_the_delivery() {
        let backend = Arc::new(FakeDeliveryBackend::regression_stopped());
        let service = CliCompletionDeliveryService::new(backend);
        let request = test_request("d-reg-stopped");

        let receipt = service.deliver(request).await.unwrap();

        assert_eq!(receipt.state, CompletionDeliveryState::Cancelled);
        assert_eq!(receipt.release_policy, ReleasePolicy::RetainForFailure);
        let error = receipt.error.as_deref().unwrap_or_default();
        assert!(error.contains("a cancel request stopped it"), "{error}");
    }

    /// gap-4f6cbe: a delivery publishes its start and the state it ended in,
    /// with the merge, why it was not delivered and what stopped a cancelled
    /// one. A delivery already recorded publishes nothing again.
    #[tokio::test]
    async fn a_delivery_publishes_its_start_and_how_it_ended() {
        for (backend, state, merged, stopped_by) in [
            (FakeDeliveryBackend::all_pass(), "delivered", true, None),
            (FakeDeliveryBackend::merge_fails(), "conflict", false, None),
            (
                FakeDeliveryBackend::regression_fails(),
                "regression_failed",
                true,
                None,
            ),
            (
                FakeDeliveryBackend::regression_stopped(),
                "cancelled",
                true,
                Some("cancel"),
            ),
            (FakeDeliveryBackend::move_fails(), "conflict", true, None),
            (
                FakeDeliveryBackend::publish_fails(),
                "terminal_failed",
                true,
                None,
            ),
        ] {
            let hub = crate::state_hub::StateHub::new(64);
            let mut published = hub.subscribe_events();
            let service = CliCompletionDeliveryService::new(Arc::new(backend)).with_events(
                DeliveryEvents::new(crate::runner::tui_bridge::TuiBridge::new(hub.sender())),
            );
            let request = test_request("d-events");

            let receipt = service.deliver(request.clone()).await.unwrap();
            service.deliver(request).await.unwrap();

            let mut events = Vec::new();
            while let Ok(envelope) = published.try_recv() {
                events.push(envelope.payload);
            }
            let [
                DashboardEvent::DeliveryStarted {
                    plan_id,
                    delivery_id,
                    target,
                    branch,
                    commit,
                },
                DashboardEvent::DeliveryFinished {
                    state: ended,
                    merge_commit,
                    reason,
                    stopped_by: stopped,
                    ..
                },
            ] = events.as_slice()
            else {
                panic!("{state}: {events:?}");
            };
            assert_eq!(
                (
                    plan_id.as_str(),
                    delivery_id.as_str(),
                    target.as_str(),
                    branch.as_str(),
                    commit.as_str()
                ),
                ("plan-a", "d-events", "main", "roko/plan-a", "abc123"),
                "{state}"
            );
            assert_eq!(ended, state);
            assert_eq!(merge_commit.is_some(), merged, "{state}");
            assert_eq!(*reason, receipt.error, "{state}");
            assert_eq!(reason.is_some(), state != "delivered", "{state}");
            assert_eq!(stopped.as_deref(), stopped_by, "{state}");
        }
    }

    // ── The target moves only after the check ───────────────────────────

    /// bug-700d7c: the target moves to the merge only once the merge's check
    /// passed, from the tip the merge was made on, and before publication. A
    /// check that fails or is stopped never moves it. A target that cannot
    /// move ends the delivery in conflict, with the merge and why on the
    /// receipt. Each frees the merge slot.
    #[tokio::test]
    async fn the_target_moves_only_after_its_check_passes() {
        use CompletionDeliveryState::{Cancelled, Conflict, Delivered, RegressionFailed};
        for (backend, state, steps) in [
            (
                FakeDeliveryBackend::all_pass(),
                Delivered,
                &["merge", "regression", "move", "publish"][..],
            ),
            (
                FakeDeliveryBackend::regression_fails(),
                RegressionFailed,
                &["merge", "regression"][..],
            ),
            (
                FakeDeliveryBackend::regression_stopped(),
                Cancelled,
                &["merge", "regression"][..],
            ),
            (
                FakeDeliveryBackend::move_fails(),
                Conflict,
                &["merge", "regression", "move"][..],
            ),
        ] {
            let backend = Arc::new(backend);
            let service = CliCompletionDeliveryService::new(backend.clone());

            let receipt = service.deliver(test_request("d-order")).await.unwrap();

            assert_eq!(receipt.state, state, "{:?}", receipt.error);
            assert_eq!(backend.calls(), steps, "{state:?}");
            assert_eq!(
                receipt.merge_commit.as_deref(),
                Some("abc123def456"),
                "{state:?}"
            );
            assert_eq!(
                receipt.extensions[DELIVERY_TARGET_TIP_EXTENSION], "old-tip",
                "{state:?}"
            );
            assert!(
                service.store().merge_slot().current_holder().is_none(),
                "{state:?}"
            );
            if state == Conflict {
                assert_eq!(receipt.release_policy, ReleasePolicy::RetainForReview);
                let error = receipt.error.as_deref().unwrap_or_default();
                assert!(error.contains("left alone"), "{error}");
            }
        }
    }

    // ── Publication failure: terminal ───────────────────────────────────

    #[tokio::test]
    async fn publication_failure_is_terminal() {
        let backend = Arc::new(FakeDeliveryBackend::publish_fails());
        let service = CliCompletionDeliveryService::new(backend);
        let request = test_request("d-pub-fail");

        let receipt = service.deliver(request).await.unwrap();

        assert_eq!(receipt.state, CompletionDeliveryState::TerminalFailed);
        assert_eq!(receipt.release_policy, ReleasePolicy::RetainForFailure);
        assert!(receipt.error.is_some());
    }

    // ── Idempotent duplicate submission ─────────────────────────────────

    #[tokio::test]
    async fn duplicate_deliver_returns_stored_receipt() {
        let backend = Arc::new(FakeDeliveryBackend::all_pass());
        let service = CliCompletionDeliveryService::new(backend);
        let request = test_request("d-dup");

        let first = service.deliver(request.clone()).await.unwrap();
        let second = service.deliver(request).await.unwrap();

        assert_eq!(first.state, CompletionDeliveryState::Delivered);
        assert_eq!(second.state, CompletionDeliveryState::Delivered);
        assert_eq!(first.merge_commit, second.merge_commit);
    }

    // ── Fingerprint mismatch ────────────────────────────────────────────

    #[tokio::test]
    async fn fingerprint_mismatch_fails_closed() {
        let backend = Arc::new(FakeDeliveryBackend::all_pass());
        let service = CliCompletionDeliveryService::new(backend);

        let req1 = test_request("d-fp");
        service.deliver(req1).await.unwrap();

        let mut req2 = test_request("d-fp");
        req2.commit_oid = "different-oid".to_string();
        let err = service.deliver(req2).await.unwrap_err();
        assert!(
            matches!(err, DeliveryError::FingerprintMismatch { .. }),
            "expected fingerprint mismatch, got {err:?}"
        );
    }

    // ── Reconcile returns terminal receipt ───────────────────────────────

    #[tokio::test]
    async fn reconcile_terminal_returns_receipt() {
        let backend = Arc::new(FakeDeliveryBackend::all_pass());
        let service = CliCompletionDeliveryService::new(backend);
        let request = test_request("d-recon");

        service.deliver(request).await.unwrap();

        let receipt = service.reconcile("d-recon").await.unwrap();
        assert_eq!(receipt.state, CompletionDeliveryState::Delivered);
    }

    // ── Reconcile unknown delivery returns error ────────────────────────

    #[tokio::test]
    async fn reconcile_unknown_delivery_fails() {
        let backend = Arc::new(FakeDeliveryBackend::all_pass());
        let service = CliCompletionDeliveryService::new(backend);

        let err = service.reconcile("nonexistent").await.unwrap_err();
        assert!(matches!(err, DeliveryError::Other(_)));
    }

    // ── Merge slot serialization ────────────────────────────────────────

    #[tokio::test]
    async fn merge_slot_blocks_concurrent_delivery() {
        let backend = Arc::new(FakeDeliveryBackend::all_pass());
        let service = CliCompletionDeliveryService::new(backend);

        // Pre-acquire the merge slot for a different delivery
        service
            .store()
            .merge_slot()
            .try_acquire("other-delivery")
            .unwrap();

        let request = test_request("d-blocked");
        let err = service.deliver(request).await.unwrap_err();
        assert!(
            matches!(err, DeliveryError::QueueRejected { .. }),
            "expected queue rejected, got {err:?}"
        );
    }

    // ── Release policy correctness ──────────────────────────────────────

    #[tokio::test]
    async fn release_policy_delete_on_success() {
        let backend = Arc::new(FakeDeliveryBackend::all_pass());
        let service = CliCompletionDeliveryService::new(backend);

        let receipt = service
            .deliver(test_request_no_publish("d-rp-del"))
            .await
            .unwrap();
        assert_eq!(receipt.release_policy, ReleasePolicy::Delete);
    }

    #[tokio::test]
    async fn release_policy_retain_on_conflict() {
        let backend = Arc::new(FakeDeliveryBackend::merge_fails());
        let service = CliCompletionDeliveryService::new(backend);

        let receipt = service.deliver(test_request("d-rp-review")).await.unwrap();
        assert_eq!(receipt.release_policy, ReleasePolicy::RetainForReview);
    }

    #[tokio::test]
    async fn release_policy_retain_on_regression_failure() {
        let backend = Arc::new(FakeDeliveryBackend::regression_fails());
        let service = CliCompletionDeliveryService::new(backend);

        let receipt = service.deliver(test_request("d-rp-fail")).await.unwrap();
        assert_eq!(receipt.release_policy, ReleasePolicy::RetainForFailure);
    }

    // ── Checkpoint extension structure ───────────────────────────────────

    #[tokio::test]
    async fn checkpoint_extension_has_correct_structure() {
        let backend = Arc::new(FakeDeliveryBackend::all_pass());
        let service = CliCompletionDeliveryService::new(backend);

        let receipt = service.deliver(test_request("d-ext")).await.unwrap();

        let ext = build_delivery_checkpoint_extension(&receipt);
        assert_eq!(ext["delivery_id"], "d-ext");
        assert_eq!(ext["state"], "delivered");
        assert_eq!(ext["plan_id"], "plan-a");
        assert_eq!(ext["release_policy"], "delete");
        assert!(!ext["merge_commit"].is_null());
    }

    // ── Merge slot released after conflict ──────────────────────────────

    #[tokio::test]
    async fn merge_slot_released_after_conflict() {
        let backend = Arc::new(FakeDeliveryBackend::merge_fails());
        let service = CliCompletionDeliveryService::new(backend);

        let _ = service.deliver(test_request("d-slot-conflict")).await;

        // Merge slot should be released so next delivery can proceed
        assert!(service.store().merge_slot().current_holder().is_none());
    }

    // ── Merge slot released after regression failure ────────────────────

    #[tokio::test]
    async fn merge_slot_released_after_regression_failure() {
        let backend = Arc::new(FakeDeliveryBackend::regression_fails());
        let service = CliCompletionDeliveryService::new(backend);

        let _ = service.deliver(test_request("d-slot-reg")).await;

        assert!(service.store().merge_slot().current_holder().is_none());
    }

    // ── Merge slot released after success ───────────────────────────────

    #[tokio::test]
    async fn merge_slot_released_after_success() {
        let backend = Arc::new(FakeDeliveryBackend::all_pass());
        let service = CliCompletionDeliveryService::new(backend);

        let _ = service.deliver(test_request("d-slot-ok")).await;

        assert!(service.store().merge_slot().current_holder().is_none());
    }

    // ── Resume from non-terminal state ──────────────────────────────────

    #[tokio::test]
    async fn resume_from_prepared_state() {
        let backend = Arc::new(FakeDeliveryBackend::all_pass());
        let store = DeliveryReceiptStore::new();

        // Pre-populate a Prepared receipt (simulating crash after prepare).
        let request = test_request("d-resume");
        store.insert_or_get(&request).unwrap();

        let service = CliCompletionDeliveryService::with_store(store, backend);

        let receipt = service.reconcile("d-resume").await.unwrap();
        assert_eq!(receipt.state, CompletionDeliveryState::Delivered);
    }

    // ── Store access via service ────────────────────────────────────────

    #[tokio::test]
    async fn store_tracks_deliveries() {
        let backend = Arc::new(FakeDeliveryBackend::all_pass());
        let service = CliCompletionDeliveryService::new(backend);

        assert!(service.store().is_empty());

        service.deliver(test_request("d-track")).await.unwrap();

        assert_eq!(service.store().len(), 1);
        assert!(service.store().get("d-track").is_some());
    }

    // ── GitDeliveryBackend against a real repository ────────────────────

    /// Run git in `repo` and return its trimmed stdout.
    fn git(repo: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(repo)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn commit_all(repo: &Path, message: &str) {
        git(repo, &["add", "-A"]);
        git(repo, &["commit", "--quiet", "-m", message]);
    }

    /// A request delivering `roko/plan-a` of `repo` as verified at its
    /// current head.
    fn git_request(id: &str, repo: &Path) -> CompletionDeliveryRequest {
        CompletionDeliveryRequest {
            commit_oid: git(repo, &["rev-parse", "roko/plan-a"]),
            ..test_request(id)
        }
    }

    /// A repository where `main` and `roko/plan-a` each added their own file
    /// on top of `shared.txt`, so they merge cleanly. `main` is checked out.
    fn diverged_repo() -> tempfile::TempDir {
        let repo = tempfile::tempdir().unwrap();
        let path = repo.path();
        git(path, &["init", "--quiet", "--initial-branch=main"]);
        git(path, &["config", "user.name", "roko"]);
        git(path, &["config", "user.email", "roko@nunchi.dev"]);
        git(path, &["config", "commit.gpgsign", "false"]);
        // Roko's state, the regression checkout included, stays out of git.
        std::fs::write(path.join(".git/info/exclude"), ".roko/\n").unwrap();
        std::fs::write(path.join("shared.txt"), "base\n").unwrap();
        commit_all(path, "base");
        git(path, &["checkout", "--quiet", "-b", "roko/plan-a"]);
        std::fs::write(path.join("plan.txt"), "plan-a\n").unwrap();
        commit_all(path, "plan-a");
        git(path, &["checkout", "--quiet", "main"]);
        std::fs::write(path.join("main.txt"), "main\n").unwrap();
        commit_all(path, "main moves on");
        repo
    }

    #[tokio::test]
    async fn merge_leaves_the_user_checkout_alone() {
        let repo = diverged_repo();
        let path = repo.path();
        // The user works on their own branch, with an uncommitted edit.
        git(path, &["checkout", "--quiet", "-b", "work"]);
        std::fs::write(path.join("shared.txt"), "base\nuser edit\n").unwrap();
        let head = git(path, &["rev-parse", "HEAD"]);
        let status = git(path, &["status", "--porcelain"]);
        let main_before = git(path, &["rev-parse", "main"]);
        let plan_head = git(path, &["rev-parse", "roko/plan-a"]);

        let backend = GitDeliveryBackend::new(path.to_path_buf());
        let request = git_request("d-git-merge", path);
        let outcome = backend.merge(&request).await;

        assert!(outcome.merged, "{}", outcome.summary);
        // Making the merge moves no branch; the target moves once the
        // merge's check passed (bug-700d7c).
        assert_eq!(git(path, &["rev-parse", "main"]), main_before);
        assert_eq!(outcome.target_tip.as_deref(), Some(main_before.as_str()));
        let merge = outcome.merge_commit.clone().expect("the merge");
        let moved = backend
            .move_target(&request, &merge, outcome.target_tip.as_deref())
            .await;
        assert!(moved.moved, "{}", moved.summary);
        assert_eq!(git(path, &["symbolic-ref", "HEAD"]), "refs/heads/work");
        assert_eq!(git(path, &["rev-parse", "HEAD"]), head);
        assert_eq!(git(path, &["status", "--porcelain"]), status);
        assert_eq!(
            std::fs::read_to_string(path.join("shared.txt")).unwrap(),
            "base\nuser edit\n"
        );
        assert!(!path.join("plan.txt").exists());
        // `main` moved to a merge of its old head and the plan branch.
        let main_after = git(path, &["rev-parse", "main"]);
        assert_eq!(outcome.merge_commit.as_deref(), Some(main_after.as_str()));
        assert_eq!(git(path, &["rev-parse", "main^1"]), main_before);
        assert_eq!(git(path, &["rev-parse", "main^2"]), plan_head);
    }

    #[tokio::test]
    async fn merge_into_checked_out_target_does_not_move_it() {
        let repo = diverged_repo();
        let path = repo.path();
        // The user has the target, `main`, checked out with an uncommitted edit.
        std::fs::write(path.join("shared.txt"), "base\nuser edit\n").unwrap();
        let status = git(path, &["status", "--porcelain"]);
        let main_before = git(path, &["rev-parse", "main"]);
        let plan_head = git(path, &["rev-parse", "roko/plan-a"]);

        let backend = GitDeliveryBackend::new(path.to_path_buf());
        let outcome = backend.merge(&git_request("d-git-checked-out", path)).await;

        let summary = &outcome.summary;
        assert!(!outcome.merged, "{summary}");
        assert!(outcome.merge_commit.is_none());
        assert!(summary.contains("checked out"), "{summary}");
        assert_eq!(git(path, &["rev-parse", "main"]), main_before);
        assert_eq!(git(path, &["symbolic-ref", "HEAD"]), "refs/heads/main");
        assert_eq!(git(path, &["status", "--porcelain"]), status);
        assert_eq!(
            std::fs::read_to_string(path.join("shared.txt")).unwrap(),
            "base\nuser edit\n"
        );
        // The prepared merge is parked where the summary says.
        let parked = "refs/roko/delivered/plan-a";
        assert!(summary.contains(parked), "{summary}");
        let first_parent = git(path, &["rev-parse", &format!("{parked}^1")]);
        let second_parent = git(path, &["rev-parse", &format!("{parked}^2")]);
        assert_eq!(first_parent, main_before);
        assert_eq!(second_parent, plan_head);
    }

    #[tokio::test]
    async fn merge_conflict_is_reported_without_touching_refs() {
        let repo = diverged_repo();
        let path = repo.path();
        // Both branches rewrite shared.txt; the user is on a third branch.
        std::fs::write(path.join("shared.txt"), "main's version\n").unwrap();
        commit_all(path, "main rewrites shared.txt");
        git(path, &["checkout", "--quiet", "roko/plan-a"]);
        std::fs::write(path.join("shared.txt"), "plan's version\n").unwrap();
        commit_all(path, "plan rewrites shared.txt");
        git(path, &["checkout", "--quiet", "-b", "work"]);
        let refs = git(path, &["for-each-ref"]);
        let head = git(path, &["rev-parse", "HEAD"]);

        let backend = GitDeliveryBackend::new(path.to_path_buf());
        let outcome = backend.merge(&git_request("d-git-conflict", path)).await;

        let summary = &outcome.summary;
        assert!(!outcome.merged, "{summary}");
        assert!(outcome.merge_commit.is_none());
        assert!(summary.contains("conflict"), "{summary}");
        assert!(summary.contains("shared.txt"), "{summary}");
        assert_eq!(git(path, &["for-each-ref"]), refs);
        assert_eq!(git(path, &["rev-parse", "HEAD"]), head);
        assert_eq!(git(path, &["status", "--porcelain"]), "");
    }

    #[tokio::test]
    async fn merge_fast_forwards_a_target_that_is_behind() {
        let repo = diverged_repo();
        let path = repo.path();
        // `main` sits at the plan branch's base; the user is on `work`.
        git(path, &["checkout", "--quiet", "-b", "work"]);
        git(path, &["branch", "--force", "main", "roko/plan-a~1"]);
        let plan_head = git(path, &["rev-parse", "roko/plan-a"]);
        let backend = GitDeliveryBackend::new(path.to_path_buf());

        let outcome = backend
            .merge_into_target(&git_request("d-git-ff", path))
            .await;

        assert!(outcome.merged, "{}", outcome.summary);
        assert_eq!(outcome.merge_commit.as_deref(), Some(plan_head.as_str()));
        assert_eq!(git(path, &["rev-parse", "main"]), plan_head);

        // Delivering the branch again finds nothing left to merge.
        let again = backend
            .merge_into_target(&git_request("d-git-ff-again", path))
            .await;

        assert!(again.merged, "{}", again.summary);
        assert_eq!(again.merge_commit.as_deref(), Some(plan_head.as_str()));
        assert_eq!(git(path, &["rev-parse", "main"]), plan_head);
    }

    /// bug-700d7c: a target moves to its checked merge only from the tip the
    /// merge was made on. One that moved since is left alone, as is one whose
    /// tip was not recorded, and one checked out anywhere, whose merge is
    /// parked. One that already has the merge stays where it is.
    #[tokio::test]
    async fn the_target_moves_only_from_the_tip_its_merge_was_made_on() {
        let repo = diverged_repo();
        let path = repo.path();
        git(path, &["checkout", "--quiet", "-b", "work"]);
        let backend = GitDeliveryBackend::new(path.to_path_buf());
        let request = git_request("d-git-move", path);
        let outcome = backend.merge(&request).await;
        assert!(outcome.merged, "{}", outcome.summary);
        let merge = outcome.merge_commit.clone().expect("the merge");
        let tip = outcome.target_tip.clone().expect("the tip it was made on");
        assert_eq!(git(path, &["rev-parse", "main"]), tip);

        let moved = backend.move_target(&request, &merge, None).await;
        assert!(!moved.moved, "{}", moved.summary);
        assert!(moved.summary.contains("not recorded"), "{}", moved.summary);
        assert_eq!(git(path, &["rev-parse", "main"]), tip);

        git(path, &["branch", "--force", "main", "main~1"]);
        let moved_since = git(path, &["rev-parse", "main"]);
        let moved = backend
            .move_target(&request, &merge, Some(tip.as_str()))
            .await;
        assert!(!moved.moved, "{}", moved.summary);
        assert!(moved.summary.contains("left alone"), "{}", moved.summary);
        assert_eq!(git(path, &["rev-parse", "main"]), moved_since);
        git(path, &["branch", "--force", "main", &tip]);

        git(path, &["checkout", "--quiet", "main"]);
        let moved = backend
            .move_target(&request, &merge, Some(tip.as_str()))
            .await;
        assert!(!moved.moved, "{}", moved.summary);
        assert!(moved.summary.contains("checked out"), "{}", moved.summary);
        assert_eq!(git(path, &["rev-parse", "main"]), tip);
        assert_eq!(
            git(path, &["rev-parse", "refs/roko/delivered/plan-a"]),
            merge
        );
        git(path, &["checkout", "--quiet", "work"]);

        for _ in 0..2 {
            let moved = backend
                .move_target(&request, &merge, Some(tip.as_str()))
                .await;
            assert!(moved.moved, "{}", moved.summary);
            assert_eq!(git(path, &["rev-parse", "main"]), merge);
        }
    }

    #[tokio::test]
    async fn regression_runs_in_a_separate_checkout_of_the_merge() {
        let repo = diverged_repo();
        let path = repo.path();
        git(path, &["checkout", "--quiet", "-b", "work"]);
        let status = git(path, &["status", "--porcelain"]);
        let record = tempfile::tempdir().unwrap();
        let ran_in = record.path().join("ran-in");
        // The check records where it ran, and passes only on the merge commit.
        let script = format!(
            "pwd -P > '{}' && test -f plan.txt && test -f main.txt",
            ran_in.display()
        );
        let backend = GitDeliveryBackend::new(path.to_path_buf())
            .with_regression_steps(shell_steps([script]));
        let service = CliCompletionDeliveryService::new(Arc::new(backend));

        let request = CompletionDeliveryRequest {
            publish: false,
            ..git_request("d-git-regression", path)
        };
        let receipt = service.deliver(request).await.unwrap();

        assert_eq!(
            receipt.state,
            CompletionDeliveryState::Delivered,
            "{:?}",
            receipt.error
        );
        let main = git(path, &["rev-parse", "main"]);
        assert_eq!(receipt.merge_commit.as_deref(), Some(main.as_str()));
        let ran_in = PathBuf::from(std::fs::read_to_string(&ran_in).unwrap().trim());
        assert_eq!(
            ran_in,
            regression_checkout_path(path).canonicalize().unwrap(),
            "the regression ran outside its checkout"
        );
        assert_eq!(git(path, &["symbolic-ref", "HEAD"]), "refs/heads/work");
        assert_eq!(git(path, &["status", "--porcelain"]), status);
    }

    /// G09: the regression runs the merged code with the environment verify
    /// steps get, so a provider key in roko's environment does not reach it,
    /// while a name in `[gates] env_passthrough` does.
    #[tokio::test]
    async fn regression_command_sees_no_provider_key() {
        let repo = diverged_repo();
        let path = repo.path();
        git(path, &["checkout", "--quiet", "-b", "work"]);
        let record = tempfile::tempdir().unwrap();
        let env_file = record.path().join("env.txt");
        let search_path = std::env::var_os("PATH")
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "/usr/bin:/bin".into());
        let parent_env = [
            ("PATH", search_path),
            ("HOME", OsString::from("/tmp/regression-home")),
            ("OPENAI_API_KEY", OsString::from("sk-regression-canary")),
            ("REGRESSION_PROBE", OsString::from("passed-through")),
        ]
        .map(|(name, value)| (name.to_string(), value))
        .to_vec();
        let backend = GitDeliveryBackend::new(path.to_path_buf())
            .with_regression_steps(shell_steps([format!("env > '{}'", env_file.display())]))
            .with_env_passthrough(vec!["REGRESSION_PROBE".to_string()])
            .with_parent_env(parent_env);
        let service = CliCompletionDeliveryService::new(Arc::new(backend));

        let request = CompletionDeliveryRequest {
            publish: false,
            ..git_request("d-git-regression-env", path)
        };
        let receipt = service.deliver(request).await.unwrap();

        assert_eq!(
            receipt.state,
            CompletionDeliveryState::Delivered,
            "{:?}",
            receipt.error
        );
        let env = std::fs::read_to_string(&env_file).unwrap();
        assert!(env.lines().any(|line| line.starts_with("PATH=")), "{env}");
        assert!(env.contains("REGRESSION_PROBE=passed-through"), "{env}");
        assert!(env.contains("CARGO_TARGET_DIR="), "{env}");
        assert!(
            !env.contains("sk-regression-canary"),
            "a provider key reached the regression:\n{env}"
        );
    }

    /// gap-6b6ec1: the regression check publishes each command's start and
    /// end, with what it builds, so a host can say what the run waits for.
    #[tokio::test]
    async fn regression_check_publishes_its_steps() {
        use super::super::plan_check_events::CheckStage;
        use roko_core::DashboardEvent;

        let repo = diverged_repo();
        let path = repo.path();
        git(path, &["checkout", "--quiet", "-b", "work"]);
        let hub = crate::state_hub::StateHub::new(256);
        let mut published = hub.subscribe_events();
        let events = PlanCheckEvents::new(
            crate::runner::tui_bridge::TuiBridge::new(hub.sender()),
            "plan-a",
            CheckStage::Regression,
            "cargo-default",
        );
        let backend = GitDeliveryBackend::new(path.to_path_buf())
            .with_regression_steps(shell_steps(["true cargo test -p plan-a", "exit 4"]))
            .with_check_events(events);
        let commit = git(path, &["rev-parse", "roko/plan-a"]);

        let outcome = backend
            .run_regression(&git_request("d-git-check-events", path), &commit)
            .await;

        assert!(!outcome.passed, "{}", outcome.summary);
        let mut seen = Vec::new();
        while let Ok(envelope) = published.try_recv() {
            match envelope.payload {
                DashboardEvent::PlanCheckStarted {
                    plan_id,
                    stage,
                    step,
                    steps,
                    name,
                    ..
                } => seen.push(format!("started {plan_id} {stage} {step}/{steps} {name}")),
                DashboardEvent::PlanCheckFinished {
                    step,
                    passed,
                    exit_code,
                    ..
                } => seen.push(format!("finished {step} {passed} {exit_code:?}")),
                _ => {}
            }
        }
        assert_eq!(
            seen,
            [
                "started plan-a regression 1/2 true",
                "finished 1 true Some(0)",
                "started plan-a regression 2/2 exit",
                "finished 2 false Some(4)",
            ]
        );
    }

    /// bug-3203c4: the regression checkout comes free as its holder lets go,
    /// though another process still shares the lock's open file, as one
    /// forked meanwhile does until it execs. Closing the file alone left the
    /// lock held until that process let go too.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_regression_checkout_comes_free_when_its_holder_lets_go() {
        use fs2::FileExt as _;

        let dir = tempfile::tempdir().expect("tempdir");
        let checkout = dir.path().join("regression-checkout");
        let held = lock_regression_checkout(&checkout).await.expect("the lock");
        let shared = held.0.try_clone().expect("the lock's open file");
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .stdin(std::process::Stdio::from(shared))
            .spawn()
            .expect("a process sharing the lock's open file");
        drop(held);
        let lock = std::fs::File::open(checkout.with_extension("lock")).expect("the lock file");
        let free = lock.try_lock_exclusive();
        let _ = child.kill();
        let _ = child.wait();
        free.expect("the regression checkout is free");
    }

    /// bug-7b62ff: a cancel stops the post-merge regression check at once.
    /// The running step dies with everything it started (its process group),
    /// the delivery says the check was stopped and by what, and the
    /// regression checkout is free for the next delivery.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_cancel_stops_the_post_merge_regression_check() {
        use super::super::plan_runner::PlanRunInterrupt;
        use crate::check_process_probe::{sleeping_step, wait_for_exit, wait_for_pids};
        use fs2::FileExt as _;

        let repo = diverged_repo();
        let path = repo.path().to_path_buf();
        git(&path, &["checkout", "--quiet", "-b", "work"]);
        let scratch = tempfile::tempdir().expect("tempdir");
        let pids = scratch.path().join("pids");
        let stop = PlanRunInterruptHandle::default();
        let backend = GitDeliveryBackend::new(path.clone())
            .with_regression_steps(shell_steps([
                sleeping_step(&pids),
                "touch never".to_string(),
            ]))
            .with_stop(stop.clone());
        let commit = git(&path, &["rev-parse", "roko/plan-a"]);
        let request = git_request("d-git-cancel", &path);
        let regression =
            tokio::spawn(async move { backend.run_regression(&request, &commit).await });
        let running = wait_for_pids(&pids).await;

        stop.request(PlanRunInterrupt::Cancel);
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(10), regression)
            .await
            .expect("the stopped check ends at once")
            .expect("the regression task");

        assert!(!outcome.passed, "{}", outcome.summary);
        assert!(
            outcome
                .summary
                .contains("post-merge regression stopped for plan-a"),
            "{}",
            outcome.summary
        );
        assert!(
            outcome.summary.contains("a cancel request stopped it"),
            "{}",
            outcome.summary
        );
        assert_eq!(outcome.stopped_by.as_deref(), Some("cancel"));
        let stopped = outcome.checks.last().expect("the stopped check");
        assert_eq!(stopped.stopped_by.as_deref(), Some("cancel"));
        assert_eq!(stopped.exit_code, None);
        assert_eq!(outcome.checks.len(), 1, "the step after it ran");
        for pid in running {
            wait_for_exit(pid).await;
        }
        let lock = regression_checkout_path(&path).with_extension("lock");
        let lock = std::fs::File::open(&lock).expect("the checkout's lock file");
        lock.try_lock_exclusive()
            .expect("the regression checkout is free");
    }

    /// bug-3c4600: the post-merge regression check, which every serve and
    /// Hermes run delivers through, runs without GitHub tokens, the person's
    /// `gh` login or a key roko loaded.
    #[cfg(unix)]
    #[test]
    fn regression_checks_get_the_check_environment() {
        crate::check_env_probe::run_child(
            "graph_execution::delivery::tests::regression_check_env_child",
        );
    }

    /// Run by [`regression_checks_get_the_check_environment`] only.
    #[cfg(unix)]
    #[tokio::test]
    async fn regression_check_env_child() {
        use crate::check_env_probe::{PASSED, assert_check_env, begin_child, dump_env_command};
        let Some(_run) = begin_child() else {
            return;
        };
        let repo = diverged_repo();
        let path = repo.path();
        git(path, &["checkout", "--quiet", "-b", "work"]);
        let dumps = tempfile::tempdir().expect("tempdir");
        let out = dumps.path().join("regression.env");
        let backend = GitDeliveryBackend::new(path.to_path_buf())
            .with_regression_steps(shell_steps([dump_env_command(&out)]))
            .with_env_passthrough(vec![PASSED.to_string()]);
        let commit = git(path, &["rev-parse", "roko/plan-a"]);

        let outcome = backend
            .run_regression(&git_request("d-git-check-env", path), &commit)
            .await;

        assert!(outcome.passed, "{}", outcome.summary);
        assert_check_env(&out, "the post-merge regression check");
    }

    /// backlog 3111: a delivery records each whole-plan check it ran on its
    /// receipt, with where it came from and how it ended, and writes their
    /// full output to a log beside the plan's checkpoint; a failing check
    /// records its exit code and the end of its output.
    #[tokio::test]
    async fn delivery_receipt_records_the_checks_that_ran() {
        let repo = diverged_repo();
        let path = repo.path();
        git(path, &["checkout", "--quiet", "-b", "work"]);
        let steps = shell_steps(["echo first check", "echo second check"]);
        let backend = GitDeliveryBackend::new(path.to_path_buf())
            .with_regression_steps(steps)
            .with_regression_source("authored");
        let service = CliCompletionDeliveryService::new(Arc::new(backend));
        let request = CompletionDeliveryRequest {
            publish: false,
            ..git_request("d-git-checks", path)
        };

        let receipt = service.deliver(request).await.unwrap();

        assert_eq!(
            receipt.state,
            CompletionDeliveryState::Delivered,
            "{:?}",
            receipt.error
        );
        let checks: Vec<DeliveryCheck> =
            serde_json::from_value(receipt.extensions[DELIVERY_CHECKS_EXTENSION].clone())
                .expect("the receipt's checks");
        let ran: Vec<(&str, &str, Option<i32>)> = checks
            .iter()
            .map(|check| (&*check.command, &*check.source, check.exit_code))
            .collect();
        assert_eq!(
            ran,
            [
                ("echo first check", "authored", Some(0)),
                ("echo second check", "authored", Some(0)),
            ]
        );
        assert_eq!(checks[1].output_tail, "second check");
        let log = receipt
            .regression_evidence_ref
            .clone()
            .expect("an evidence log");
        let expected = crate::graph_checkpoint::delivery_check_log(path, "plan-a");
        assert_eq!(PathBuf::from(&log), expected);
        let text = std::fs::read_to_string(&log).expect("read the evidence log");
        assert!(text.contains("$ echo first check\nfirst check\n"), "{text}");
        assert!(text.contains("second check"), "{text}");

        // A failing check records its exit code and the end of its output.
        let backend = GitDeliveryBackend::new(path.to_path_buf())
            .with_regression_steps(shell_steps(["echo broke >&2; exit 3"]));
        let commit = git(path, &["rev-parse", "roko/plan-a"]);
        let outcome = backend
            .run_regression(&git_request("d-git-checks-fail", path), &commit)
            .await;
        assert!(!outcome.passed, "{}", outcome.summary);
        let [failed] = outcome.checks.as_slice() else {
            panic!("one check ran: {:?}", outcome.checks);
        };
        assert_eq!(failed.exit_code, Some(3));
        assert_eq!(failed.output_tail, "broke");
        assert_eq!(failed.source, "default");
        assert!(
            outcome.summary.ends_with("`echo broke >&2; exit 3`: broke"),
            "{}",
            outcome.summary
        );
    }

    /// bug-f72838: a regression step that runs past its `timeout_ms` is
    /// killed, fails the check saying so after its `fail_msg`, and the steps
    /// after it do not run. The regression used to await every step with no
    /// bound, so a hung `[meta] verify` step held the delivery and the run.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_regression_step_past_its_timeout_fails_the_delivery() {
        use crate::check_process_probe::{sleeping_step, wait_for_exit, wait_for_pids};

        let repo = diverged_repo();
        let path = repo.path();
        git(path, &["checkout", "--quiet", "-b", "work"]);
        let scratch = tempfile::tempdir().expect("tempdir");
        let pids = scratch.path().join("pids");
        // Long enough for the step to write its PIDs on a loaded machine.
        let hung = VerifyStep {
            timeout_ms: 3_000,
            fail_msg: Some("the check hung".to_string()),
            ..shell_steps([sleeping_step(&pids)]).remove(0)
        };
        let backend = GitDeliveryBackend::new(path.to_path_buf())
            .with_regression_steps(vec![hung, shell_steps(["touch never"]).remove(0)]);
        let commit = git(path, &["rev-parse", "roko/plan-a"]);
        let request = git_request("d-git-timeout", path);

        let outcome = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            backend.run_regression(&request, &commit),
        )
        .await
        .expect("a step past its timeout ends the check");

        assert!(!outcome.passed, "{}", outcome.summary);
        assert_eq!(outcome.stopped_by, None, "a timeout is no stop request");
        let [timed_out] = outcome.checks.as_slice() else {
            panic!("the step after the hung one ran: {:?}", outcome.checks);
        };
        assert_eq!(timed_out.exit_code, None);
        assert_eq!(timed_out.output_tail, "timed out after 3s");
        assert!(
            outcome
                .summary
                .ends_with("`: the check hung: timed out after 3s"),
            "{}",
            outcome.summary
        );
        for pid in wait_for_pids(&pids).await {
            wait_for_exit(pid).await;
        }
        assert!(!regression_checkout_path(path).join("never").exists());
    }

    /// bug-8cf581: consecutive deliveries run their regression in one
    /// checkout, reset to each merge commit with no earlier delivery's
    /// untracked files, so Cargo reuses the build of every crate the
    /// commits share.
    #[tokio::test]
    async fn regression_checkouts_reuse_a_stable_path() {
        let repo = diverged_repo();
        let path = repo.path();
        git(path, &["checkout", "--quiet", "-b", "work"]);
        let record = tempfile::tempdir().unwrap();
        let log = record.path().join("runs");
        // Each run records where it ran and at which commit, and fails on
        // an earlier run's leftovers.
        let script = format!(
            "pwd -P >> '{log}' && git rev-parse HEAD >> '{log}' && test ! -e leftover.txt \
             && touch leftover.txt",
            log = log.display()
        );
        let backend = GitDeliveryBackend::new(path.to_path_buf())
            .with_regression_steps(shell_steps([script]))
            .with_regression_target_dir(record.path().join("target"));
        let request = git_request("d-git-stable", path);
        let commits = [
            git(path, &["rev-parse", "roko/plan-a"]),
            git(path, &["rev-parse", "main"]),
        ];

        for commit in &commits {
            let outcome = backend.run_regression(&request, commit).await;
            assert!(outcome.passed, "{}", outcome.summary);
        }

        let checkout = regression_checkout_path(path).canonicalize().unwrap();
        let expected = commits
            .iter()
            .map(|commit| format!("{}\n{commit}\n", checkout.display()))
            .collect::<String>();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), expected);
        assert_eq!(git(path, &["symbolic-ref", "HEAD"]), "refs/heads/work");
        assert_eq!(git(path, &["status", "--porcelain"]), "");
    }

    /// bug-453481: delivery merges the commit the plan's gates verified.
    /// A commit added to the branch afterwards stays off the target, and the
    /// summary says it waits for a delivery of its own.
    #[tokio::test]
    async fn merge_takes_the_verified_commit_not_the_branch_head() {
        let repo = diverged_repo();
        let path = repo.path();
        let request = git_request("d-git-verified", path);
        let verified = request.commit_oid.clone();
        // After verification, a late write lands on the plan branch.
        git(path, &["checkout", "--quiet", "roko/plan-a"]);
        std::fs::write(path.join("late.txt"), "not verified\n").unwrap();
        commit_all(path, "late, unverified commit");
        let late = git(path, &["rev-parse", "roko/plan-a"]);
        git(path, &["checkout", "--quiet", "-b", "work"]);
        let main_before = git(path, &["rev-parse", "main"]);

        let backend = GitDeliveryBackend::new(path.to_path_buf());
        let outcome = backend.merge_into_target(&request).await;

        let summary = &outcome.summary;
        assert!(outcome.merged, "{summary}");
        let main_after = git(path, &["rev-parse", "main"]);
        assert_eq!(outcome.merge_commit.as_deref(), Some(main_after.as_str()));
        assert_eq!(git(path, &["rev-parse", "main^1"]), main_before);
        assert_eq!(git(path, &["rev-parse", "main^2"]), verified);
        let late_reached = std::process::Command::new("git")
            .args(["merge-base", "--is-ancestor", &late, "main"])
            .current_dir(path)
            .status()
            .unwrap();
        assert!(
            !late_reached.success(),
            "the unverified commit reached main"
        );
        assert!(summary.contains(&late), "{summary}");
        assert_eq!(git(path, &["rev-parse", "roko/plan-a"]), late);
    }

    /// bug-453481: without its verified commit on the branch, delivery merges
    /// nothing and moves no ref: the commit id is missing, names no commit,
    /// or is not on the branch any more.
    #[tokio::test]
    async fn merge_fails_closed_without_the_verified_commit_on_the_branch() {
        let repo = diverged_repo();
        let path = repo.path();
        git(path, &["checkout", "--quiet", "-b", "work"]);
        let refs = git(path, &["for-each-ref"]);
        let off_branch = git(path, &["rev-parse", "main"]);
        let backend = GitDeliveryBackend::new(path.to_path_buf());

        for (commit_oid, reason) in [
            ("", "not a commit id"),
            ("roko/plan-a", "not a commit id"),
            (
                "0123456789abcdef0123456789abcdef01234567",
                "does not resolve",
            ),
            (off_branch.as_str(), "not on branch"),
        ] {
            let request = CompletionDeliveryRequest {
                commit_oid: commit_oid.to_string(),
                ..test_request("d-git-unverified")
            };
            let outcome = backend.merge(&request).await;
            let summary = &outcome.summary;
            assert!(!outcome.merged, "{commit_oid}: {summary}");
            assert!(outcome.merge_commit.is_none(), "{commit_oid}");
            assert!(summary.contains(reason), "{commit_oid}: {summary}");
            assert_eq!(git(path, &["for-each-ref"]), refs, "{commit_oid}");
        }
    }

    /// bug-aaa924: the regression builds into a target dir that is outside
    /// its temporary checkout and outlives it, so later deliveries start
    /// warm; by default the one gates use.
    #[tokio::test]
    async fn regression_checkout_reuses_a_warm_target_dir() {
        let repo = diverged_repo();
        let path = repo.path();
        git(path, &["checkout", "--quiet", "-b", "work"]);
        let record = tempfile::tempdir().unwrap();
        let (seen, ran_in) = (record.path().join("seen"), record.path().join("ran-in"));
        let script = format!(
            "printf '%s\\n' \"$CARGO_TARGET_DIR\" >> '{}' && pwd -P > '{}'",
            seen.display(),
            ran_in.display()
        );
        let shared = record.path().join("shared-target");
        let backend = GitDeliveryBackend::new(path.to_path_buf())
            .with_regression_steps(shell_steps([script]))
            .with_regression_target_dir(shared.clone());
        let merge = git(path, &["rev-parse", "roko/plan-a"]);
        let request = git_request("d-git-warm", path);

        for _ in 0..2 {
            let outcome = backend.run_regression(&request, &merge).await;
            assert!(outcome.passed, "{}", outcome.summary);
        }

        let seen = std::fs::read_to_string(&seen).unwrap();
        let expected = format!("{}\n", shared.display());
        assert_eq!(
            seen,
            expected.repeat(2),
            "each delivery shares one target dir"
        );
        let ran_in = PathBuf::from(std::fs::read_to_string(&ran_in).unwrap().trim());
        assert!(
            !shared.starts_with(&ran_in),
            "the target dir is inside the checkout"
        );

        // By default its own, beside the checkout (bug-be2a53); a relative
        // override is taken from the workdir, an empty one keeps the default.
        let workdir = Path::new("/repo");
        let own = regression_target_dir(workdir);
        assert_eq!(
            GitDeliveryBackend::new(workdir.into()).regression_target_dir,
            own
        );
        assert_eq!(own.parent(), regression_checkout_path(workdir).parent());
        for (configured, expected) in [
            ("", own.clone()),
            ("/t", PathBuf::from("/t")),
            ("out", workdir.join("out")),
        ] {
            let backend = GitDeliveryBackend::new(workdir.into())
                .with_regression_target_dir(configured.into());
            assert_eq!(backend.regression_target_dir, expected, "{configured:?}");
        }
    }

    /// bug-be2a53: the regression builds in its own target dir although
    /// roko's environment exports a `CARGO_TARGET_DIR` that the gates and the
    /// person's checkout build in, and inherits no shared build dir: cargo
    /// would take their builds of a crate for the merge's.
    #[tokio::test]
    async fn regression_builds_in_its_own_target_dir() {
        let repo = diverged_repo();
        let path = repo.path();
        git(path, &["checkout", "--quiet", "-b", "work"]);
        let record = tempfile::tempdir().unwrap();
        let env_file = record.path().join("env.txt");
        let shared = path.join("target");
        let search_path = std::env::var_os("PATH")
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "/usr/bin:/bin".into());
        let parent_env = vec![
            ("PATH".to_string(), search_path),
            ("CARGO_TARGET_DIR".to_string(), shared.clone().into()),
            (
                "CARGO_BUILD_BUILD_DIR".to_string(),
                shared.join("build").into(),
            ),
        ];
        let backend = GitDeliveryBackend::new(path.to_path_buf())
            .with_regression_steps(shell_steps([format!("env > '{}'", env_file.display())]))
            .with_parent_env(parent_env);
        let merge = git(path, &["rev-parse", "roko/plan-a"]);

        let outcome = backend
            .run_regression(&git_request("d-git-own-target", path), &merge)
            .await;

        assert!(outcome.passed, "{}", outcome.summary);
        let env = std::fs::read_to_string(&env_file).unwrap();
        let own = regression_target_dir(path);
        assert!(
            env.lines()
                .any(|line| line == format!("CARGO_TARGET_DIR={}", own.display())),
            "{env}"
        );
        assert!(
            !own.starts_with(regression_checkout_path(path)),
            "{}",
            own.display()
        );
        assert!(
            !env.lines()
                .any(|line| line.starts_with("CARGO_BUILD_BUILD_DIR=")),
            "a shared build dir reached the regression:\n{env}"
        );
    }

    /// Give the person's checkout at `repo` a CMake build tree in an ignored
    /// `build/`, holding a target it built, and return the checkout's
    /// canonical path, as CMake records it.
    fn with_build_tree(repo: &Path) -> PathBuf {
        let exclude = repo.join(".git/info/exclude");
        let ignored = std::fs::read_to_string(&exclude).unwrap();
        std::fs::write(&exclude, format!("{ignored}build/\n")).unwrap();
        let root = repo.canonicalize().unwrap();
        std::fs::create_dir_all(root.join("build")).unwrap();
        std::fs::write(
            root.join("build/CMakeCache.txt"),
            format!("CMAKE_HOME_DIRECTORY:INTERNAL={}\n", root.display()),
        )
        .unwrap();
        std::fs::write(root.join("build/built"), "built\n").unwrap();
        root
    }

    /// The first line of the check log `outcome` names: which build trees
    /// the check started from.
    fn build_trees_line(outcome: &DeliveryRegressionOutcome) -> String {
        let log = outcome.evidence_ref.as_ref().expect("a check log");
        let log = std::fs::read_to_string(log).unwrap();
        log.lines().next().unwrap_or_default().to_string()
    }

    /// gap-dc24dd: the regression checkout gets a warm copy of each of the
    /// person's checkout's build trees it lacks, relocated to it, as attempt
    /// checkouts do, so the first delivery in a workspace does not build from
    /// nothing; later deliveries keep what it built there. Its check log
    /// says which.
    #[tokio::test]
    async fn the_regression_checkout_starts_with_the_workdirs_build_trees() {
        let repo = diverged_repo();
        let path = repo.path();
        let root = with_build_tree(path);
        // The check needs the person's build, and builds on it.
        let backend =
            GitDeliveryBackend::new(path.to_path_buf()).with_regression_steps(shell_steps([
                "test -f build/built && echo again >> build/built",
            ]));
        let request = git_request("d-git-warm-trees", path);
        let merge = git(path, &["rev-parse", "roko/plan-a"]);

        let mut started_from = Vec::new();
        for _ in 0..2 {
            let outcome = backend.run_regression(&request, &merge).await;
            assert!(outcome.passed, "{}", outcome.summary);
            assert!(!outcome.summary.contains("cold"), "{}", outcome.summary);
            started_from.push(build_trees_line(&outcome));
        }

        assert_eq!(
            started_from,
            [
                "[a warm check: given warm copies of your checkout's build trees `build`]",
                "[a warm check: the regression checkout's own build trees `build`]",
            ]
        );
        let checkout = regression_checkout_path(path).canonicalize().unwrap();
        assert_eq!(
            std::fs::read_to_string(checkout.join("build/built")).unwrap(),
            "built\nagain\nagain\n"
        );
        let cache = std::fs::read_to_string(checkout.join("build/CMakeCache.txt")).unwrap();
        assert_eq!(
            cache,
            format!("CMAKE_HOME_DIRECTORY:INTERNAL={}\n", checkout.display())
        );
        assert_eq!(
            std::fs::read_to_string(root.join("build/built")).unwrap(),
            "built\n",
            "the person's tree changed"
        );
    }

    /// gap-dc24dd: a cold check (`[meta] cold_verify`) starts from no build
    /// trees: the regression checkout's own are removed, none is given, and
    /// the regression's cargo target dir is emptied, so no earlier build
    /// output reaches it. Its summary and check log say so.
    #[tokio::test]
    async fn a_cold_regression_check_starts_from_no_build_trees() {
        let repo = diverged_repo();
        let path = repo.path();
        let root = with_build_tree(path);
        let record = tempfile::tempdir().unwrap();
        let target = record.path().join("target");
        let request = git_request("d-git-cold", path);
        let merge = git(path, &["rev-parse", "roko/plan-a"]);
        // An earlier delivery built in the checkout and in the target dir.
        let earlier = GitDeliveryBackend::new(path.to_path_buf())
            .with_regression_steps(shell_steps([
                "mkdir -p build \"$CARGO_TARGET_DIR\" && touch build/left \"$CARGO_TARGET_DIR/left\"",
            ]))
            .with_regression_target_dir(target.clone());
        let outcome = earlier.run_regression(&request, &merge).await;
        assert!(outcome.passed, "{}", outcome.summary);
        assert!(target.join("left").exists());

        let cold = GitDeliveryBackend::new(path.to_path_buf())
            .with_regression_steps(shell_steps([
                "test ! -e build && test ! -e \"$CARGO_TARGET_DIR/left\"",
            ]))
            .with_regression_target_dir(target)
            .with_cold_check(true);
        let outcome = cold.run_regression(&request, &merge).await;

        assert!(outcome.passed, "{}", outcome.summary);
        assert_eq!(
            outcome.summary,
            "post-merge regression passed for plan-a, from no build trees (a cold check)"
        );
        assert_eq!(
            build_trees_line(&outcome),
            "[a cold check: the regression checkout starts from no build trees and an empty \
             cargo target dir]"
        );
        assert!(
            root.join("build/built").exists(),
            "the person's tree is gone"
        );
    }

    /// bug-2f70cd: every delivery's receipt says what its whole-plan check
    /// started from, passed or failed. A passed check's summary used to be
    /// dropped, so a cold check that passed was recorded only in the plan's
    /// check log, which its next delivery overwrites.
    #[tokio::test]
    async fn a_passed_cold_check_s_receipt_says_it_ran_cold() {
        let record = tempfile::tempdir().unwrap();
        let mut receipts = Vec::new();
        for (cold, step) in [(true, "test ! -e build"), (false, "exit 1")] {
            let repo = diverged_repo();
            let path = repo.path();
            git(path, &["checkout", "--quiet", "-b", "work"]);
            let backend = GitDeliveryBackend::new(path.to_path_buf())
                .with_regression_steps(shell_steps([step]))
                .with_regression_target_dir(record.path().join(format!("target-{cold}")))
                .with_cold_check(cold);
            let service = CliCompletionDeliveryService::new(Arc::new(backend));
            let request = CompletionDeliveryRequest {
                publish: false,
                ..git_request(&format!("d-git-build-trees-{cold}"), path)
            };
            receipts.push(service.deliver(request).await.unwrap());
        }

        let [passed, failed] = receipts.as_slice() else {
            unreachable!("two deliveries");
        };
        assert_eq!(
            passed.state,
            CompletionDeliveryState::Delivered,
            "{:?}",
            passed.error
        );
        assert_eq!(failed.state, CompletionDeliveryState::RegressionFailed);
        let build_trees = |receipt: &CompletionDeliveryReceiptV1| -> DeliveryBuildTrees {
            serde_json::from_value(receipt.extensions[DELIVERY_BUILD_TREES_EXTENSION].clone())
                .expect("the receipt's build trees")
        };
        assert_eq!(
            build_trees(passed),
            DeliveryBuildTrees {
                cold: true,
                started_from: "a cold check: the regression checkout starts from no build \
                               trees and an empty cargo target dir"
                    .to_string(),
            }
        );
        assert_eq!(
            build_trees(failed),
            DeliveryBuildTrees {
                cold: false,
                started_from: "a warm check: neither the regression checkout nor your \
                               checkout has build trees"
                    .to_string(),
            }
        );
    }
}

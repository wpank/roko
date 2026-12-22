+++
id = "gap-7c5ed5"
kind = "gap"
title = "The worktree manager keeps public methods only its tests call as seams for live reattach and acceptance logic (discover_existing, accepted_for_plan, create_for_plan, ensure_for_plan)"
status = "done"
triage = "verified"
severity = "p3"
size = "M"
subsystem = ["roko-cli/worktree"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "c3fd2aed5"
source = "tmp/refactor-2026-12-09/audit/cli-plan.md#PLAN-14"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/cli-plan.md"
anchors = ["crates/roko-cli/src/orchestrator/worktree/mod.rs::ensure_for_attempt_controlled", "crates/roko-cli/src/orchestrator/worktree/mod.rs::discover_existing", "crates/roko-cli/src/orchestrator/worktree/cleanup.rs::reclaim_idle"]
links = { depends_on = [], blocks = [], related = ["bug-7e2251"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE '^    pub (async )?fn (discover_existing|accepted_for_plan|create_for_plan|ensure_for_plan)\\b' crates/roko-cli/src/orchestrator/worktree/mod.rs"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T18:45:31Z"
commit = "c3fd2aed5"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-16T18:23:59Z"
forced = false
evidence = "c3fd2aed5: discover_existing deleted; create_for_plan, ensure_for_plan and accepted_for_plan moved into a test-only impl in orchestrator/worktree/tests.rs; the reattach-identity tests run through ensure_for_plan, and a_resumed_run_refuses_a_kept_checkout_that_fails_the_identity_checks runs them through create_for_attempt; rank_plans and validate_frontmatter private. cargo test -p roko-cli --lib orchestrator:: under umask 022: 151 passed; the item verify grep passes."
+++

## Problem

The worktree manager's public API is about twice what the Graph path uses, so a reader cannot tell which lifecycle
is real. With no caller outside `orchestrator/worktree/` (production or tests elsewhere): `WorktreeManager::create_for_plan`,
`ensure_for_plan`, `discover_existing`, `accepted_for_plan`, `ensure_for_attempt`, `ensure_for_attempt_controlled`,
`remove_all`, `remove_reflex_replay`, `snapshot`/`from_snapshot` with `WorktreeSnapshot`, `format_task_branch_name`,
`isolation_statuses` and `reclaim_idle`.

## Why it matters

Dead API keeps ~1,000 lines of manager code and part of the 3,871-line `worktree/tests.rs` compiling, and invites
new code onto lifecycles nothing runs.

## Where

`crates/roko-cli/src/orchestrator/worktree/mod.rs`, `cleanup.rs`, `git_ops.rs` (`await_owned_operation_controlled`,
`await_optional_deadline`, used only by `ensure_for_attempt_controlled`), `worktree/tests.rs`.

## Current state

Checked 2026-12-09 against the audit's PLAN-14 list; several of its claims do not hold:
- Live, not dead: `check_health` (called by `isolation_status`, which graph_execution/workspaces.rs uses) and
  `WorktreeIsolationStatus` (what `isolation_status` returns); plan_discovery's `rank_plans`, `validate_frontmatter`
  and `ValidationError` (`discover_plans` calls the first two; `DiscoveryError::Invalid` holds the third). The most
  those can become is private.
- Test seams for live behaviour, not plain dead code: `discover_existing` drives the reattach-identity tests
  (`inherited_git_environment_cannot_spoof_reattach_identity`, `discover_existing_rejects_foreign_repository_worktree`,
  `..._rejects_nonreciprocal_admin_gitdir_link`), which guard `try_reattach_locked_with_branch`, the code that
  `create_for_attempt` and acceptance use; `accepted_for_plan` is how the acceptance tests read what `accept_attempt`
  recorded; `create_for_plan` (33 uses) and `ensure_for_plan` (34) are fixtures across the file.
- Deleting `ensure_for_attempt_controlled` strands `await_owned_operation_controlled`, `await_optional_deadline` and
  `WorktreeOperationError` in git_ops.rs.

## Plan

1. Delete what only its own tests use: `ensure_for_attempt`, `ensure_for_attempt_controlled` (and the git_ops
   helpers and `WorktreeOperationError` it strands), `remove_all`, `remove_reflex_replay`, `reclaim_idle`,
   `isolation_statuses`, `snapshot`/`from_snapshot`/`WorktreeSnapshot`, `format_task_branch_name`, with their tests.
2. Rewrite the reattach-identity tests against a live entry point (`create_for_attempt` re-attaching a kept checkout,
   bug-056b40), then delete `discover_existing`.
3. Make `create_for_plan`, `ensure_for_plan` and `accepted_for_plan` `#[cfg(test)]` helpers (or move them into
   tests.rs), so production API is what the Graph path calls.
4. Make `rank_plans`, `validate_frontmatter` and `ValidationError` private to plan_discovery.rs if nothing else needs
   them.

## Done when

Each listed method is gone or `#[cfg(test)]`, `cargo test -p roko-cli --lib orchestrator::worktree` passes under
umask 022 (bug-7e2251 covers umask 002), and the reattach-identity checks keep a test.

## Notes

Leave bug-7e2251's `validate_repository_directory` check alone (it awaits a decision). Found while doing PLAN-14 in the
2026-12-09 refactor round (tmp/refactor-2026-12-09/audit/cli-plan.md).

2026-12-09: step 1 done in 54f097438 (ensure_for_attempt, ensure_for_attempt_controlled with WorktreeOperationError and its git_ops helpers, remove_reflex_replay with validate_reflex_replay_id, remove_all, reclaim_idle, isolation_statuses, snapshot/from_snapshot/WorktreeSnapshot and format_task_branch_name deleted with their five tests). Steps 2-4 remain; the verify now checks only their methods.

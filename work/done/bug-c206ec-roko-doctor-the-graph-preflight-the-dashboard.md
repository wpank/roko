+++
id = "bug-c206ec"
kind = "bug"
title = "roko doctor, the Graph preflight, the dashboard and ACP's @status and @diff write the person's .git/index: their git status and git diff refresh its stat data under index.lock (bug-62760a's class)"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["roko-acp"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "4165e7ddb"
source = "refactor round 2026-12-09, cross-cutting worker RG4 (xcut), 2026-12-11"
discovered_from = "agent:refactor-2026-12-09 RG4 (xcut)"
anchors = ["crates/roko-execution/src/diagnostics/checks.rs::check_git", "crates/roko-cli/src/tui/views/git_view.rs::run_git", "crates/roko-cli/src/tui/dashboard.rs::run_dashboard_git_diff", "crates/roko-acp/src/bridge_events/context.rs::resolve_at_mention"]
links = { depends_on = [], blocks = [], related = ["bug-62760a", "bug-399240"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn git_check_writes_nothing' crates/roko-execution/src && grep -rqw 'fn dashboard_git_reads_write_nothing' crates/roko-cli/src && grep -rqw 'fn git_at_mentions_write_nothing' crates/roko-acp/src && cargo test -p roko-execution --lib git_check_writes_nothing && cargo test -p roko-cli --lib dashboard_git_reads_write_nothing && cargo test -p roko-acp --lib git_at_mentions_write_nothing"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T01:50:28Z"
commit = "4165e7ddb"
by = "agent:refactor-2026-12-09 RG4 (xcut)"
executor = "claude-agent"
forced = false
evidence = "4165e7ddb on work/refactor-xcut: roko-execution's git check passes --no-optional-locks; the dashboard's git view (run_git) and diff pass --no-optional-locks and -c diff.autoRefreshIndex=false; ACP's @status passes --no-optional-locks and @diff the config (a probe on git 2.39.5 showed --no-optional-locks stops git status writing the index but not git diff). Red first: git_check_writes_nothing, dashboard_git_reads_write_nothing and git_at_mentions_write_nothing all failed before with rewrote .git/index, and all three pass with the fix in full runs of roko-execution's and roko-acp's tests and roko-cli's lib tests; roko-cli's lib and bin tests pass. The chat sites are bug-2b0db2."
+++

## Problem

Four read-only paths run `git status` or `git diff` in the person's own checkout without keeping git from writing
`.git/index`: roko-execution's git check (`roko doctor` and the Graph preflight, `git status --porcelain -z`), the
dashboard's git view (`git status --short`, `git diff`, `git diff --numstat`), the dashboard's diff
(`git diff HEAD`), and ACP's `@status` and `@diff` mentions. When the index's stat data for a file is stale (its
time moved, its bytes did not), `git status` refreshes it and writes the index back under `index.lock`, and
`git diff` does the same through `diff.autoRefreshIndex`. The person's own git command, or their editor's, can then
fail on `index.lock`. A probe on git 2.39.5 showed that `--no-optional-locks` stops `git status` from writing but
not `git diff`; `-c diff.autoRefreshIndex=false` stops `git diff`.

## Why it matters

A view never writes (bug-399240's rule; bug-62760a fixed the same class for `roko plan status` and `roko diagnose`).
`DiagnosticService::run` promises that a run with `allow_repairs = false` mutates nothing.

## Where

- `crates/roko-execution/src/diagnostics/checks.rs::check_git`
- `crates/roko-cli/src/tui/views/git_view.rs::run_git` (every git call of the git view), and
  `crates/roko-cli/src/tui/dashboard.rs::run_dashboard_git_diff`
- `crates/roko-acp/src/bridge_events/context.rs::resolve_at_mention`

## Current state

Fixed on work/refactor-xcut: the git check passes `--no-optional-locks`; the git view's `run_git` passes
`--no-optional-locks -c diff.autoRefreshIndex=false` and the dashboard's diff goes through it; ACP's `@status`
passes `--no-optional-locks` and `@diff` `-c diff.autoRefreshIndex=false`. Patch and `--numstat` output still leave
out a file whose stat data alone is stale (checked by the tests). Not views, left as they are: the prompt builder's
workspace context, the ACP runner's change snapshot and gate autopsy, the cloud worker, gate input, spec red-on-base.
roko-serve's read routes diff commit to commit, which touches no index. roko chat's `/git`, `/diff` and
chat_host's `roko.toml` check have the same problem in RG3's files: a separate item.

## Plan

Red first: one test per crate makes a checkout whose index holds stale stat data for a committed file, runs the
path, and compares `.git/index`'s bytes, inode and time before and after. Then add the flags.

## Done when

The three tests pass and the `[[verify]]` passes.

## Notes

Found by the refactor round's cross-cutting worker (RG4, xcut), 2026-12-11.

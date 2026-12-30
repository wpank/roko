+++
id = "bug-bc3944"
kind = "bug"
title = "roko status --quick ignored --json and dropped --details; roko status --cfactor wrote c-factor.jsonl under the shared read lock"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/status"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "63b9c6480"
source = "audit cli-consistency CLI-05 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-05"
anchors = ["crates/roko-cli/src/commands/status.rs::QuickStatus", "crates/roko-cli/src/commands/status.rs::cfactor_details", "crates/roko-learn/src/runtime_feedback/cfactor_snapshot.rs::compute_cfactor_snapshot"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'refresh_cfactor_snapshot' crates/roko-cli/src/commands/status.rs && grep -qw 'fn status_quick_json_is_the_quick_report' crates/roko-cli/tests/cli_fallback.rs && cargo test -p roko-cli --bin roko the_cfactor_is_computed_and_not_recorded && cargo test -p roko-cli --test cli_fallback status_quick_json_is_the_quick_report"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T19:05:05Z"
commit = "63b9c6480"
forced = false
evidence = "63b9c6480: roko status --quick builds one QuickStatus (crates/roko-cli/src/commands/status.rs: provider, learning, workspace, roko_toml, healthy) rendered as the same three lines or, with --json, as JSON, exit 1 when not healthy either way; --quick conflicts with --details and --cfactor. --cfactor computes the snapshot with roko_learn compute_cfactor_snapshot (now public) and records nothing; its trend runs over the history plus that snapshot. Red on main behaviour (warm build of b983bde81): --json status --quick printed three text lines, status --quick --details ran silently, status --cfactor created .roko/learn/c-factor.jsonl. Green: the_cfactor_is_computed_and_not_recorded and quick_status_json_says_what_its_lines_say (bin tests), status_quick_json_is_the_quick_report (tests/cli_fallback.rs), e2e status_cfactor_reports_trend_and_components still passes; rcargo test -p roko-cli and -p roko-learn pass, clippy clean."
+++

## Problem

- `roko status --quick --json` printed the three text lines, not JSON, and `roko status --quick --details` printed the
  quick lines and dropped `--details` without a word (`quick` conflicted with `cfactor` only, and returned before
  any `cli.json` check).
- `roko status --cfactor` appended a snapshot to `.roko/learn/c-factor.jsonl` (`refresh_cfactor_snapshot`) while
  holding only the shared workspace lock, the one readers take; the flag's help said "Compute and persist", the
  root help "Compute and show".

## Why it matters

A health probe scripted as `roko status --quick --json` could not parse its answer; a status view that writes on a
flag breaks the read-only-view rule (bug-399240) and the lock discipline. Audit CLI-05 (p3) of the round-4 CLI
audit.

## Where

`crates/roko-cli/src/commands/status.rs`: `StatusArgs`, `QuickStatus`, `cfactor_details`;
`crates/roko-learn/src/runtime_feedback/cfactor_snapshot.rs::compute_cfactor_snapshot` (now public).

## Current state

Fixed on `work/r4-cli-status`. `--quick` builds one `QuickStatus` (`provider`, `learning`, `workspace`, `roko_toml`,
`healthy`) and renders it as the same three lines or, with `--json`, as JSON; the exit code is 1 when it is not
healthy in both. `--quick` conflicts with `--details` and `--cfactor`. `--cfactor` computes the snapshot with
`compute_cfactor_snapshot` and records nothing; its trend runs over the history plus the computed snapshot, the same
values as when it appended first. The flag help now says it computes and shows, as the root help does.

## Plan

Done as above.

## Done when

`the_cfactor_is_computed_and_not_recorded` (status.rs) and `status_quick_json_is_the_quick_report`
(tests/cli_fallback.rs) pass, and status.rs no longer calls `refresh_cfactor_snapshot`.

## Notes

C-Factor history now grows only from `roko bench` and `roko knowledge dream run`, the other two callers of
`refresh_cfactor_snapshot`; the readers (dashboard, `roko show learning`, dreams) are unchanged.

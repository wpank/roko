+++
id = "bug-d2a366"
kind = "bug"
title = "roko status --json was not the report roko status prints: spliced with format! from the older internals report, with a hard-coded \"health\":\"ready\""
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "c7099495a"
source = "audit agent-cmd CMD-08 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/commands/status.rs::cmd_status", "crates/roko-cli/src/status_view.rs::StatusReport", "crates/roko-cli/src/status.rs::SessionStatus"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn status_json_is_the_report_the_text_prints' crates/roko-cli/tests && grep -rqw 'fn the_json_report_is_what_the_text_shows' crates/roko-cli/src && ! grep -rqF 'base.len() - 1' crates/roko-cli/src && cargo test -p roko-cli --lib the_json_report_is_what_the_text_shows && cargo test -p roko-cli --test cli_fallback status_json"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T20:55:49Z"
commit = "c7099495a"
by = "commit trailer"
executor = "unknown"
forced = false
evidence = "c7099495a on work/refactor-cmd. roko status --json serializes status_view::WorkspaceStatus plus next (StatusReport), and --details/--cfactor add a typed StatusDetails that the text view renders too; no health key, no format! splice, events.jsonl read in one pass; cmd_status moved to commands/status.rs; SessionStatus display_text/display_json removed. Red first: status_json_is_the_report_the_text_prints failed (no project, a health key) and passes now, with the_json_report_is_what_the_text_shows, the_latest_run_counts_its_own_gate_verdicts, status_json_reports_unpriced_call_count, e2e status_cfactor_reports_trend_and_components and the status tests of --bin roko and --lib; clippy -p roko-cli clean."
+++

## Problem

`roko status --json` was not the report `roko status` prints. The text view is `status_view::collect`
(what is running, how the last runs ended, the spend, the Next command; gap-7a3f11), but under `--json`
that block was skipped and the JSON was the older internals report, built by chopping the last byte off
`SessionStatus::display_json()` and appending hand-escaped fields with `format!`. It hard-coded
`"health":"ready"` whatever the probes said (the text path's own health check registered only an
`AlwaysUpProbe`, so it measured nothing either), and the JSON branch parsed all of `.roko/events.jsonl` into
a `Vec<Value>` to find one run line.

## Why it matters

Scripts, the portal and agents could not get by JSON what a person sees; the splice yields invalid JSON if
`display_json()` ever ends differently; `health` lied. The text `--details` view and the JSON computed the
same internals twice, with different fields.

## Where

- `crates/roko-cli/src/commands/status.rs` (was a re-export of `util::cmd_status`)
- `crates/roko-cli/src/status_view.rs` (`WorkspaceStatus`, `StatusReport`)
- `crates/roko-cli/src/status.rs` (`SessionStatus`, which only `roko serve` reads now)

## Current state

Fixed on work/refactor-cmd: one report feeds both views. `--json` serializes `WorkspaceStatus` (project,
runs with state/tasks/spend/dir/merge command, plans, today/month spend, unpriced calls) plus `next`, the
command the text's Next line shows; `--details`/`--cfactor` add `details`, a typed `StatusDetails` collected
once and rendered by the text view too (signal counts, efficiency events and role profiles, agent pids,
executor plans, latest run or episode, gates, experiments, gate thresholds, costs, c-factor, diagnostics).
No `health` key or line; the event log is read in one pass. `cmd_status` moved out of util.rs into
commands/status.rs; `SessionStatus::display_text`/`display_json` and the fields only they read are gone.

## Plan

As above.

## Done when

`roko status --json` parses, carries `project`, `runs`, `plans` and `next` like the text, has no `health`
key, and keeps internals under `details` only with `--details`; the verify passes.

## Notes

The old top-level keys (`signal_counts`, `cost_by_model`, `gates`, `runner`, `total_cost_usd`, ...) moved
under `details` (or went, for the daemon/runner/process-ledger fields the text never showed). No reader in
this repo, the portal or the Hermes plugin used them.

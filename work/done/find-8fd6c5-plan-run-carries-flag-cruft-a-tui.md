+++
id = "find-8fd6c5"
kind = "finding"
title = "plan run carries flag cruft: a TUI switch named approval, a no-op --no-tui, five hidden rejected flags, and a Runner-v2 file as the --resume-plan sentinel"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "b4d8ee639"
source = "audit agent-cmd CMD-19 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/commands/plan.rs::PlanCmd", "crates/roko-cli/src/graph_checkpoint.rs"]
links = { depends_on = [], blocks = [], related = ["bug-f12b2d"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn plan_run_takes_only_the_flags_it_implements' crates/roko-cli/src/ && ! grep -q 'state-snapshot.json' crates/roko-cli/src/main.rs crates/roko-cli/src/commands/plan.rs && cargo test -p roko-cli --bin roko plan_run_takes_only_the_flags_it_implements"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T15:41:46Z"
commit = "b4d8ee639"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:20Z"
forced = false
evidence = "b4d8ee639 (test fixed in 7f39f3e2e): the five hidden rejected flags, graph_unsupported_flags, --no-tui and the approval name of --tui are gone (main_tests plan_run_takes_only_the_flags_it_implements); roko resume reads only .roko/state/graph; the --resume-plan sentinel was already the Graph root (R2-2), so rg state-snapshot.json in main.rs and plan.rs is empty. --resume-plan keeps its optional value, as roko-acp passes it with a space."
+++

## Problem

the bare-flag value is a deleted engine's file, which graph_checkpoint.rs translates back ("Both mean resume from the canonical Graph checkpoint root"); `roko resume` with nothing to resume says `no snapshot found at .roko/state/executor.json`, naming a Runner-v2 file. The rejected flags have been rejected since `363df94f9` (2026-10-01); clap's own "unexpected argument" error would serve.

## Why it matters

three layers (clap sentinel, translation table, probing) for "resume the Graph checkpoints"; misleading names (`approval` is the dashboard switch); dead flags inflate `plan run`'s 30-odd options.

## Where

commands/plan.rs:213-236 (`--resume-plan` with `default_missing_value = ".roko/state/state-snapshot.json"`, `approval` with `visible_alias = "tui"`, `no_tui`), plan.rs:297-323 (hidden `--skip-preflight`, `--screenshots`, `--screenshot-interval`, `--screenshot-dir`, `--batch-size`), plan.rs:3458-3498 (`graph_unsupported_flags`), main.rs:596-603 (same sentinel on `roko run`), graph_checkpoint.rs:75-81 (`DEFAULT_RUNNER_RESUME_PATHS` maps the sentinel back to `.roko/state/graph/`), plan.rs:2262-2295 (`roko resume` probes `state-snapshot.json`, then `.roko/state/graph`, then `executor.json`)

## Current state

Not done in the 2026-12-09 refactor round (RC3 reached CMD-01..06, 08, 12 and 13 on work/refactor-cmd). Note
that work/refactor-cmd already removed the per-command `--workdir`/`--json` fields, the deprecated commands and
the typed-overrides layer, so line numbers in the audit text below have moved.

## Plan

type `resume_plan` as `Option<Option<PathBuf>>` (bare flag = `Some(None)` = Graph root; the `Do` variant already uses this shape for `--continue`), delete `DEFAULT_RUNNER_RESUME_PATHS` after a reader for old scripts is no longer needed, and make `roko resume` look only at `.roko/state/graph/`. Rename the field `approval` to `tui` (keep `--approval` as an alias if anything passes it). Delete the five hidden flags and the matching `graph_unsupported_flags` arms; keep `--no-tui` until the release after 2026-11-12, then drop it.

## Done when

parse tests: `roko plan run --resume-plan plans/x` yields `Some(None)`; `rg -n 'state-snapshot.json' crates/roko-cli/src/main.rs crates/roko-cli/src/commands/plan.rs` empty.

## Notes

Risk: an old workspace with only `.roko/state/executor.json` (pre-Graph) cannot resume, which is already true in practice since Runner-v2 is gone.
Audit: tmp/refactor-2026-12-09/audit/cli-cmd.md CMD-19 (existing: bug-f12b2d (`--force-resume` help text is wrong on the Graph path; same flag block)   reverses: none).

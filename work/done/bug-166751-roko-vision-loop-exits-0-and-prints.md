+++
id = "bug-166751"
kind = "bug"
title = "roko vision-loop exits 0 and prints complete however it stopped, and ignores --workdir, --repo, --json and ROKO_MODEL"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/vision_loop"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "d83e1c70a"
source = "round 4 CLI audit, finding CLI-03 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-03"
anchors = ["crates/roko-cli/src/commands/vision_loop.rs::cmd_vision_loop", "crates/roko-cli/src/vision_loop/orchestrator.rs::find_roko_dir", "crates/roko-cli/src/vision_loop/mod.rs::VisionLoopConfig"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'pub(crate) model' crates/roko-cli/src/commands/vision_loop.rs && grep -rqw 'fn exit_code_follows_the_stop_reason' crates/roko-cli/src && grep -rqw 'fn a_given_workspace_is_the_one_used' crates/roko-cli/src && cargo test -p roko-cli --bin roko exit_code_follows_the_stop_reason && cargo test -p roko-cli --lib a_given_workspace_is_the_one_used"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:59:20Z"
commit = "b13037f91"
forced = false
evidence = "b13037f91: vision-loop exits 0 only for TargetReached, 1 when it stopped short (iterations, regression, cancel, budget), 2 for an error, and prints stopped for those; it takes the Cli: the model is the global --model (local copy deleted, so ROKO_MODEL reaches it), --json prints the VisionLoopResult, and a --workdir or --repo workspace keeps the .roko and holds a relative target (VisionLoopConfig::workspace, find_roko_dir). exit_code_follows_the_stop_reason (bin) and a_given_workspace_is_the_one_used (lib) pass; roko-cli lib 3648 and bin 432 passed."
+++

## Problem

`roko vision-loop` printed "Vision loop complete: <reason>" and exited 0 for every way the loop can stop: the target
reached, the iterations spent, a regression rolled back, the day's budget spent (`StopReason` in
`crates/roko-cli/src/vision_loop/mod.rs`). It was the one model-calling command that got no `Cli`
(`cmd_vision_loop(args)` in `main.rs`), so it ignored `--workdir`, `--repo` and `--json`: it found its `.roko/` by
walking up from the target file, else the current directory (`find_roko_dir` in `vision_loop/orchestrator.rs`), and
printed text only. Its own `--model` shadowed the global `--model` (clap unifies the two values by id, so a
`--model` before or after the subcommand reached the loop, but `ROKO_MODEL`, which `main` applies to the global
after parsing, never did).

## Why it matters

A script or a plan's verify step that runs the loop could not tell success from a spent budget, and "complete" was
printed for a loop that stopped short. CLAUDE.md says every command takes the global `--workdir`.

## Where

`crates/roko-cli/src/commands/vision_loop.rs` (`VisionLoopArgs`, `cmd_vision_loop`), `crates/roko-cli/src/main.rs`
(the dispatch arm), `crates/roko-cli/src/vision_loop/mod.rs` (`VisionLoopConfig`), `crates/roko-cli/src/vision_loop/
orchestrator.rs` (`find_roko_dir`).

## Plan

Exit 0 only when the score held at the target; 1 when the loop stopped short (iterations, regression, cancel,
budget); 2 for an error, as for any failed command; say "stopped" rather than "complete" then. Pass `cli` in: read the
global `--model` (delete the local one), resolve a relative target file against the workspace, use the
`--workdir`/`--repo` workspace's `.roko/` when one is given (the walk from the target file stays the default), and
print the result as JSON under `--json`.

## Done when

The `[[verify]]` passes: the exit-code table is tested, `VisionLoopArgs` has no `model`, and the given workspace's
`.roko/` is the one used.

## Notes

Found by the round 4 CLI audit, finding CLI-03 (`tmp/refactor-2026-12-09/r4/audit/cli-consistency.md`). `--config`
already reached the loop: `main` makes it the process-wide config path (`set_config_path_override`), which
`load_config_unified` reads first. `StopReason::Error` and `UserCancel` are never constructed today (errors return
`Err`; nothing calls `LoopOrchestrator::cancel`); they keep their codes for the metadata files that name them.

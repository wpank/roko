+++
id = "find-19efd2"
kind = "finding"
title = "Command handlers are god functions (cmd_plan 1,196 lines, cmd_neuro 476) and util.rs is a grab-bag holding init, run, doctor, replay, index and runtime logic"
status = "open"
triage = "unverified"
severity = "p2"
goal = "core"
size = "L"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-09
source = "audit agent-cmd CMD-16 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/commands/plan.rs::cmd_plan", "crates/roko-cli/src/commands/util.rs", "crates/roko-cli/src/commands/knowledge.rs::cmd_neuro"]
links = { depends_on = [], blocks = [], related = ["gap-9681d2"], supersedes = [], duplicate_of = "" }
+++

## Problem

`status.rs` contains only `pub(crate) use super::util::cmd_status;`. `commands/init.rs` is not the `init` command: it is the library's `roko_cli::init` via `#[path = "commands/init.rs"]` (lib.rs:183), while the command handler `cmd_init` lives in util.rs. Capture-episode building (`build_capture_episode`, `persist_capture_episode`) and `preflight_provider_for_model` are runtime logic with no CLI concern.

## Why it matters

a 1,200-line match is unreviewable and untestable in parts; finding a command's code requires knowing util.rs; logic in the binary crate cannot be reused by roko-serve or ACP (which then grow their own).

## Where

commands/plan.rs:718-1914 (`cmd_plan`, 1,196 lines, one `match` over 20 subcommands with inline logic such as the `--from-backlog` generation loop at 1463-1540); commands/util.rs:694-1285 (`cmd_status`, 590 lines, five output modes); commands/knowledge.rs:825-1301 (`cmd_neuro`, 476 lines); main.rs:1935-2389 (`dispatch_subcommand`, 454 lines); commands/util.rs (2,987 lines) holding `cmd_init` (213), `cmd_run` (497, which `run_cmd.rs:231` delegates back to), `cmd_status` (694; `commands/status.rs` is a 3-line re-export), `cmd_doctor`, `cmd_replay`, `cmd_inject`, `cmd_index` (221 lines), the completion generators, the capture-episode builders (2563-2780) and the provider preflight (2780-2895)

## Current state

Not done in the 2026-12-09 refactor round (RC3 reached CMD-01..06, 08, 12 and 13 on work/refactor-cmd). Note
that work/refactor-cmd already removed the per-command `--workdir`/`--json` fields, the deprecated commands and
the typed-overrides layer, so line numbers in the audit text below have moved.

## Plan

one file per command, each with a thin handler: move `cmd_status` into status.rs, `cmd_run` into run_cmd.rs, `cmd_init` into a new `commands/init_cmd.rs` (and move the library `init` module out of `src/commands/` to `src/init.rs` so paths stop lying), `cmd_index` into `commands/index.rs`, completions into `commands/completions.rs`. Move `build_capture_episode`/`persist_capture_episode` and the preflight helpers into library modules (`runtime_feedback/episodes.rs` already owns episodes per CLAUDE.md). Split `cmd_plan` into one `async fn plan_<sub>(cli, args)` per subcommand with typed `#[derive(Args)]` structs instead of struct-variant destructuring.

## Done when

`wc -l crates/roko-cli/src/commands/util.rs` under ~400; no function over ~150 lines in commands/ (`awk` scan); `cargo test -p roko-cli` unchanged.

## Notes

Risk: big diffs collide with parallel work in plan.rs; do it in its own wave with no other plan.rs items.
Audit: tmp/refactor-2026-12-09/audit/cli-cmd.md CMD-16 (existing: gap-9681d2 (eprintln migration touches the same files)   reverses: none).

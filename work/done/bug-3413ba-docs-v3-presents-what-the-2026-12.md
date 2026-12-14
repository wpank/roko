+++
id = "bug-3413ba"
kind = "bug"
title = "docs/v3 presents what the 2026-12-09/10 refactors removed as current: --engine 'still parses', 12 kernel traits with Route/Observe/Trigger/Substrate, RuntimeServices as the shared service facade, roko-eval, schema-v2 cost state"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["docs"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "39d72b179"
source = "lead request (RE6, refactor round 2026-12-09); audit:tmp/refactor-2026-12-09/audit/repo.md#REPO-16"
discovered_from = "audit:refactor-2026-12-09 repo (REPO-16) and the round's own removals"
anchors = ["docs/v3/00-INDEX.md", "docs/v3/04-EXECUTION.md", "docs/v3/35-ARCHITECTURE.md", "docs/v3/depth/00-architecture/synapse-traits-12.md", "crates/roko-core/src/traits.rs"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["bug-fff436", "gap-f33b7c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! git grep -q -E -e 'still parse and exit|Signal \\+ 12 traits|12 kernel traits|RuntimeServices builder|roko-eval|[Ss]chema-v2 cost state|dyn Substrate' -- docs/v3 ':!docs/v3/depth/04-execution/runtime-services-builder.md' ':!docs/v3/depth/00-architecture/synapse-traits-12.md' ':!docs/v3/depth/00-architecture/substrate-trait.md'"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:15:50Z"
commit = "39d72b179"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
size = "M"
forced = false
evidence = "39d72b179 on work/refactor-docs, 56 docs/v3 files: --engine is described as removed on 2026-12-09 (fa909619c); crate rows, diagrams, protocol tables and CellContext give the 8 kernel traits, mark Route/Observe/Trigger as ProtocolId labels and show Arc<dyn Store>; synapse-traits-12.md, substrate-trait.md and the 12-trait decision record carry dated status notes; RuntimeServices is no longer called the shared facade (04-EXECUTION section 2 says where each surface assembles its services, as docs/ARCHITECTURE.md does); roko-eval rows and nodes are gone; schema v5 spend replaces schema-v2 cost state; the newcomer path points at run_graph_plan and the work graph. The verify passes (its pattern matched 36 lines before); link check, stale-phrase step and citation errata check pass."
+++

## Problem

The refactor round of 2026-12-09/10 removed code that `docs/v3`, now the canonical docs tree, still describes as
current:

- `plan run --engine` was removed on 2026-12-09 (`fa909619c`); clap rejects it as an unknown argument (exit 2).
  Fourteen `docs/v3` pages say "`--engine legacy` and `--engine runner-v2` still parse and exit with an error", list
  the flag in the command reference and its shell completion, and show it as the way to confirm the legacy engine is
  rejected.
- The kernel has 8 traits since 2026-12-10 (`55ad820cd`): Route, Observe, Trigger and the Substrate alias of Store
  are gone, `CellContext.store` is an `Arc<dyn Store>`, the universal-loop helper (`loop_tick`) and the `router`
  scaffold are gone, and `ProtocolId` keeps Route, Observe and Trigger as labels. About 30 pages still say "12
  kernel traits", list the four deleted traits as implemented, show `Arc<dyn Substrate>`, or offer `roko new router`.
- `RuntimeServices` is described as "the shared service facade for CLI, serve and ACP" in about 20 pages (including
  `04-EXECUTION.md` section 2, which says the runtime builds it "before any execution begins"). Its builder has no
  production caller (refactor audit ENG-08); plan runs assemble their services in `plan_runner.rs`, serve in
  `service_factory.rs`, ACP in `session.rs`, and the RE3 worker is deleting it.
- `roko-eval` (no dependents; RE3 is deleting it) is still a row, node or tier member in nine pages and both 3D crate
  views.
- Checkpoint schema v5 keeps a plan's spend in `checkpoint.json` (`615b8122d`, find-b6a2af); three pages still
  describe "schema-v2 cost state".
- The newcomer path in `35-ARCHITECTURE.md` points at `crates/roko-cli/src/runner/event_loop.rs` (deleted with
  Runner-v2) and `.roko/GAPS.md` (frozen), and sends readers to `docs/v2` for subsystem guides.

## Why it matters

Goal `tooling`: `docs/v3` is where readers are now sent, and these are the pages a newcomer reads first
(`00-INDEX.md`, `35-ARCHITECTURE.md`, the explorer). Each sentence above describes code that no longer exists.

## Where

The `docs/v3` pages the verify greps (chapters 00, 02, 03, 04, 05, 06, 12, 27, 32, 35, 39, the explorer, and
depth pages under 00-architecture, 02-cell, 04-execution, 16-coordination, 23-payments, 28-cli, 29-heartbeat,
32-deployment, 35-architecture, 38-signal-analysis), plus the crate data in `docs/v3/.vitepress/components/`.
The code facts: `crates/roko-cli/src/commands/plan.rs` (no `--engine`), `crates/roko-core/src/traits.rs`,
`crates/roko-core/src/cell.rs` (`ProtocolId`, `CellContext`), `crates/roko-cli/src/scaffold.rs`,
`crates/roko-cli/src/graph_checkpoint.rs`.

## Current state

`28-CLI.md` already lists the removed commands and flags with their replacements, and `fa909619c`, `55ad820cd` and
`42c90b0c6` fixed the CLI references, `00-INDEX.md`'s implementation note and the per-plan `costs.json` mentions.
History lines ("Runner-v2 remained available as `--engine legacy`", dated version rows) are accurate and stay.

## Plan

Rewrite each sentence to what is true now, naming the commit that changed it; give the two pages whose subject is a
deleted design (`synapse-traits-12.md`, `substrate-trait.md`) and the 12-trait decision record a dated status note
instead of rewriting them; drop the roko-eval rows; leave `depth/04-execution/runtime-services-builder.md` and its
sidebar entry to the worker deleting `RuntimeServices` (agreed with RE3).

## Done when

The `[[verify]]` passes: no `docs/v3` page outside the three named design pages says `--engine` still parses, "12
kernel traits", "Signal + 12 traits", "RuntimeServices builder", `roko-eval`, "schema-v2 cost state" or
`dyn Substrate`; the link check, stale-phrase step and citation errata check still pass.

## Notes

`docs/v3` also says "19 gates" in 36 files although nine gates were deleted on 2026-12-10 (find-c9245c); that is a
separate item.

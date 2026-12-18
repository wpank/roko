+++
id = "find-77b85c"
kind = "finding"
title = "161 hand-built .roko paths remain under the layout ratchet: roko-cli 94, roko-serve 39, roko-acp 24, roko-learn 4"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-core/layout"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "c43d7350e"
source = "refactor round 2, R2-14 layout, 2026-12-16"
discovered_from = "find-43c77f"
anchors = ["crates/roko-core/tests/layout_ratchet.rs::ALLOWED", "crates/roko-core/src/layout.rs::RokoLayout"]
links = { depends_on = [], blocks = [], related = ["find-43c77f"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE '^    \\(\"roko-[a-z-]+\", [0-9]+\\),' crates/roko-core/tests/layout_ratchet.rs && grep -rqw 'fn roko_dir_joins_do_not_grow' crates/roko-core/ && cargo test -p roko-core --test layout_ratchet roko_dir_joins_do_not_grow"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T11:48:51Z"
commit = "c43d7350e"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-17T10:41:09Z"
forced = false
evidence = "All 161 hand-built .roko joins (roko-cli 94, roko-serve 39, roko-acp 24, roko-learn 4) go through RokoLayout accessors, with new accessors in crates/roko-core/src/layout.rs for each file that had none (doc lines say who writes and reads each); the ratchet table ALLOWED in crates/roko-core/tests/layout_ratchet.rs is empty and rcargo test -p roko-core --test layout_ratchet passes (2 passed); lib tests of roko-core, roko-learn, roko-acp, roko-serve and roko-cli pass (1993, 1244, 231, 949, 3603)."
+++

## Problem

find-43c77f put `.roko/` paths behind one catalog (`roko_core::layout::RokoLayout`) and a ratchet
(`crates/roko-core/tests/layout_ratchet.rs`) that fails when a crate's production code builds more `.roko` paths by
hand (`.join(".roko")`, `.join(".roko/…")`) than its entry in `ALLOWED`. Refactor round 2 (2026-12-16, R2-14) migrated
roko-core, roko-fs, roko-runtime, roko-gate, roko-agent, roko-chain, roko-index, roko-std, roko-mcp-code,
roko-execution, roko-dreams and roko-neuro to zero, and most of roko-cli and roko-serve. After main's round-2 merges
(2026-12-17: plan, TUI, chat, learning) 161 joins remain, most in files other workers were changing that day:
roko-cli 94, roko-serve 39, roko-acp 24, roko-learn 4 (compose's went with the enrichment pipeline, find-74e0d3).

## Why it matters

Each hand-built path is a second spelling of a file the catalog names (or should name); the next move of that file
can miss it, and a reader is left where a writer stopped writing (find-43c77f).

## Where

`cargo test -p roko-core --test layout_ratchet roko_dir_joins_do_not_grow` names the files of a crate that has more
than its entry allows: lower an entry and run it to list them. After the 2026-12-17 merge they were:

- roko-cli: daemon.rs (12), commands/plan.rs (11), commands/knowledge.rs (8), commands/learn.rs (6),
  tui/dashboard_model.rs, serve_runtime.rs, serve_lifecycle.rs, main.rs, commands/status.rs (5 each),
  tui/state/learning.rs, tui/dashboard.rs, config_cmd.rs, commands/config_cmd.rs, chat_session.rs (3 each),
  vision_loop/orchestrator.rs, tui/fs_watch.rs, tui/app/actions/prompt.rs, chat_inline/session.rs (2 each), and one
  each in unified.rs, tui/verdicts.rs, tui/state/snapshot.rs, tui/app/actions/mod.rs, plan_generate/pipeline.rs,
  daemon/launchd.rs, commands/show.rs, chat_inline/commands.rs, chat_history.rs;
- roko-serve: routes/learning/mod.rs (5), state.rs, routes/auth.rs, routes/agents.rs, dispatch.rs (3 each),
  routes/registries.rs, routes/meta.rs, routes/deployments.rs (2 each), and one each in thirteen other route files;
- roko-acp: session.rs (9), bridge_events/cost.rs (6), bridge_events/slash_commands.rs (3), and one each in runner.rs,
  knowledge.rs, handler.rs, builtin_tools.rs, bridge_events/tools.rs and bridge_events/provenance.rs;
- roko-learn: runtime_feedback/persistence.rs (3), runtime_feedback/records.rs.

## Current state

The catalog has an accessor for most files these paths name (graph checkpoints, learn stores, agents, dreams, serve's
endpoint and token, templates, costs, …). A child with no accessor gets one in `layout.rs`, named for the file, with
a doc line saying who writes it and who reads it.

## Plan

Per file, as find-43c77f's recipe says: `X.join(".roko")` becomes `RokoLayout::for_project(X).root()`, a further join
the accessor (`learn_dir()`, `episodes_path()`, `graph_plan_dir(plan)`, …); each migrated site produces the identical
path. Lower the crate's `ALLOWED` entry in the same commit, and remove it at zero.

## Done when

`ALLOWED` in `crates/roko-core/tests/layout_ratchet.rs` is empty and the ratchet passes (the verify).

## Notes

On-disk paths must not change. Paths under the user's `~/.roko` use the same accessors through
`RokoLayout::for_project(home)`.

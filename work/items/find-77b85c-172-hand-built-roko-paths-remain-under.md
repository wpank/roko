+++
id = "find-77b85c"
kind = "finding"
title = "172 hand-built .roko paths remain under the layout ratchet: roko-cli 101, roko-serve 39, roko-acp 26, roko-learn 5, roko-compose 1"
status = "open"
triage = "unverified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-core/layout"]
created = 2026-12-16
updated = 2026-12-16
source = "refactor round 2, R2-14 layout, 2026-12-16"
discovered_from = "find-43c77f"
anchors = ["crates/roko-core/tests/layout_ratchet.rs::ALLOWED", "crates/roko-core/src/layout.rs::RokoLayout"]
links = { depends_on = [], blocks = [], related = ["find-43c77f"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE '^    \\(\"roko-[a-z-]+\", [0-9]+\\),' crates/roko-core/tests/layout_ratchet.rs && grep -rqw 'fn roko_dir_joins_do_not_grow' crates/roko-core/ && cargo test -p roko-core --test layout_ratchet roko_dir_joins_do_not_grow"
+++

## Problem

find-43c77f put `.roko/` paths behind one catalog (`roko_core::layout::RokoLayout`) and a ratchet
(`crates/roko-core/tests/layout_ratchet.rs`) that fails when a crate's production code builds more `.roko` paths by
hand (`.join(".roko")`, `.join(".roko/…")`) than its entry in `ALLOWED`. Refactor round 2 (2026-12-16, R2-14) migrated
roko-core, roko-fs, roko-runtime, roko-gate, roko-agent, roko-chain, roko-index, roko-std, roko-mcp-code,
roko-execution, roko-dreams and roko-neuro to zero, and most of roko-cli and roko-serve. 172 joins remain, in files
other workers were changing that day: roko-cli 101, roko-serve 39, roko-acp 26, roko-learn 5, roko-compose 1.

## Why it matters

Each hand-built path is a second spelling of a file the catalog names (or should name); the next move of that file
can miss it, and a reader is left where a writer stopped writing (find-43c77f).

## Where

`cargo test -p roko-core --test layout_ratchet roko_dir_joins_do_not_grow` names the files of a crate that has more
than its entry allows: lower an entry and run it to list them. On 2026-12-16 they were:

- roko-cli: daemon.rs (12), commands/plan.rs (11), commands/knowledge.rs (8), serve_runtime.rs (7),
  commands/learn.rs (6), tui/dashboard_model.rs, serve_lifecycle.rs, main.rs, commands/status.rs (5 each),
  tui/state/learning.rs, tui/dashboard.rs, plan_generate/pipeline.rs, config_cmd.rs, commands/config_cmd.rs,
  chat_session.rs (3 each), vision_loop/orchestrator.rs, tui/fs_watch.rs, tui/app/actions/prompt.rs,
  chat_inline/session.rs (2 each), and one each in unified.rs, tui/verdicts.rs, tui/state/snapshot.rs,
  tui/app/actions/mod.rs, daemon/launchd.rs, commands/show.rs, commands/experiment.rs, chat_inline/event_loop.rs,
  chat_inline/commands.rs, chat_history.rs, chat.rs;
- roko-serve: routes/learning/mod.rs (5), state.rs, routes/auth.rs, routes/agents.rs, dispatch.rs (3 each),
  routes/registries.rs, routes/meta.rs, routes/deployments.rs (2 each), and one each in thirteen other route files;
- roko-acp: session.rs (7), bridge_events/cost.rs (6), bridge_events/slash_commands.rs (3), and one each in eight
  other files;
- roko-learn: runtime_feedback/persistence.rs (3), runtime_feedback/records.rs, model_call_feedback.rs;
- roko-compose: enrichment/config.rs (the enrichment pipeline find-74e0d3 deletes).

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

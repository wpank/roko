+++
id = "find-749174"
kind = "finding"
title = "Runner-v2 still explains live code outside graph_execution: about 35 comment lines in dispatch, graph_task_dispatch and runner"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "3494ab8e2"
source = "refactor round 2026-12-15, worker R2-2 (exec), closing find-f7e12f"
discovered_from = "find-f7e12f"
anchors = ["crates/roko-cli/src/runner/gate_adapter.rs", "crates/roko-cli/src/graph_task_dispatch/feedback.rs", "crates/roko-cli/src/dispatch_v2.rs"]
links = { depends_on = [], blocks = [], related = ["find-f7e12f"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test $(grep -rliE 'runner-v2|runner v2|runner_v2' crates/roko-cli/src/runner/gate_adapter.rs crates/roko-cli/src/graph_task_dispatch/feedback.rs crates/roko-cli/src/graph_task_dispatch/verification.rs crates/roko-cli/src/graph_task_dispatch/gate_learning.rs crates/roko-cli/src/graph_task_dispatch/routing_context.rs | wc -l) -eq 0"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:38:21Z"
commit = "3494ab8e2"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:29Z"
forced = false
evidence = "Runner-v2 comments in runner/gate_adapter.rs, graph_task_dispatch (feedback, verification, gate_learning, routing_context), dispatch (factory, prompt_builder), runner (mod, merge, graph_tui_bridge, conductor_adapter, extension_loader, status_file, tui_bridge), runtime_feedback/mod.rs and explain.rs rewritten to say what the code does; history notes about old on-disk state kept; the item's verify passes"
+++

## Problem

find-f7e12f rewrote the comments in the Graph run code (graph_execution/, execution_control.rs, graph_checkpoint.rs,
runner/types.rs) that explained live code by reference to the deleted Runner-v2. About 35 such lines remain elsewhere
in crates/roko-cli/src, in files other workers owned in the 2026-12-15 round:

- dispatch_v2.rs (`Runner-v2 folds task allow/deny restrictions into this contract`), dispatch/factory.rs (`Runner v2
  supplies the persisted workspace registry`), dispatch/prompt_builder.rs (`e.g. tests, runner-v2, or the oneshot path`);
- graph_task_dispatch/feedback.rs (`the Graph engine equivalent of Runner-v2's post-dispatch`), verification.rs
  (`Mirror the Runner-v2 path in gate_dispatch.rs`), gate_learning.rs (`The roles are the ones Runner-v2 mapped`),
  routing_context.rs (`requiring the full runner-v2 internal state`);
- runner/gate_adapter.rs (seven lines: `bridges Runner-v2 gate parameters`, `compatible with the Runner-v2 event loop`),
  runner/mod.rs, runner/graph_tui_bridge.rs, runner/conductor_adapter.rs, runner/extension_loader.rs and
  runner/tui_bridge.rs (`Moved from ... during Runner-v2 deletion`), runtime_feedback/mod.rs, explain.rs.

Some are deliberate history notes about state an older roko left (commands/diagnose.rs, tui/dashboard.rs,
tui/app/tests.rs, doctor.rs, dispatch/factory.rs's set-aside pattern file) and can stay.

## Why it matters

Readers chase a module that no longer exists to understand live code. Same as find-f7e12f.

## Where

`rg -n -i 'runner-v2|runner v2|runner_v2' crates/roko-cli/src -g '!**/tests*'`.

## Plan

Rewrite each explanatory comment to say what the code does and why; delete the ones that only narrate where code
moved from; keep the history notes about old on-disk state.

## Done when

The rg above lists only history notes about state an older roko left.

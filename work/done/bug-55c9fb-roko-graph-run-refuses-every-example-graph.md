+++
id = "bug-55c9fb"
kind = "bug"
title = "roko graph run refuses every example graph, the one its help shows included: the gate graphs declare no shell capability"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["examples"]
created = 2026-12-10
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "2cda669a3"
source = "work/refactor-readmes: writing examples/README.md, 2026-12-10"
anchors = ["crates/roko-cli/src/commands/graph.rs::cmd_graph_run", "examples/graphs/linear-gates.toml", "crates/roko-graph/src/profile.rs::cell_type_required_capabilities"]
links = { depends_on = [], blocks = [], related = ["gap-1a4563"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn example_gate_graphs_pass_graph_run_preflight' crates/ && cargo test -p roko-cli example_gate_graphs_pass_graph_run_preflight"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T01:50:58Z"
commit = "2cda669a3"
by = "agent:refactor-2026-12-09 RG4 (xcut)"
executor = "claude-agent"
forced = false
evidence = "2cda669a3 on work/refactor-xcut: single-gate, linear-gates and parallel-gates declare capabilities = [read_fs, shell] under [graph.policy]; graph_run_preflight holds the checks roko graph run makes before a node runs. Red first: example_gate_graphs_pass_graph_run_preflight failed on single-gate.toml (cell-capability-denied: requires Shell) and passed with the examples fixed, as did the other 7 commands::graph tests; roko-cli's lib and bin tests pass."
+++

## Problem

`roko graph run` refuses every graph in `examples/graphs/`, including the one its own help shows
(`roko graph run examples/graphs/linear-gates.toml`, in `crates/roko-cli/src/commands/graph.rs`). The gate graphs
(`single-gate.toml`, `linear-gates.toml`, `parallel-gates.toml`) fail the authored-graph preflight:

```
error: authored graph preflight failed (1 error(s)): [cell-capability-denied] node 'compile' (cell_type
'gate.compile') requires Shell which is not granted by the profile
```

`cmd_graph_run` grants `read_fs`, `bus` and `shell`, but an elevated capability such as `shell` also has to be
declared in the graph's `[graph.policy] capabilities` (`AuthoredGraphProfile`, `crates/roko-graph/src/profile.rs`),
and these files declare none. With `capabilities = ["read_fs", "shell"]` added under `[graph.policy]`, the same
graph passes preflight and runs its gate. The other example graphs are refused for reasons of their own: two use
`agent.task`, which needs `llm` (gap-1a4563), and four use stub cells.

Seen on 2026-12-10 with the prebuilt `target/debug/roko` of 2026-12-09, run in a scratch directory; the preflight
code and the example files are unchanged on main since.

## Why it matters

The first graph command a newcomer copies from the help or from `examples/` fails. `examples/README.md` has to
document the refusal instead of the example.

## Where

- `examples/graphs/single-gate.toml`, `linear-gates.toml`, `parallel-gates.toml`: no `[graph.policy] capabilities`.
- `crates/roko-cli/src/commands/graph.rs::cmd_graph_run`: the workspace grant and the preflight.
- `crates/roko-graph/src/profile.rs`: the capability matrix (`cell_type_required_capabilities`).

## Current state

`crates/roko-graph/tests/example_graphs.rs` checks that every example parses and keeps its shape, not that it
passes `roko graph run`'s preflight.

## Plan

1. Declare `capabilities = ["read_fs", "shell"]` under `[graph.policy]` in the three gate graphs (or decide that
   `roko graph run` grants `shell` to a graph that declares nothing, and say so in the help).
2. Add a test that runs the authored-graph preflight over each example graph and expects the gate graphs to pass
   and the others to be refused with their reason.
3. Update the "Graph definitions" section of `examples/README.md`.

## Done when

The test passes and `roko graph run examples/graphs/linear-gates.toml` gets past preflight.

## Notes

Found while writing `examples/README.md` (work/refactor-readmes).

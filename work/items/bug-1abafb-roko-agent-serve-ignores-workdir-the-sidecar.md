+++
id = "bug-1abafb"
kind = "bug"
title = "roko agent serve ignores --workdir: the sidecar reads its config, registers and looks for its graph in the current directory"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/agent"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "found while doing bug-ed20cf (refactor round 4 wave 3, work/r4-cli-small, 2026-12-30)"
discovered_from = "item:bug-ed20cf"
anchors = ["crates/roko-cli/src/agent_serve.rs::AgentServeRuntimeConfig", "crates/roko-cli/src/agent_serve.rs::run"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-ed20cf"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn agent_serve_runs_in_the_workdir' crates/roko-cli && cargo test -p roko-cli agent_serve_runs_in_the_workdir"
+++

## Problem

`roko --workdir ~/code/app agent serve --agent-id a` runs the sidecar against the current directory's workspace,
not `~/code/app`'s: `AgentServeRuntimeConfig` reads its config and model (`try_build_dispatcher`), records itself in
the sidecar registry (`build_server`'s start hook), looks for the cognitive-loop graph (`try_start_cognitive_loop`)
and removes its registry entry on shutdown (`run`), each in `std::env::current_dir()`. `agent_serve::run` is given
the workspace (`resolve_workdir`), as its other arms use it, but `AgentCmd::Serve` drops it.

## Why it matters

CLAUDE.md says every command takes the global `--workdir`. `roko agent start` spawns the sidecar with its current
directory set to the workspace, so it works; a host or script that starts `agent serve` itself with `--workdir`
gets a sidecar that reads another project's config and registers in another project's `agents.json`, where `roko
agent list` and `roko agent chat` of the right project never find it.

## Where

`crates/roko-cli/src/agent_serve.rs`: `run` (the `AgentCmd::Serve` arm), `AgentServeRuntimeConfig` (`run`,
`build_server`, `try_start_cognitive_loop`, `try_build_dispatcher`).

## Current state

bug-ed20cf made `roko agent chat` resolve its agent in the workspace `run` is given. `AgentServeRuntimeConfig` has
no field for the workspace.

## Plan

Give `AgentServeRuntimeConfig` the workspace (`from_args(args, model_override, workdir)`) and use it in the four
places instead of `current_dir()`. Test that `roko --workdir W agent serve`, run from another directory, records
itself in W's `.roko/runtime/agents.json`.

## Done when

`agent_serve_runs_in_the_workdir` passes.

+++
id = "bug-5971dc"
kind = "bug"
title = "Tests write roko state into their crate directory: a test run leaves a .roko (immune ledger locks, agent PID files, a provider-health lock, agent logs) in roko-agent, roko-acp, roko-agent-server, roko-cli, roko-gate, roko-serve and tests/"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-agent", "roko-cli", "roko-serve", "roko-acp", "roko-agent-server", "roko-gate"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
source = "W2's TMPDIR, HOME and worktree probe of main e440a3d02's 241 test binaries (refactor round, 2026-12-09)"
discovered_from = "agent:W2 (refactor round 2026-12-09), while fixing bug-234204"
anchors = ["crates/roko-agent/src/tool_loop/agent_wrapper.rs::ToolLoopAgent::new", "crates/roko-agent/src/immune_boundary.rs::wrap_provider_agent"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-234204"], supersedes = [], duplicate_of = "" }
+++

## Problem

Tests write roko state into their crate directory, the cwd cargo gives them, instead of a temp directory of their
own. A run of main e440a3d02's test binaries, each with an empty TMPDIR and HOME and its package dir as cwd, left
these in a fresh worktree (they are gitignored, so `git status` does not show them):

| Binary | Left in its package dir |
|---|---|
| roko-agent lib | `.roko/immune/agent-controls.json.lock`, `.roko/immune/tool-controls.json.lock`, `.roko/runtime/agent-pids/` |
| roko-acp lib | `.roko/learn/provider-health.json.lock` |
| roko-agent-server lib | `.roko/agents/{test-agent,agent-1,agent-relay}/log` |
| roko-cli lib | `.roko/learn/provider-health.json.lock`, `.roko/runtime/agent-pids/<pid>-<n>.json` |
| roko-gate lib | `.roko/runtime/agent-pids/` |
| roko-serve lib | `.roko/immune/agent-controls.json.lock`, `.roko/runtime/agent-pids/` |
| tests (end_to_end) | `.roko/runtime/agent-pids/` |

The main checkout has the same directories from older runs (`crates/roko-agent/.roko/immune/…`, dated from August).

A full `cargo test --workspace` in a fresh worktree also leaves `.roko/roko.log.<date>` and `.roko/runtime/roko.lock`
in the checkout's root `.roko` (tracked, for `GAPS.md`): roko-cli's
`tests/plan_validate.rs::five_stale_plans_pass_plan_validate` runs `roko plan validate` on the real tree's plans with
the repository root as its cwd.

## Why it matters

Goal tooling. State in the source tree is shared by every test run in that checkout, so two runs at once share an
immune ledger, a provider-health file and a PID registry, and a test can see what another run left. It is the
in-tree form of bug-234204, which put the same state in `/tmp`.

## Where

Defaults that fall back to the process's cwd when a caller passes no root:
- `ToolLoopAgent::new` takes `std::env::current_dir()` as its worktree, and so as its immune root;
- `wrap_provider_agent` takes `current_dir()` as the immune root when the options carry none;
- the agent PID registry under `.roko/runtime/agent-pids` and the provider-health registry are opened relative to
  the cwd by some callers.

## Plan

1. For each binary above, find the tests that write there: run the binary with `--list`, then each module alone,
   and look for the new `.roko` (the probe in bug-234204's notes does this).
2. Give those tests a temp directory of their own (a worktree path, an immune root, a working dir), as bug-234204
   did for the `/tmp` writers.
3. Where a production default is the cwd, decide whether it should stay; a test should never rely on it.

## Done when

A run of each binary above, with its package dir as cwd, leaves no `.roko` there.

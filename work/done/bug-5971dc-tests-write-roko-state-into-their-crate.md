+++
id = "bug-5971dc"
kind = "bug"
title = "Tests write roko state into their crate directory: a test run leaves a .roko (immune ledger locks, agent PID files, a provider-health lock, agent logs) in roko-agent, roko-acp, roko-agent-server, roko-cli, roko-gate, roko-serve and tests/"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-agent", "roko-cli", "roko-serve", "roko-acp", "roko-agent-server", "roko-gate"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "e88874241"
source = "W2's TMPDIR, HOME and worktree probe of main e440a3d02's 241 test binaries (refactor round, 2026-12-09)"
discovered_from = "agent:W2 (refactor round 2026-12-09), while fixing bug-234204"
anchors = ["crates/roko-agent/src/tool_loop/agent_wrapper.rs::ToolLoopAgent::new", "crates/roko-agent/src/immune_boundary.rs::wrap_provider_agent"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-234204"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'Tests leave no roko state in the checkout' .github/workflows/ci.yml && grep -rqw 'fn an_unkeyed_registry_writes_no_record' crates/roko-agent/src && cargo test -p roko-agent --lib an_unkeyed_registry_writes_no_record && cargo test -p roko-cli --test plan_validate five_stale_plans_pass_plan_validate"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T18:10:25Z"
commit = "a597271a0"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-16T15:15:48Z"
forced = false
evidence = "8412ee579 and a597271a0, with work/r2-acp 52c7c5fae and work/r2-serve (routes/gateway.rs deleted). A probe ran all 226 workspace test binaries, each with an empty TMPDIR and HOME and its package dir as cwd, listing everything new under any .roko of the worktree, and bisected the writers. Fixed: the agent PID registry no longer uses the cwd until set_registry_root keys it (an_unkeyed_registry_writes_no_record, red on 7af3bd6a6); tests that built agents with no immune root (roko-agent lib and three integration tests), the agent-server sidecar tests (default log path), and plan_validate five_stale_plans_pass_plan_validate (now validates copies in a temp workspace) pass temp dirs; roko-acp lib provider-health lock gone with b967b68b4. After: no binary leaves a .roko in its crate or in the root .roko, except roko-acp protocol_conformance (fixed on work/r2-acp 52c7c5fae) and roko-serve routes::gateway (deleted on work/r2-serve). Guard: CI step Tests leave no roko state in the checkout."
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

## Notes

2026-12-16 (R2-8, refactor round 2): every writer at 7af3bd6a6 found and fixed. The probe ran all 226 test binaries
of the workspace one at a time, each with an empty TMPDIR and HOME and its package dir as cwd, listed everything new
under any `.roko` of the worktree (empty directories included), and bisected each binary that left something by
module, then by test. The writers:

- The agent PID registry (`roko-agent/src/process/registry.rs`) used the current directory as its workspace until a
  process keyed it, so every test binary that registered a child left `.roko/runtime/agent-pids/`, sometimes with a
  record, in its crate: roko-agent, roko-cli, roko-gate, roko-serve, `tests/`. Now an unkeyed registry keeps its
  records in memory only. The CLI keys it at startup and the ACP server for its editor's workspace, so roko's own
  processes are unchanged (`an_unkeyed_registry_writes_no_record`, red on 7af3bd6a6: the record path was
  `crates/roko-agent/.roko/runtime/agent-pids/4343-7.json`).
- The immune ledgers: tests that built an agent with no immune root or working dir, so the provider boundary or the
  tool loop fell back to the cwd. roko-agent lib: `model_call_service::tests::force_backend_*` (3),
  `openai_compat_backend::tests::api_model_tool_calls_reach_the_live_output`,
  `provider::openai_compat::tests::mcp_bridge_http_executes_discovered_tool_through_live_client`, eight
  `provider::tests`; roko-agent's `provider_integration`, `subprocess_safety_parity` and `gemini_integration`. Each
  now passes a temp directory. Every production caller already passes its workspace, so the cwd fallback in
  `wrap_provider_agent` and `ToolLoopAgent::new` stays.
- The sidecar's log, `.roko/agents/<id>/log` relative to the cwd by default: roko-agent-server's `messaging` tests
  and its `sidecar_integration` and `relay_registration` tests now log to a temp directory.
- The checkout's root `.roko`: `five_stale_plans_pass_plan_validate` ran `roko plan validate` in the repository, so
  `roko` wrote its log and took its workspace lock there. It now validates a copy of each plan, with the files its
  tasks read and the repository's `roko.toml`, in a temp workspace.
- roko-acp lib's `.roko/learn/provider-health.json.lock` (`SessionManager::new(PathBuf::from("."))`): gone with
  bug-c3c2dc's change, since a registry that recorded nothing no longer writes on drop.

Two more writers are fixed on other branches of the round: roko-acp's `tests/protocol_conformance.rs` ran its server in
the crate dir (work/r2-acp 52c7c5fae), and `routes::gateway`'s two tests wrote roko-serve's immune lock (the file is
deleted on work/r2-serve). With those merged, a full run of the workspace's tests leaves nothing in the checkout.

The guard: CI's Test + Clippy job runs "Tests leave no roko state in the checkout" after `cargo test --workspace`. It
fails on any file or empty directory in a `.roko` of the checkout that git does not track.

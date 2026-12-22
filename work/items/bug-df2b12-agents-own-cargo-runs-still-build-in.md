+++
id = "bug-df2b12"
kind = "bug"
title = "Agents' own cargo runs still build in an exported CARGO_TARGET_DIR that every attempt worktree shares, so an agent can see a sibling attempt's build of a crate"
status = "open"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["roko-core/child_env"]
created = 2026-10-17
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "bug-be2a53 worker 2026-10-17: the check-side fix leaves tool commands and provider CLIs on the shared dir"
discovered_from = "work:bug-be2a53"
anchors = ["crates/roko-core/src/child_env.rs::apply_gate_env", "crates/roko-core/src/child_env.rs::CredentialScrub", "crates/roko-core/src/child_env.rs::drop_shared_build_dirs", "crates/roko-std/src/tool/builtin/bash.rs", "crates/roko-std/src/tool/builtin/run_tests.rs"]
links = { depends_on = [], blocks = [], related = ["bug-be2a53"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn tool_commands_keep_only_their_own_build_dirs' crates/roko-core/src/ && cargo test -p roko-core --lib tool_commands_keep_only_their_own_build_dirs"
+++

## Problem

bug-be2a53 made check commands drop an inherited `CARGO_TARGET_DIR`, `CARGO_BUILD_TARGET_DIR` or
`CARGO_BUILD_BUILD_DIR` that names a directory outside the check's own, so gates in different checkouts no longer
share builds. The agent's own builds still share them:

- the commands an agent runs through roko's tools (`bash`, `run_tests`, ACP's `bash`) get the gate policy
  (`child_env::apply_gate_env`), which keeps every `CARGO_*` variable;
- provider CLIs (Claude Code's own Bash tool, Codex, ...) keep their inherited environment minus credentials
  (`CredentialScrub`).

So with `CARGO_TARGET_DIR` exported, an agent's `cargo check` in attempt worktree B can take attempt A's build of a
crate as fresh, because cargo names a workspace crate's build alike in every checkout and B's copy is older. The
agent then sees a pass on code that does not compile, or a failure against A's API. Its builds also never warm the
worktree's own `target/`, which is where its gates now build.

## Why it matters

Agents act on that feedback. A false compile pass costs an attempt at the gate, and a false failure sends the agent
after a problem that is not in its tree. The FAST lane shares the canonical repository's target with agents on
purpose (`dispatch_v2.rs::shared_target_dir`, `ROKO_AGENT_SHARED_TARGET=1`), so it has the same hazard.

## Where

- `crates/roko-core/src/child_env.rs::apply_gate_env` (tool commands) and `CredentialScrub` (provider CLIs).
- `crates/roko-cli/src/dispatch_v2.rs::shared_target_dir` (the FAST lane's sharing). 2026-12-15: deleted with the
  test-only CLI invocation builder it belonged to (find-30598f); nothing live read `ROKO_AGENT_SHARED_TARGET`
  (find-f855ec), so the FAST lane's sharing named here never ran.
- The check-side rule to reuse: `child_env.rs::build_dir_is_own` and `drop_shared_build_dirs` (bug-be2a53).

## Current state

Checks follow the rule since bug-be2a53. Tool commands and provider CLIs do not.

## Plan

1. Give tool commands and provider CLIs that run in an attempt worktree the checks' rule: keep a cargo build dir
   only when it is inside their directory. The agent's builds and the gates' then share the worktree's own target.
2. Decide whether the FAST lane keeps its deliberate sharing. If it does, document the hazard where it is enabled.

## Done when

- [ ] A tool command an agent runs in an attempt worktree does not inherit a `CARGO_TARGET_DIR` outside it, and a
  test pins it.

2026-12-22 sweep: still true at 0fce7fe60. apply_gate_env (roko-core child_env.rs:691) keeps any CARGO_TARGET_DIR; drop_shared_build_dirs runs only for check commands (apply_check_env_with). roko-std's bash_tool_keeps_toolchain_env test pins the current behaviour (it expects CARGO_TARGET_DIR=/tmp/tool-target kept with the worktree at temp_dir), so the fix must change that test. The FAST-lane sharing in dispatch_v2.rs is gone (find-30598f); step 2 of the plan no longer applies.

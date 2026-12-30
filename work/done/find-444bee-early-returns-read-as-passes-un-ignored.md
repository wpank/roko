+++
id = "find-444bee"
kind = "finding"
title = "Early returns read as passes: un-ignored live tests, git-gated worktree tests that skip under CI, and WASM ignores with no reason"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-agent", "roko-cli"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "3afc4d5cc"
source = "audit test-quality TQ-08 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-08"
anchors = ["crates/roko-agent/src/openai_compat_backend.rs::live_openai_gpt4o_accepts_request", "crates/roko-agent/tests/ollama_tool_loop.rs", "crates/roko-agent/tests/provider_integration.rs::glm_zai_direct_live_http", "crates/roko-cli/tests/ollama_e2e.rs", "crates/roko-cli/src/orchestrator/worktree/tests.rs::git_available", "crates/roko-cli/src/serve_runtime.rs::serve_preflight_rejects_required_init_failure_before_bind"]
links = { depends_on = [], blocks = [], related = ["bug-92bd7d"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rnE --include='*.rs' '^[[:space:]]*#\\[ignore\\][[:space:]]*$' crates && grep -q 'CI provides it' crates/roko-cli/src/orchestrator/worktree/tests.rs && ! grep -rq 'ROKO_TEST_OLLAMA' crates/ && grep -B2 'async fn live_openai_gpt4o_accepts_request' crates/roko-agent/src/openai_compat_backend.rs | grep -q 'ignore = \"live' && cargo test -p roko-agent --lib openai_compat_backend"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T20:05:08Z"
commit = "693b32f7e"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "live_openai_gpt4o_accepts_request, glm_zai_direct_live_http, ollama_tool_loop_read_file and the three ollama_e2e tests are #[ignore = live: ...; run with --ignored] (listed by cargo test -- --ignored --list); the Ollama tests lose the ROKO_TEST_OLLAMA gate and its env registry entry; the two keyed tests keep the skip line CONTRIBUTING asks for. The worktree tests git_available prints its skip line and fails under CI. The four WASM ignores carry bug-92bd7d (still 4 failures under --ignored at 3afc4d5cc). No bare #[ignore] left in crates/. Red first: git_available looking for a missing binary failed repository_flock_serializes_a_separate_process under CI=true with git is not on PATH, and CI provides it. Verify static part passes; roko-agent 2091 and roko-cli 3598 lib tests passed."
+++

## Problem

Tests that cannot run returned early and counted as passed:

- Live tests with no `#[ignore]`, which returned without a key or a local Ollama:
  `live_openai_gpt4o_accepts_request` (`crates/roko-agent/src/openai_compat_backend.rs`, a paid OpenAI call),
  `ollama_tool_loop_read_file` (`crates/roko-agent/tests/ollama_tool_loop.rs`), the three tests of
  `crates/roko-cli/tests/ollama_e2e.rs` (behind `ROKO_TEST_OLLAMA`), and `glm_zai_direct_live_http`
  (`crates/roko-agent/tests/provider_integration.rs`, behind the `integration` feature and `ZAI_API_KEY`).
- The 83 git-backed worktree tests (`crates/roko-cli/src/orchestrator/worktree/tests.rs`, through `make_manager*`
  and `git_available`) skipped when git was missing, CI included.
- Four `#[ignore]`s with no reason string, only a comment (the dormant WASM extension tests in
  `crates/roko-cli/src/runner/extension_loader.rs` and `crates/roko-cli/src/serve_runtime.rs`), tracked by no marker.

## Why it matters

CI reported these as passed, and a `cargo test <filter>` verify that selects one passed without running it. A bare
`#[ignore]` with no item never comes back.

## Where

The files above; `ROKO_TEST_OLLAMA`'s entry in `crates/roko-core/src/config/env_registry.rs`.

## Current state

Audit finding TQ-08 (`tmp/refactor-2026-12-09/r4/audit/test-quality.md`), confirmed at c95f4bfc7. The WASM tests'
item is parked bug-92bd7d.

## Plan

- Mark the six live tests `#[ignore = "live: …; run with --ignored"]`. `--ignored` is the opt-in, so the Ollama
  tests lose their `ROKO_TEST_OLLAMA` gate, which then nothing reads (its env registry entry goes too); the two that
  need a key still print a skip line and return without it, as CONTRIBUTING.md's convention for live tests says
  (and `provider_proof_matrix.rs` does).
- `git_available` says it skipped when git is missing, and fails under CI (`CI` set), which provides git.
- Give the four WASM ignores the reason `bug-92bd7d: …`.

## Done when

No bare `#[ignore]` is left in `crates/`, the live tests are listed by `cargo test -- --ignored --list`, and the
`[[verify]]` passes.

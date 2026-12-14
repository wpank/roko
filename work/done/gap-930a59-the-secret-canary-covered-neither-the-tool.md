+++
id = "gap-930a59"
kind = "gap"
title = "The secret canary covered neither the tool audit (.roko/tool_audit.jsonl) nor the tool traces (.roko/traces/) that every plan run writes for roko's own tool loop"
status = "done"
triage = "verified"
severity = "p1"
goal = "core"
size = "S"
subsystem = ["roko-cli/tests"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "2ea47112f"
source = "audit core CORE-12 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD1 (core)"
anchors = ["crates/roko-cli/tests/secret_canary.rs::canary_absent_from_tool_audit_and_traces_after_tool_loop_run", "crates/roko-cli/tests/common/fake_openai.rs::spawn_chat_server", "crates/roko-cli/src/graph_execution/plan_runner.rs::attach_tool_observability", "crates/roko-fs/src/tool_audit.rs::ScrubAuditAdapter"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn canary_absent_from_tool_audit_and_traces_after_tool_loop_run' crates/roko-cli/tests/secret_canary.rs && cargo test -p roko-cli --test secret_canary canary_absent_from_tool_audit_and_traces_after_tool_loop_run"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:39:54Z"
commit = "2ea47112f"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "2ea47112f on work/refactor-core. New end-to-end test canary_absent_from_tool_audit_and_traces_after_tool_loop_run (crates/roko-cli/tests/secret_canary.rs): a real plan run against a fake OpenAI-compatible provider (tests/common/fake_openai.rs, moved out of the git-guard canary) whose bash call quotes the canary; the audit admit and result lines carry the redaction tag, a trace records the call, and no file, stdout or stderr holds the canary. It passes, and fails on the admit line when attach_tool_observability audits through a scrubber without the configured secrets (mutation check). Both git-guard tool-loop tests pass with the moved helpers."
+++

## Problem

The secret canary (`crates/roko-cli/tests/secret_canary.rs`) is the end-to-end proof that a secret from a
workspace `.env` reaches no file roko writes. Its header said `roko_fs::trace_sink::JsonlTraceSink` and
`roko_fs::tool_audit::ToolAuditLog` "have no production writer yet, so no canary covers them". Both have one:
every Graph plan run attaches them in `graph_execution/plan_runner.rs::attach_tool_observability` (find-f489db),
so each tool call of roko's own tool loop leaves an admit and a result line in `.roko/tool_audit.jsonl` (through
`ScrubAuditAdapter`) and a closed trace under `.roko/traces/`. The canary's plan run drives a scripted Claude CLI
agent, which runs its tools itself and never reaches roko's tool loop, so neither file was ever written in a canary
run, and nothing checked them for a leaked key.

## Why it matters

Tool audit lines record tool arguments and outputs (shell commands, file contents): the likeliest place for a
provider key to land. The two writers were wired without the canary its header asked for, so a regression in
`ScrubAuditAdapter` (or a new writer on the tool-loop path) would go unnoticed.

## Where

- `crates/roko-cli/tests/secret_canary.rs`: the canary; the new test is
  `canary_absent_from_tool_audit_and_traces_after_tool_loop_run`.
- `crates/roko-cli/tests/common/fake_openai.rs`: the fake OpenAI-compatible chat provider, moved out of
  `secrets_and_git_guard_canary.rs` so both canaries share it.
- `crates/roko-cli/src/graph_execution/plan_runner.rs::attach_tool_observability`, `crates/roko-fs/src/tool_audit.rs`,
  `crates/roko-fs/src/trace_sink.rs`: the writers under test.

## Current state

The new test runs a real `roko plan run` whose agent is an OpenAI-compatible model (the fake provider) that calls
roko's `bash` tool with the canary in its command, so the call's arguments and its output both carry it. It checks
that the audit's admit and result lines for the call exist and carry the redaction tag (the canary reached the
writer both ways and was redacted), that a trace under `.roko/traces/` records the call, and that no file in the
repository or the home directory, nor stdout or stderr, holds the canary.

## Plan

Done as described above; the header now says which writers the canary covers and how.

## Done when

The `[[verify]]` command passes, and fails when `attach_tool_observability` audits through a scrubber without the
configured secrets (mutation check).

## Notes

Production traces carry only the call id, model, role, format, timings and outcome (no arguments or output), so
they cannot leak a tool argument today; the test still sweeps them, so a richer trace event cannot add one unseen.

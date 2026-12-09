+++
id = "find-4cc978"
kind = "finding"
title = "runner/agent_stream.rs, Runner-v2's CLI subprocess spawn path, was dead (its only callers were two Dispatcher wrappers nothing called), and the safety sign that shared its prefix never matched a live agent"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["roko-cli/dispatch"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "3d2f215ea"
source = "audit cli-runner RUN-11 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC2 (runner)"
anchors = ["crates/roko-cli/src/dispatch/mod.rs::Dispatcher", "crates/roko-agent/src/provider/gemini_cli.rs::SYSTEM_SETTINGS_FILE_PREFIX"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-cli/src/runner/agent_stream.rs && ! grep -rqE 'agent_stream::|from_legacy_runner_program|PROVIDER_CONFIG_DIR_PREFIX' crates/ && grep -q 'SYSTEM_SETTINGS_FILE_PREFIX' crates/roko-cli/src/commands/safety.rs && cargo test -p roko-cli --lib commands::safety::tests::release_refuses_in_an_agent_environment"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T22:01:11Z"
commit = "3d2f215ea"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "3d2f215ea on work/refactor-runner. runner/agent_stream.rs, Dispatcher::spawn_streaming_cli_agent(_controlled) and CliProviderConfig::from_legacy_runner_program are deleted; roko-agent's GeminiCliAdapter names its settings file prefix (SYSTEM_SETTINGS_FILE_PREFIX) and roko safety release recognises a variable naming such a file instead of the roko-cli-provider-* directories only the dead path made. roko-cli lib commands::safety (6, release_refuses_in_an_agent_environment among them), dispatch_v2::, dispatch:: and chat_session:: (787) pass; roko-agent lib provider::gemini_cli (9) passes; clippy -p roko-cli -p roko-agent clean. The test-only CLI invocation builder is find-30598f."
+++

## Problem

`crates/roko-cli/src/runner/agent_stream.rs` (1,263 lines with tests) was Runner-v2's CLI subprocess spawn path:
`AgentSpawnConfig`, `AgentHandle`, startup control, termination and orphan cleanup, `spawn_agent(_controlled)` and
the stream-line parsers. Its only callers were `Dispatcher::spawn_streaming_cli_agent(_controlled)`
(dispatch/mod.rs), which nothing called; their doc still said "Runner v2 still owns the returned process handle".
`CliProviderConfig::from_legacy_runner_program` existed for it alone. The one live item was
`PROVIDER_CONFIG_DIR_PREFIX`, which `roko safety release` (commands/safety.rs) used to recognise a variable naming
a provider config roko writes for an agent's run, but only this dead path created `roko-cli-provider-*`
directories: the live Gemini CLI adapter writes `roko-gemini-settings-*.json` files, so the sign never matched a
live agent.

## Why it matters

About 740 production lines of process spawning that read as the live agent path, next to `dispatch_v2`; and a
safety sign aimed at files roko no longer writes.

## Where

- `crates/roko-cli/src/dispatch/mod.rs::Dispatcher` (the two wrappers removed)
- `crates/roko-agent/src/provider/gemini_cli.rs::SYSTEM_SETTINGS_FILE_PREFIX` (the prefix of the file roko writes)
- `crates/roko-cli/src/commands/safety.rs` (`roko safety release` recognises that file)

## Current state

Removed on work/refactor-runner. roko-agent's `GeminiCliAdapter` names its settings file's prefix
(`SYSTEM_SETTINGS_FILE_PREFIX`), and `roko safety release` refuses under a variable naming such a file. The
bug-7d13f0 rule (a broken pipe while writing the prompt counts as written) lives in roko-agent's `write_prompt`,
which the live agent paths (`exec.rs`, `claude_cli_agent.rs`) and `roko chat` use and test.

## Plan

Delete agent_stream.rs, the wrappers and the legacy constructor; point the safety sign at the file the live path
writes.

## Done when

The verify passes.

## Notes

- dispatch_v2's CLI invocation builder (`CliDispatchProvider::build_invocation`, `CliDispatchRequest`,
  `CliInvocation`, about 650 lines) built agent_stream's subprocess invocations and is test-only now: filed as a
  follow-up (see links).
- Source: tmp/refactor-2026-12-09/audit/cli-runner.md, RUN-11.

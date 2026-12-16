+++
id = "gap-499894"
kind = "gap"
title = "A Gemini CLI agent runs with its whole tool catalogue under a contract that names a tool allowlist: dispatch accepts the contract and the adapter never applies it"
status = "done"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-agent/provider"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "131c80731"
source = "refactor round 2026-12-15, R2-3 dispatch, while deleting the CLI invocation builder (find-30598f)"
discovered_from = "find-30598f"
anchors = ["crates/roko-cli/src/dispatch/provider.rs::validate_contract_support", "crates/roko-agent/src/provider/gemini_cli.rs::GeminiCliAdapter"]
links = { depends_on = [], blocks = [], related = ["find-30598f", "gap-831b17"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn gemini_cli_contract_allowlist_is_enforced_or_refused' crates/roko-cli/src crates/roko-agent/src && cargo test -p roko-cli -p roko-agent --lib gemini_cli_contract_allowlist_is_enforced_or_refused"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:56:03Z"
commit = "b774635a3"
by = "R2-9 sec (refactor round 2)"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:58Z"
forced = false
evidence = "b774635a3: GeminiCliAdapter writes a contract that restricts tools into the run's own system settings (tools.core = the built-in tools whose roko counterpart the contract permits, MCP servers shut out by an mcp.allowed sentinel and mcp.excluded *, discovery off), refuses widening arguments and unwritable settings. Red first: gemini_cli_contract_allowlist_is_enforced_or_refused and three more provider::gemini_cli tests failed against the old adapter and pass; roko-agent lib green."
+++

## Problem

A Graph task whose role contract names a tool allowlist (or forbidden tools) can run on a `gemini_cli` provider, and
the Gemini CLI agent then runs with Gemini's whole built-in tool catalogue: nothing passes the contract to it.
`validate_contract_support` (crates/roko-cli/src/dispatch/provider.rs) refuses an
allowlist only for Codex (gap-baab0a) and accepts every contract for `GeminiCli`, while roko-agent's
`GeminiCliAdapter::create_agent` (crates/roko-agent/src/provider/gemini_cli.rs) builds a bare `ExecAgent`
(`gemini -m <slug> -p`, the system prompt on stdin) that reads neither `options.agent_contract` nor `options.tools`.
Its only settings file is the turn cap's (`model.maxSessionTurns`, gap-130413).

Expected: a contract the provider cannot enforce is refused before the call, as Codex's is, or the adapter enforces it.

## Why it matters

Safety: a reviewer or auditor role restricted to read tools could edit files or run shell commands when routed to a
Gemini CLI rung. Missing or unenforceable safety contracts are meant to fail closed (CLAUDE.md, Architecture).

## Where

- crates/roko-cli/src/dispatch/provider.rs::validate_contract_support
- crates/roko-agent/src/provider/gemini_cli.rs::GeminiCliAdapter

## Current state

The test-only CLI invocation builder that find-30598f deleted (`CliProviderConfig::build_gemini_invocation`,
`gemini_system_settings_json`, `gemini_policy_tool_name`, `gemini_provider_arg_conflicts` in dispatch_v2.rs, last at
commit 69f2bf28c) wrote the policy a Gemini run needs: system settings with `tools.core` (the allowlist in Gemini's
tool names), `tools.exclude`, empty `discoveryCommand`/`callCommand`, hooks and skills off, `--extensions none`,
`--approval-mode default`, and a refusal of provider args that undo them. Nothing live ever used it.

## Plan

Either (a) fail closed now: in `validate_contract_support`, refuse a contract with an allowlist or forbidden tools for
`ProviderKind::GeminiCli`, as for Codex, so Graph failover moves the task to a provider that can enforce it; or
(b) port the deleted settings into `GeminiCliAdapter` (merge `tools.core`/`tools.exclude` into the run's own system
settings file next to `model.maxSessionTurns`, add `--extensions none` and the approval mode) and test the adapter.
(a) is small and safe; (b) keeps Gemini CLI usable for restricted roles.

## Done when

A Gemini CLI attempt under a contract with an allowlist is either refused before the call or runs with that
allowlist in its system settings, shown by a test.

## Notes

Found while deleting the builder (find-30598f, refactor round 2026-12-15). gap-831b17 is the command guard Codex
and Gemini CLI attempts lack; this item is the contract's tool allowlist.

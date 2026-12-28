+++
id = "gap-bafc59"
kind = "gap"
title = "The Cursor CLI could take a contract through its permission rules and sandbox instead of being refused every contract that restricts anything"
status = "open"
triage = "unverified"
severity = "p3"
size = "M"
subsystem = ["roko-agent/cursor-cli"]
created = 2026-12-28
updated = 2026-12-28
source = "refactor round 3 adapter-contracts worker, 2026-12-28"
discovered_from = "work:bug-1c8d6f"
anchors = ["crates/roko-agent/src/provider/cursor_cli.rs::CursorCliAdapter", "crates/roko-agent/src/cursor_cli_agent.rs"]
links = { depends_on = [], blocks = [], related = ["gap-e44df9"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn cursor_cli_holds_a_contract_to_its_permissions' crates/roko-agent/src && cargo test -p roko-agent --lib cursor_cli_holds_a_contract_to_its_permissions"
+++

## Problem

A Cursor CLI run is refused every contract that restricts anything (`provider/contract_support.rs`; the adapter
declares `ContractEnforcement::NONE`), so the Cursor CLI takes no Graph task. The CLI has its own permission rules
and sandbox that a contract could be mapped onto. Read from the installed CLI's bundle (2026.03.30-a5d3e17,
`~/.local/share/cursor-agent/versions/`, without running it): `--sandbox` (a `workspace_readwrite` policy) with
`--network`, `--readonly-paths`, `--allow-paths` and `--blocked-patterns`; permission tokens `Shell(..)`,
`Read(..)`, `Write(..)`, `WebFetch(<domain>)` and `Mcp(<server>:<tool>)` in `permissions.allow` and
`permissions.deny` of `~/.cursor/cli-config.json` or `<workspace>/.cursor/cli.json`; `CURSOR_CONFIG_DIR`; and
`-f, --force`, "Force allow commands unless explicitly denied".

## Why it matters

Cursor as a provider for plan tasks, under the same contracts as every other provider.

## Where

- `crates/roko-agent/src/provider/cursor_cli.rs`: `CursorCliAdapter` (its `contract_enforcement`).
- `crates/roko-agent/src/cursor_cli_agent.rs`: the spawn (`--force --approve-mcps ... acp`).

## Current state

Not known: whether `agent acp` reads the permission rules and the sandbox flags, whether a deny rule holds under
`--force`, whether the sandbox confines Cursor's own web tools or only its shell, and where a config with a deny
list could live: a `.cursor/cli.json` in the attempt's worktree would be part of the task's diff, and
`CURSOR_CONFIG_DIR` also moves the login.

## Plan

1. Record one Cursor ACP session per question (a local login, a one-line prompt; gap-e44df9's plan records one
   for the permission requests).
2. Map the contract: deny tokens for forbidden tools, an allowlist as allow tokens with approval mode
   `allowlist` (no `--force`), the sandbox without `--network` for a role kept off the network, and
   `--approve-mcps` off under a contract.
3. Declare what the adapter then holds, with a test of the argv and the config it writes.

## Done when

`cursor_cli_holds_a_contract_to_its_permissions` passes (the `[[verify]]`).

## Notes

gap-e44df9 is the CLI's command guard (answering `session/request_permission` instead of `--force`), which this
item's mapping would build on.

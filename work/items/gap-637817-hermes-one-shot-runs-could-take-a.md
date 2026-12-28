+++
id = "gap-637817"
kind = "gap"
title = "Hermes one-shot runs could take a contract as --toolsets instead of being refused every contract that restricts anything"
status = "open"
triage = "unverified"
severity = "p3"
size = "M"
subsystem = ["roko-agent/provider"]
created = 2026-12-28
updated = 2026-12-28
source = "refactor round 3 adapter-contracts worker, 2026-12-28"
discovered_from = "work:bug-1c8d6f"
anchors = ["crates/roko-agent/src/provider/hermes.rs::HermesProviderAdapter", "crates/roko-agent/src/hermes/oneshot_agent.rs::build_argv"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn hermes_oneshot_holds_a_contract_to_its_toolsets' crates/roko-agent/src && cargo test -p roko-agent --lib hermes_oneshot_holds_a_contract_to_its_toolsets"
+++

## Problem

A Hermes run is refused every contract that restricts anything (`provider/contract_support.rs`; Hermes declares
`ContractEnforcement::NONE` on every transport), so Hermes takes no Graph task: every bundled role's contract
restricts something. The one-shot CLI could be held to part of a contract: `hermes chat` takes `-t/--toolsets`,
"comma-separated toolsets to enable" (`hermes_cli/_parser.py` in the hermes-agent source at
`tmp/nous-research/cloned-repos/hermes-agent`), and with toolsets named, the tool selection is their tools alone
(`model_tools._select_tool_names`).

## Why it matters

Hermes as a provider for plan tasks, under the same contracts as every other provider.

## Where

- `crates/roko-agent/src/provider/hermes.rs`: `HermesProviderAdapter::contract_enforcement` (the default, none)
  and the one-shot branch of `create_agent`.
- `crates/roko-agent/src/hermes/oneshot_agent.rs::build_argv`: where `--toolsets` would go.

## Current state

The toolsets are coarse (`toolsets.py`): `file` is read_file, write_file, patch and search_files together;
`terminal` is terminal and process_manage; `web` is web_search and web_extract; `todo` is todo_list. Not known for
the Hermes roko ships with (the source snapshot is not it, and `~/.hermes` is Will's live install): whether a
call of a tool outside the selection is refused (in the snapshot `handle_function_call` does not check the
selection itself; the agent loop's `valid_tool_names` may), whether MCP and plugin toolsets stay out under
`--ignore-user-config`, and what the background review agent (`agent/background_review.py`) runs with.

## Plan

1. Check the three unknowns against a scratch Hermes install (not `~/.hermes`).
2. Map a contract onto the toolsets whose every tool it permits: `file` only for a role that may read and write,
   `terminal` for one that may run `bash`, `web` only when `role_network` is true, `todo` always. Never pass an
   empty list: `-t ""` selects the default toolsets.
3. Declare what the one-shot transport then holds (`contract_enforcement`), with a test that the argv carries the
   toolsets of an implementer's, a researcher's and the restricted fallback's contract.

## Done when

`hermes_oneshot_holds_a_contract_to_its_toolsets` passes (the `[[verify]]`).

## Notes

The HTTP gateway and ACP sessions take their toolsets from Hermes' own configuration
(`acp_adapter/session.py`), so they stay refused.

+++
id = "find-2c27b2"
kind = "finding"
title = "resolve_mcp_config_with_autodiscovery (.roko/mcp-auto.json) has no production caller, and revived as is it would write the GitHub token's value into the file"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/mcp"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "0c160fff5"
source = "find-7fc5db split (refactor round 2, R2-9 sec, 2026-12-16)"
discovered_from = "find-7fc5db"
anchors = ["crates/roko-cli/src/commands/mcp.rs::resolve_mcp_config_with_autodiscovery"]
links = { depends_on = [], blocks = [], related = ["find-7fc5db"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'resolve_mcp_config_with_autodiscovery' crates/roko-cli/src"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T20:19:00Z"
commit = "0c160fff5"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:39Z"
forced = false
evidence = "0c160fff5: deleted resolve_mcp_config_with_autodiscovery, its main.rs re-export and the helpers only it used (augment_mcp_config_with_github, add_github_mcp_server, binary discovery) with their six main_tests; the verify passes; clippy -p roko-cli clean"
+++

## Problem

`resolve_mcp_config_with_autodiscovery` (`crates/roko-cli/src/commands/mcp.rs`, re-exported from `main.rs`) generates
`.roko/mcp-auto.json`; only `main_tests.rs` calls it. The file it writes would hold the token's value rather than a
reference to the variable.

## Why it matters

Dead code that, revived, would put a credential on disk where agents read (find-7fc5db point 6).

## Where

`crates/roko-cli/src/commands/mcp.rs`, the re-export in `crates/roko-cli/src/main.rs`, its test in
`crates/roko-cli/src/main_tests.rs`.

## Current state

Split out of find-7fc5db.

## Plan

Delete the function, its re-export and its test.

## Done when

The verify passes.

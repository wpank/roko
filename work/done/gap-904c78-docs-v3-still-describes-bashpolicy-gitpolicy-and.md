+++
id = "gap-904c78"
kind = "gap"
title = "docs/v3 still describes BashPolicy, GitPolicy and the Python Claude CLI guard, which one Rust shell policy replaced"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["docs"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "5027e4534"
source = "work/refactor-shell (RF1) while closing gap-90a7b3"
anchors = ["docs/v3/12-SAFETY.md", "docs/v3/depth/05-agent/safety-layer.md", "crates/roko-std/src/tool/builtin/sandbox/shell.rs"]
links = { depends_on = [], blocks = [], related = ["gap-90a7b3"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'BashPolicy|GitPolicy|claude_cli_guard' docs/v3"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T12:55:23Z"
commit = "5027e4534"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:25:57Z"
forced = false
evidence = "5027e4534: 12-SAFETY.md has a section 17.3 on the one shell-command policy (check_shell_command in roko-std, its rule families, the paths that apply it including roko hook pre-tool-use, shell_policy_cases.txt); 17.2 and 19.1 follow the real check order; the BashPolicy/GitPolicy struct listings and policy lists in 05-AGENT.md and eight depth pages are rewritten. The verify (no BashPolicy, GitPolicy or claude_cli_guard in docs/v3), check_markdown_links.py and the Docs Lint steps pass. Remaining deleted-module mentions filed as gap-31d286"
+++

## Problem

docs/v3, the canonical docs tree since Will's 2026-12-10 decision, still describes the shell-command safety as two
`SafetyLayer` policies, `BashPolicy` (`safety/bash.rs`, a substring denylist with allowlist prefixes and a length cap)
and `GitPolicy` (`safety/git.rs`, protected-branch rules), next to a Python PreToolUse guard for the Claude CLI.
gap-90a7b3 replaced all three with one Rust policy: roko-std's `check_shell_command`
(`crates/roko-std/src/tool/builtin/sandbox/shell.rs`), which every path applies (the `SafetyLayer`, roko-std's
`bash` tool, ACP's `bash` tool, the Codex broker, and the Claude CLI hook, now `roko hook pre-tool-use`).

## Why it matters

Readers of docs/v3 look for structs and files that no longer exist (`BashPolicy`, `GitPolicy`,
`SafetyLayer::bash_policy`, `safety/bash.rs`, `safety/git.rs`, `claude_cli_guard.py`), and the pages describe knobs
(allowlist prefixes, per-branch force-push exemptions) that the one policy does not have.

## Where

`grep -rln 'BashPolicy\|GitPolicy\|claude_cli_guard' docs/v3` lists 11 pages, among them `docs/v3/12-SAFETY.md`
(the layer diagram at lines ~64-86, the pre-dispatch sequence at ~1560-1591), `docs/v3/05-AGENT.md` (~950),
`docs/v3/depth/05-agent/safety-layer.md`, `18-safety-policies.md`, `17-dispatcher-architecture.md`,
`dispatcher-architecture.md` and `tool-loop-protocol.md`.

## Current state

Open. docs/ARCHITECTURE.md section 3.1 already describes the one policy (gap-90a7b3); docs/v3 does not.

## Plan

Rewrite the shell-command parts of those pages from `crates/roko-std/src/tool/builtin/sandbox/shell.rs`'s module doc
and docs/ARCHITECTURE.md section 3.1: one policy, its rule families, every path that applies it, the table
`crates/roko-agent/src/safety/shell_policy_cases.txt`, and the Claude CLI hook as `roko hook pre-tool-use`. Delete the
`BashPolicy` and `GitPolicy` struct listings rather than updating them.

## Done when

The verify passes: no page of docs/v3 names `BashPolicy`, `GitPolicy` or `claude_cli_guard`.

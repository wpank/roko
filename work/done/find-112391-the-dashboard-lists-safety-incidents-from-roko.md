+++
id = "find-112391"
kind = "finding"
title = "The dashboard lists safety incidents from .roko/immune/ and roko daemon flushes .roko/learn/heartbeat.json and heartbeat.jsonl, but nothing writes any of them"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/tui"]
created = 2026-12-17
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "c41bcbbd9"
source = "refactor round 2, R2-18 paths, 2026-12-17"
discovered_from = "find-77b85c"
anchors = ["crates/roko-cli/src/tui/state/learning.rs", "crates/roko-cli/src/daemon.rs::flush_daemon_artifacts", "crates/roko-core/src/layout.rs::immune_incidents_dir"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'heartbeat.json' crates/roko-cli/src/daemon.rs && (! grep -rq 'immune_incidents_dir' crates/roko-cli/src || grep -rq 'immune_incidents_dir' crates/roko-agent/src crates/roko-gate/src crates/roko-graph/src)"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T16:37:18Z"
commit = "c41bcbbd9"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-17T15:42:57Z"
forced = false
evidence = "c41bcbbd9: the dashboard Safety sub-tab lists the immune controls in force through roko_agent::list_agent_controls and list_tool_controls (the ledgers the provider and tool-result boundaries write under .roko/immune/), reading a ledger only when it exists and changed, so it never creates .roko/immune/ or a lock file; the old per-line JSON reader of every file there and RokoLayout::immune_incidents_dir are deleted. roko daemon no longer flushes .roko/learn/heartbeat.json(l), which nothing writes. Checks: tui::state::safety tests (3, a seeded isolation is listed and drops off once released) and tui_tabs pass; the verify static part passes."
+++

## Problem

Two readers look at files nothing in roko writes:

- The dashboard's learning state lists safety incidents from `.roko/immune/` (every `*.json`/`*.jsonl` there,
  `RokoLayout::immune_incidents_dir`, read in `crates/roko-cli/src/tui/state/learning.rs`), but no code writes that
  directory: the immune controls roko keeps elsewhere never land there, so the panel is always empty.
- `roko daemon`'s shutdown flushes `.roko/learn/heartbeat.json` and `.roko/learn/heartbeat.jsonl`
  (`flush_daemon_artifacts`, `crates/roko-cli/src/daemon.rs`), which nothing writes in any build.

Seen while moving these paths onto RokoLayout accessors (find-77b85c), which kept them as they were.

## Why it matters

"Built but never connected": a panel that can only be empty reads as "no incidents", and dead flushes hide
which files the daemon really owns.

## Where

- `crates/roko-cli/src/tui/state/learning.rs`: `sync_connected_learning_files`, the `.roko/immune/` block.
- `crates/roko-cli/src/daemon.rs`: `flush_daemon_artifacts`.
- `crates/roko-core/src/layout.rs`: `immune_incidents_dir`.

## Plan

Decide per reader: feed the incidents panel from the immune controls or safety records roko does keep (see `roko
safety controls`), or delete the panel and `immune_incidents_dir`; delete the two heartbeat flushes.

## Done when

No dashboard panel reads `.roko/immune/` unless something writes it, and the daemon flushes only files it writes
(the verify).

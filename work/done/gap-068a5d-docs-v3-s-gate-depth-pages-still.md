+++
id = "gap-068a5d"
kind = "gap"
title = "docs/v3's gate depth pages still describe the gate modules find-c9245c deleted: CodeExecutionGate, FormatCheckGate, SecurityScanGate, the composition wrappers, GateGenerator, the ratchet and forensic replay"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "0a31fc289"
source = "refactor round 2 (R2-N1 docs) while closing bug-dcdcf5"
discovered_from = "bug-dcdcf5"
anchors = ["docs/v3/depth/07-gates/gate-pipeline.md", "docs/v3/depth/07-gates/gate-trait.md", "docs/v3/depth/07-gates/ratcheting.md", "docs/v3/depth/35-architecture/data-flow-diagrams.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["find-c9245c", "bug-dcdcf5"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! git grep -q -E -e 'CodeExecutionGate|FormatCheckGate|SecurityScanGate|ParallelGate|VotingGate|FallbackGate|GateGenerator|GeneratedCheck|FormatGate|SchemaGate|build_gate_failure_plan_revision' -- docs/v3 && python3 tools/docs_integrity/check_markdown_links.py"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T15:39:49Z"
commit = "0a31fc289"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:16:16Z"
forced = false
evidence = "docs/v3 gate pages describe roko-gate as it is (0a31fc289): composition modes on ComposedGatePipeline instead of wrapper gates, gate lists without the deleted gates, the retry feedback (classify_step_failure in verification.rs) instead of build_gate_failure_plan_revision, rung 4 with no test generator; ratcheting.md and forensic-ai-causal-replay.md are deleted with their sidebar entries (07-GATES.md sections 7 and 14 keep the designs, marked not implemented), and 07-GATES.md links the depth pages that exist. The verify git grep finds nothing; check_markdown_links.py and the Docs Lint steps pass."
+++

## Problem

find-c9245c (`fd1f1d023`, merged in `e8c1c0339`, 2026-12-10) deleted the roko-gate modules nothing called:
`code_exec.rs` (`CodeExecutionGate`), `format_check_gate.rs` (`FormatCheckGate`), `security_scan_gate.rs`
(`SecurityScanGate`), `composition.rs` (the `ParallelGate`, `VotingGate` and `FallbackGate` wrappers),
`generated.rs` (`GateGenerator`, `GeneratedCheck`), `ratchet.rs` (`GateRatchet`), `forensic.rs`
(`ForensicReplayBuilder`, `CausalChain`), `eval_generator.rs` and `env_builder.rs`. The same round deleted the replan
controller (`build_gate_failure_plan_revision`). docs/v3's gate depth pages still describe them as live, in about 33
lines over 11 pages: `depth/07-gates/` `gate-pipeline.md`, `gate-trait.md`, `ratcheting.md`,
`forensic-ai-causal-replay.md`, `autonomous-eval-generation.md` and `artifact-store.md`;
`depth/35-architecture/data-flow-diagrams.md` and `crate-dependency-graph.md`;
`depth/00-architecture/comprehensive-test-strategy.md`; `depth/05-agent/harness-engineering.md` and
`tool-loop-protocol.md`. Nonexistent `FormatGate` and `SchemaGate` structs are named too (the schema check is the
`schema_gate` module).

## Why it matters

Readers of the canonical docs look for gates, wrappers and a ratchet that do not exist. bug-dcdcf5 fixed the gate
counts and `07-GATES.md`'s gate list (sections 2, 7 and 14 and its diagrams), not the depth pages.

## Where

The pages above. The code facts are in roko-gate's README and crate doc (`crates/roko-gate/src/lib.rs`, "Which gates
run where"); `GateComposition` (`gate_pipeline.rs`) holds the composition modes that replaced the wrappers.

## Current state

`07-GATES.md` and `depth/07-gates/gate-implementations.md` (renamed from `gate-implementations-19.md`) match the code
since bug-dcdcf5 (refactor round 2, worker R2-N1); sections 7 (ratchet) and 14 (forensic replay) of `07-GATES.md` are
marked as design roko does not implement.

## Plan

1. Rewrite each mention from the crate doc: a composition mode instead of a wrapper type, the deleted gates out of
   every gate list, and the ratchet and forensic replay as design roko does not implement (as `07-GATES.md` does).
2. Where a whole page describes a deleted mechanism (`ratcheting.md`, `forensic-ai-causal-replay.md`,
   `autonomous-eval-generation.md`), say so at its top, or delete it and its sidebar entry.

## Done when

The verify passes, and the link check and Docs Lint still pass.

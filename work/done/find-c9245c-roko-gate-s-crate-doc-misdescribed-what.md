+++
id = "find-c9245c"
kind = "finding"
title = "roko-gate's crate doc misdescribed what verifies a plan task, and nine gate modules had no caller (about 4,150 lines)"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "M"
subsystem = ["roko-gate"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "fd1f1d023"
source = "audit engine ENG-04 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD4 (engine)"
anchors = ["crates/roko-gate/src/lib.rs", "crates/roko-gate/README.md"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqwE 'CodeExecutionGate|GateGenerator|ParallelGate|VotingGate|FallbackGate|EvalGenerator|ForensicReplayBuilder|GateRatchet|GateEnvBuilder|SecurityScanGate' crates/roko-gate/src && ! test -e crates/roko-gate/src/format_check_gate.rs && grep -q 'Which gates run where' crates/roko-gate/src/lib.rs && cargo build -p roko-gate"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:30:14Z"
commit = "fd1f1d023"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "fd1f1d023 on work/refactor-engine. roko-gate lib.rs crate doc and README map the four gate callers (Graph verify-step path, ProductionGateService ladder, roko-acp ladder, serve GateService) and the test-only ones; code_exec, generated, composition, eval_generator, forensic, ratchet and env_builder are deleted and the undeclared format_check_gate.rs and security_scan_gate.rs removed (rg -w over crates, apps, benchmarks found no caller). process_reward stays (PromiseTracker uses it). roko-gate lib 628 passed plus integration and doc tests; clippy -p roko-gate clean."
+++

## Problem

roko-gate's crate doc described a "two-tier system" (the 7-rung pipeline plus standalone gates and composition
wrappers) as if it were what verifies a plan task. A default Graph plan task goes through its authored verify
steps and the workspace `[[gates.rungs]]` as `ShellGate`s instead (roko-cli `graph_task_dispatch/verification.rs`);
the 7-rung ladder runs only through `ProductionGateService`, which only `roko plan run --rich-topology` and
`roko audit` re-runs reach (decision 7102). Workers and docs believed a plan task climbs 7 rungs.

Nine modules had no caller anywhere outside their own file and the crate root's re-export:
`code_exec` (`CodeExecutionGate`), `generated` (`GateGenerator`), `composition` (`ParallelGate`, `VotingGate`,
`FallbackGate`), `eval_generator` (`EvalGenerator`; `roko-core/src/config/gates.rs` already records that plan run
stopped using it), `forensic` (`ForensicReplayBuilder`), `ratchet` (`GateRatchet`) and `env_builder` (`GateEnv`,
`GateEnvBuilder`, `build_for_rung`); `format_check_gate.rs` and `security_scan_gate.rs` were not even declared as
modules, so they never compiled. About 4,150 lines.

## Why it matters

Readers looking for what checks a task find the wrong map; dead gates cost reading and build time. Engine audit
ENG-04 (`tmp/refactor-2026-12-09/audit/engine.md`).

## Where

- `crates/roko-gate/src/lib.rs` (crate doc, module list, re-exports), `crates/roko-gate/README.md`,
  `crates/roko-gate/src/rung_selector.rs` (`Rung` doc).

## Current state

Done on work/refactor-engine: the crate doc and README map the four gate callers (the Graph verify-step path,
`ProductionGateService`, roko-acp's own compile/test/clippy ladder and serve's `GateService`) and what each uses;
the nine modules are deleted. The audit also listed `process_reward`: it is live (roko-cli's `PromiseTracker` in
`graph_task_dispatch/verification.rs` ends a try whose steps keep failing), so it stays.

## Plan

1. Rewrite the crate doc and README around the map, default path first.
2. Delete the modules with no caller, after `rg -w` over `crates`, `apps` and `benchmarks` for each public name.

## Done when

The verify passes: none of the deleted names is defined in roko-gate, and roko-gate's tests pass.

## Notes

Left for Will (audit ENG-04 part 3): keep `--rich-topology` and make it the documented path for the 7 rungs, or
retire it, and with it the canonical pipeline in `ProductionGateService` (decision 7102 keeps audit re-runs on it).
roko-serve's `ServiceBundle.gate_runner` (a `GateService`) is built but nothing reads it (filed separately).

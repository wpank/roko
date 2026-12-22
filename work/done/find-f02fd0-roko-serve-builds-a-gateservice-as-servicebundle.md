+++
id = "find-f02fd0"
kind = "finding"
title = "roko-serve builds a GateService as ServiceBundle.gate_runner that nothing reads, so roko-gate's GateService and roko-core's GateRunner run nowhere"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-gate"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "8064a9d10"
source = "agent:refactor-2026-12-09 RD4 (engine), while mapping gates for ENG-04"
discovered_from = "find-c9245c"
anchors = ["crates/roko-serve/src/service_factory.rs::ServiceBundle", "crates/roko-gate/src/gate_service.rs::GateService", "crates/roko-core/src/foundation.rs::GateRunner"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["gap-8dae52"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test \"$(grep -rn 'gate_runner' crates --include='*.rs' | grep -v 'crates/roko-serve/src/service_factory.rs' | wc -l)\" -gt 0 || ! grep -qw 'gate_runner' crates/roko-serve/src/service_factory.rs"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:04:40Z"
commit = "8064a9d10"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:25:46Z"
forced = false
evidence = "8064a9d10 on work/r2-engine: ServiceBundle.gate_runner and its construction are deleted, with roko-gate's gate_service.rs (GateService and its FormatCheckGate) and roko-core's GateRunner trait and its re-exports in roko-core and roko-runtime; gate_truth keeps its ShellGate test; the layer check's no-op-gate rule, which read gate_service.rs by path, scans all of roko-gate/src (no finding). The verify passes (gate_runner is gone from service_factory.rs); rcargo test -p roko-gate, -p roko-core, -p roko-layer-check and roko-serve's service_factory tests pass; clippy -D warnings clean."
+++

## Problem

roko-serve's `ServiceFactory::build` (and its twin `build_with_runtime_services`) builds a roko-gate `GateService`
and stores it as `ServiceBundle.gate_runner: Arc<dyn GateRunner>`. Nothing reads that field:
`rg -n 'gate_runner' crates` finds only its declaration and the two constructions in `service_factory.rs`, and
roko-core's `GateRunner` trait (`foundation.rs`) has no other implementor or caller. So `GateService`
(`crates/roko-gate/src/gate_service.rs`, 751 lines, with its own private `FormatCheckGate`) runs nowhere.

## Why it matters

It looks like serve's gate path; readers and the roko-gate crate doc have to say "nothing calls it yet". It is part
of the ceremonial service bundles of engine audit ENG-08 (RuntimeServices), which awaits Will's decision.

## Where

- `crates/roko-serve/src/service_factory.rs::ServiceBundle` (`gate_runner`), `ServiceFactory::build`
- `crates/roko-gate/src/gate_service.rs::GateService`
- `crates/roko-core/src/foundation.rs::GateRunner`

## Current state

Found while mapping which gates run where for ENG-04 (work/refactor-engine, find-c9245c).

## Plan

Decide with ENG-08 / gap-8dae52: either a serve surface runs its gates through this runner (then wire it), or delete
`ServiceBundle.gate_runner`, `GateService` and the `GateRunner` trait with their tests.

## Done when

The verify passes: `gate_runner` is either read by a serve path or gone.

## Notes

Do not touch roko-execution's RuntimeServices here: that is ENG-08, held for Will's decision.

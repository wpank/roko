# roko-gate

Verification gates for Roko: the checks, the failure analysis and the deep-audit machinery a run uses to decide
whether an attempt's work is done. A gate is a `Verify` impl: it reads a `GatePayload` from its input signal, runs a
real tool against `payload.working_dir` (a compiler, a test runner, a linter, a shell command) and returns a
`Verdict`.

## Which gates run where

Four callers run gates, and they use different parts of this crate.

### 1. A Graph plan task (the default path)

roko-cli's `GraphTaskDispatcher::run_verify_steps` (`crates/roko-cli/src/graph_task_dispatch/verification.rs`)
checks every attempt of every plan task, `roko run` one-task plans included. It does not run the rung ladder below.

| What | From this crate |
| --- | --- |
| The task's authored `[[verify]]` steps, then the workspace `[[gates.rungs]]` commands its work-domain pack selects, each as `bash -c <command>` under the compile lock | `ShellGate` |
| Pack rungs of other kinds, once those pass: `schema`, `judge`, `citations` | `schema_gate`, `evidence_judge` + `AgentJudgeOracle`, `check_citations` |
| A `bench` verify step's output; an advisory judge step | `BenchmarkRegressionGate::judge_output`; `llm_judge_gate` |
| Retry feedback and the verdict record | `classify_step_failure`, `compile_errors`, `parse_test_counts`, `analyze_diff`, `attempt_diff` (gaming screens), `spec_quality`, `error_patterns`, `process_reward` (ends a try whose steps keep failing), `adaptive_threshold` |
| The deep-audit lottery over green attempts | `audit` |

### 2. `ProductionGateService`: the 7-rung ladder

| Rung | Index | Gates |
| --- | --- | --- |
| `Compile` | 0 | `CompileGate` |
| `Lint` | 1 | `ClippyGate` |
| `Test` | 2 | `TestGate` |
| `Symbol` | 3 | `SymbolGate` |
| `GeneratedTest` | 4 | `GeneratedTestGate` + `VerifyChainGate` |
| `PropertyTest` | 5 | `PropertyTestGate` + `FactCheckGate` |
| `Integration` | 6 | `LlmJudgeGate` + `IntegrationGate` |

`rung_dispatch::run_canonical_rung` runs a rung over `GatePipelineBuilder`; `rung_selector` picks the rungs by
`PlanComplexity`. Only two callers reach the ladder: `roko plan run --rich-topology` (off by default; the rich
topology's `plan.gate` nodes are roko-graph's `PlanGateCell`, served by roko-cli's `RunnerProductionGateAdapter`)
and `roko audit` re-runs (decision 7102). A default run never touches rungs 3 to 6 or their gates.

### 3. Other runners

- roko-acp runs `CompileGate`, then `TestGate`, then `ClippyGate` itself after an editor session's turn
  (`crates/roko-acp/src/runner.rs`).
- roko-serve's `ServiceFactory` builds a `GateService` as its bundle's `GateRunner`; nothing calls that runner yet.
- roko-serve's bench route runs a `ShellGate`.

### 4. Kept only for tests

- roko-cli's `run_gate_once` (`crates/roko-cli/src/runner/gate_dispatch.rs`), the deleted Runner-v2 loop's rung
  executor, pins behaviour `ProductionGateService` does not have yet (gap-c42c8e).
- `graph_cell::GatePipelineCell` wraps `ProductionGateRunner` as a Graph cell; production uses roko-graph's
  `PlanGateCell` instead.

Parked behind cargo features: `spc` (CUSUM, EWMA chart, BOCPD, PELT, Hotelling's T-squared) and `chaos`.

## Example

```rust
use roko_gate::{CompileGate, GatePayload, BuildSystem};
use roko_core::{Body, Context, Kind, Signal, Verify};

let payload = GatePayload::in_dir("/path/to/my-crate").with_label("my-gate");
let input = Signal::builder(Kind::Task)
    .body(Body::from_json(&payload)?)
    .build();

let gate = CompileGate::new(BuildSystem::Cargo).with_timeout_ms(300_000);
let verdict = gate.verify(&input, &Context::now()).await;
if verdict.passed { /* ok */ }
```

`CompileGate`, `ClippyGate` and `TestGate` take a `BuildSystem` (`Cargo`, `Npm`, `Go`, `Python`, `Forge`, `Make`)
and pick the matching command. Every gate has `.with_timeout_ms(...)`; a gate that runs past it returns a failing
verdict with a timeout reason.

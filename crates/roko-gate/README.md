# roko-gate

Verification for roko: the gates that check an attempt's work, the analysis of their failures, and the deep-audit
machinery.

## What it is

A gate is a `Verify` implementation (the kernel trait in `crates/roko-core/src/traits.rs`). It reads a `GatePayload`
from its input signal, runs a real tool against `payload.working_dir` (a shell command, a compiler, a test runner, a
linter) and returns a `Verdict`. The crate sits in layer 3 and depends on roko-core, roko-agent (the judge runs an
agent, and check processes join its PID registry so an interrupt reaches them) and roko-learn (the self-model's spec
records, and the CUSUM and EWMA chart that `spc` re-exports). Its dependents are roko-cli, roko-serve and roko-acp,
plus roko-runtime and roko-tests as dev-dependencies.

Different callers use different parts of the crate:

1. **A Graph plan task**, the default path. roko-cli checks every try of every plan task, `roko run` one-task plans
   included, in `crates/roko-cli/src/graph_task_dispatch/verification.rs`. Each authored verify step and each
   workspace `[[gates.rungs]]` command runs as a `ShellGate`. Pack rungs of other kinds (`schema`, `judge`,
   `citations`) run once those pass, and this crate's failure analysis feeds the retry feedback and the verdict
   record.
2. **`ProductionGateService`, the rung ladder**: compile, lint, test, symbol, generated tests, property tests and
   integration. Only `roko plan run --rich-topology` (off by default) and the deep audit's re-runs reach it. A
   default run never does.
3. **Other runners.** roko-acp's workflow check phase (`check_phase_checks`, `crates/roko-acp/src/runner.rs`) runs
   the workspace's required `[[gates.rungs]]` as `ShellGate`s, or `CompileGate`, `TestGate` and `ClippyGate` in a
   Cargo workspace that declares none; a check that runs cargo waits for the compile lock (`src/compile_lock.rs`).
4. **Kept for tests only.** roko-cli's `run_gate_once` (`crates/roko-cli/src/runner/gate_dispatch.rs`).

The crate doc in `src/lib.rs` has the full map, rung by rung.

## Main types and functions

- `GatePayload`, `BuildSystem` (`src/payload.rs`): what a gate reads from its input signal, and the build systems the
  compile-style gates know (`Cargo`, `Npm`, `Go`, `Python`, `Forge`, `Make`).
- `ShellGate` (`src/shell.rs`): runs one command and passes on exit 0. A verify step's command runs under
  `bash -o pipefail -c`, with readers that stop early drained (`drain_early_readers`, `src/verify_shell.rs`).
- `CompileGate`, `TestGate`, `ClippyGate` (`src/compile.rs`, `src/test_gate.rs`, `src/clippy_gate.rs`): pick the
  command for a `BuildSystem`. Every gate takes `.with_timeout_ms(...)`.
- `gate_env` (`src/gate_env.rs`): the environment every gate command runs with, built by
  `roko_core::child_env::apply_check_env`.
- `compile_lock` (`src/compile_lock.rs`): the per-repository compile lock a check that runs cargo takes before its
  timeout starts (`acquire_compile_ownership`): this process's permits (`[gates] compile_concurrency`), then a build
  slot in `<git common dir>/roko-build-slots/` shared with the other roko processes. A plan's verify steps
  (roko-cli) and an editor session's check phase (roko-acp) both take it.
- Rungs of other kinds: `schema_gate`, `evidence_judge` with `AgentJudgeOracle` (`src/agent_judge.rs`),
  `check_citations` (`src/citation_gate.rs`), `BenchmarkRegressionGate` (`src/benchmark_gate.rs`) and
  `llm_judge_gate`.
- Failure analysis: `classify_step_failure` (`src/compile_errors.rs`), `analyze_diff` (`src/diff_gate.rs`),
  `attempt_diff` (the screens for weakened tests and edited checks), `spec_quality`, `error_patterns`,
  `process_reward` and `adaptive_threshold`.
- Reading tool output, once for every caller (`src/tool_output.rs`, find-03b24a): libtest's summaries and failed
  tests (`libtest`, which is `roko_core::libtest` re-exported, so the crates below roko-gate read libtest the same
  way), any runner's test counts (`test_counts`, `parse_test_counts` at the crate root), unittest's
  and pytest's summaries (`python`), rustc's diagnostics from JSON or text (`rustc::diagnostics`), rustfmt's diff
  headers (`rustfmt`), where a tool reported an error (`locations`) and `relative_to` for paths printed through a
  symlink. roko-cli's verify steps, sibling blame and Rust checks, and roko-acp's gate classifier read through
  them.
- The ladder: `ProductionGateRunner` and `ProductionGateService` (`src/production_service.rs`),
  `run_canonical_rung` and `GatePipelineBuilder` (`src/rung_dispatch.rs`), `select_rungs` by `PlanComplexity`
  (`src/rung_selector.rs`) and `GatePipeline` (`src/gate_pipeline.rs`).
- `audit` (`src/audit/`): the random deep audits of green attempts. It holds the inclusion probability and keyed
  draw (`policy`), the estimators (`estimate`), the hash-chained ledger (`ledger`), hidden test suites (`hidden`),
  the canary scanner, window close, the strictness ladder (`feedback`) and incident records (`incident`).
- `output_in_own_group` (`src/cancel_safe_command.rs`): runs a check command in a process group of its own that dies
  with its future.

```rust
use roko_core::{Body, Context, Kind, Signal, Verify};
use roko_gate::{BuildSystem, CompileGate, GatePayload};

let payload = GatePayload::in_dir("/path/to/my-crate").with_label("my-gate");
let input = Signal::builder(Kind::Task).body(Body::from_json(&payload)?).build();
let gate = CompileGate::new(BuildSystem::Cargo).with_timeout_ms(300_000);
let verdict = gate.verify(&input, &Context::now()).await;
```

## Invariants and files

- A gate command never inherits roko's environment, which holds the provider keys roko loaded. It gets the check
  environment: allowlisted variables, no `gh` login, no `CARGO_TARGET_DIR` outside its own checkout and no
  coverage wrapper. A check whose environment cannot be set up does not run.
- A gate that cannot do its job never reports a pass. A gate that times out returns a failing verdict with a timeout
  reason. A ladder gate that lacks the inputs it needs returns a skip labelled `stub/not wired` (not passed), or a
  failure when its oracle is required. The layer checker (`crates/roko-layer-check/`) fails on a `passed: true` next to
  stub or no-op wording anywhere in `src/`.
- Files:
  - The audit ledger: a SHA-256 hash chain in the audit vault
    (`<vault>/<workspace_id>/ledger/audit-YYYYMMDD.jsonl`; the vault is `$ROKO_AUDIT_HOME`, else `~/.roko/audit`,
    outside every workdir) and its redacted mirror `.roko/audit/audits.jsonl`. roko-cli's audit lottery and audit
    worker (`crates/roko-cli/src/audit/`) append to it, and `roko audit` reads it.
  - `.roko/bench/baselines/<name>.json`: the baselines `BenchmarkRegressionGate` compares against.
  - `.roko/learn/judge-calibration.jsonl`: the judge calibration log, at the path the caller passes (roko-cli's
    judge step passes this one).
  - `.roko/runs/<run_id>/spec.jsonl`: `spec_quality::refine` reads the self-model's refine requests from it.

## Cargo features

- `spc` (off by default; parked, decision 9201): the `spc` (CUSUM, EWMA chart, BOCPD), `pelt` and `hotelling`
  modules. Nothing reads their alerts (decision 9224).
- `chaos` (off by default): the fault-injection framework (`src/chaos.rs`) for evaluation tests. It also needs
  `ROKO_CHAOS_MODE=1` at runtime.

## Testing

```bash
cargo test -p roko-gate
cargo test -p roko-gate --features spc
cargo test -p roko-gate --features chaos
```

- `tests/compile_real_project.rs`: `CompileGate` against a real cargo crate in a tempdir, green, then broken.
- `tests/gate_truth.rs`: a failure keeps its stderr, and an unknown or stub gate returns a skip, never a pass.
- `tests/rungs.rs`: the rung pipeline and its gates.
- `tests/cell_execute.rs`: the main gates run as Graph cells.
- The audit estimators' tests read `benchmarks/viabilitybench/audit/fixtures/estimators.json`, the fixtures of the
  Python reference, so the two implementations agree.

## Why it looks like this

- **A task is checked by its own steps and the workspace rungs, not by the ladder.** `ProductionGateService` serves
  only the rich topology and the deep audits (decision 7102).
- **`run_gate_once` stays** until `ProductionGateService` has the capabilities its tests pin (gap-c42c8e).
- **Checks run without the person's credentials**, since they run code an agent wrote: no `gh` login (bug-3c4600),
  no shared cargo target dir that could pass code that does not compile (bug-be2a53), no coverage wrapper
  (bug-62b77a).
- **A pass the gaming screen flags settles unverified.** An impossible test was once passed through hidden
  call-count state and input special cases (find-2ba86d).
- **Verify steps drain early readers**, because `cmd | grep -q` under `pipefail` failed at random on a broken pipe
  (bug-11901c).
- **A failing check's output reaches the retry**, even when the check hides its test runner's output (bug-59ed90).
- **A cancel stops a check at once**, because each check runs in its own process group (bug-7b62ff).
- **The crate keeps only what a caller reaches.** The gate modules nothing called were deleted (`fd1f1d023`).

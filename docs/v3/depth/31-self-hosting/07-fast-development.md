# 31-07 -- FAST Development

> **Parent:** [31-SELF-HOSTING.md](../../31-SELF-HOSTING.md) section 1.3
> **Code:** `dev.sh` (`cmd_fast`), `crates/roko-cli/src/graph_execution/fast_lane.rs` (the run's bounds),
> `crates/roko-cli/src/plan_policy.rs` (the FAST plan policy)
> **See also:** [08-evidence-bundles.md](08-evidence-bundles.md) (the evidence every FAST run captures)

FAST is an opt-in lane for small, well-scoped changes to roko itself. `./dev.sh fast` runs an existing
`target/debug/roko` on one plan under a hard deadline: every agent call is bounded, the agent is told to patch and
hand off, the runner owns the one authored check per task, and the run leaves a private evidence bundle.

It shortens the feedback loop; it is not release proof. FAST evidence does not replace the pre-commit checks in
[CONTRIBUTING.md](../../../../CONTRIBUTING.md) (`cargo +nightly fmt --all`, workspace clippy, `cargo test
--workspace`), and FAST is not for safety, auth, persistence, migration, payment or other high-risk changes.

---

## 1. Run FAST

```bash
./dev.sh fast plans/<plan-directory>
./dev.sh fast --deadline 420 plans/my-plan -- --resume-plan
./dev.sh fast --bundle-root /path/to/private/runs plans/my-plan
./dev.sh fast --help                 # the options, the variables it sets, examples
```

FAST never builds. It runs `./target/debug/roko` (or the binary `ROKO_FAST_BIN` names) and refuses to start
without it, so build the binary that holds the change you want to exercise first. Wrapper and evidence options go
before `--`; options after `--` are appended to `roko plan run`.

| Wrapper option | Default | Meaning |
|---|---|---|
| `--deadline <seconds>` | 300 (or `ROKO_FAST_DEADLINE`) | The hard deadline of the whole command, settlement included; at least 10 |
| `--bundle-root <dir>` | `.roko/evidence` (or `ROKO_EVIDENCE_ROOT`) | Where the evidence bundle is written |
| `--label <name>` | `roko-fast` | The label in the bundle's run id |
| `--max-retries <n>` | 0 | Retries per task |
| `--max-tasks <n>` | 1 | Tasks run at once: more than one compiler owner turns a warm cache into lock contention |

The evidence collector's options pass through the wrapper: `--endpoint-base`, `--endpoint`,
`--no-default-endpoints`, `--cli-smoke`, `--text-snapshot`, `--png-hook`, `--screenshots`, `--min-free-gib`,
`--min-free-percent`, `--allow-low-disk`, the `--require-*` policies and the rest `./dev.sh fast --help` lists;
[08-evidence-bundles.md](08-evidence-bundles.md) explains them. Any other option before `--` is refused.

The wrapper refuses `--tui` after `--` (a FAST run is headless), and `--log-file`,
`--screenshots`, `--max-retries` and `--max-tasks` (it sets those itself). It adds no `--fresh`, `--force` or
permission bypass. What it runs is:

```
<roko> plan run <plan-dir> --max-retries <n> --log-file {bundle}/events.jsonl --max-tasks <n> [options after --]
```

under `./dev.sh run-evidence --require-events --admit-resources --deadline <deadline>`.

FAST cannot run in a workspace a live `roko serve` owns: `roko plan run` hands its run to that serve, which refuses
`--log-file`, `--max-retries` and `--max-tasks`. Stop the serve first, or use a workspace it does not own.

---

## 2. What the wrapper sets

| Variable | Value | Read by |
|---|---|---|
| `ROKO_FAST_MODE` | `1` | The run: it switches on everything in section 3 |
| `ROKO_FAST_PLAN_DEADLINE_SECS` | The deadline minus the settlement headroom | The run's deadline |
| `ROKO_GATE_MODE` | `focused` | The config loader, as `[gates] mode` (section 4) |
| `ROKO_COMPILE_CONCURRENCY` | `1` | The config loader, as `[gates] compile_concurrency` (section 4) |

The settlement headroom is 30 s, or a quarter of the deadline below 120 s. With the default 300 s the run gets
270 s, and the remaining 30 s let it stop, finalize its checkpoint and flush its records before the evidence
collector's own deadline, which sends SIGTERM to the whole process group and SIGKILL 3 s later.

`ROKO_FAST_MAX_AGENT_TURNS` (default 6) is not set by the wrapper; export it to change the turn cap.

---

## 3. What FAST changes in a run

With `ROKO_FAST_MODE` truthy (`1`, `true`, `yes` or `on`), a Graph plan run:

- **Checks the plan's shape before any agent starts.** The FAST plan policy (`PlanExecutionPolicy::fast`) needs
  exactly one authored `[[task.verify]]` step per task (`PLAN_VERIFY_OWNER`) and no two tasks with the same verify
  command, and allows at most 4 tasks, 8 files and 3 `read_files` per task, line ranges of 240 lines and 24 KiB of
  declared context. A plan that breaks it is refused before any agent starts, naming each rule it breaks.
  `roko plan validate` applies the same policy when `ROKO_FAST_MODE` is set in its own environment, and
  `roko plan generate` under FAST writes plans that fit: at most 4 tasks, one verify step each (further checks
  joined into its command with `&&`).
- **Stops at its deadline.** The run gets `ROKO_FAST_PLAN_DEADLINE_SECS` seconds (300 when unset or invalid). At
  the deadline it cancels its graph, finalizes the checkpoint as `interrupted` and exits 143, with `deadline` as the
  stop in its summary and in the `--log-file`. While this deadline is armed, `[timeouts] plan_total_secs` is not.
- **Bounds each agent call.** A try's agent call gets at most `ROKO_FAST_MAX_AGENT_TURNS` turns (6 when unset) and
  90 s; FAST lowers a configured limit and never raises it. The task's stall watchdog is unchanged, and verify steps
  keep their authored timeouts. Codex treats a turn cap as advisory, so for Codex the 90 s is the bound.
- **Tells the agent to patch and hand off.** A `## FAST implementation mode` section is appended to the system
  prompt: make the smallest correct patch, do not run cargo, tests, clippy, npm, builds or servers, and end with a
  summary of what to verify. It is an instruction; nothing enforces it.
- **Keeps the prompt small.** The prompt carries the task and its declared files, within the policy's limits: no
  workspace map, `tasks.toml`, workspace context or plan brief.
- **Builds verify commands in `dev-fast`.** A simple `cargo check`, `cargo clippy` or `cargo test` verify command
  (no quotes, `$`, pipes, `;`, `&` or redirections) gets `--profile dev-fast` when the workspace's `Cargo.toml`
  declares that profile, unless it names a profile already. roko's declares it (debug info off, built into
  `target/dev-fast/`, apart from `target/debug`). A composed command, such as two checks joined with `&&`, runs as
  written.
- **Leaves out the extras of a normal run:** no `cargo fix` or `cargo clippy --fix` after a failed verify; none of
  the task's Rust checks (`cargo fmt --check`, clippy with warnings denied, the doc tests); no send-back that has
  the agent continue when it hands back with its verify failing; no judging of a failed verify against the base
  commit; no probes of the model ladder's rungs.

What FAST does not change: the provider preflight runs as in any Graph run, and the workspace's required
`[[gates.rungs]]`, verify depth and audits are not conditioned on it.

---

## 4. Gate breadth and compile slots

`[gates] mode` takes `none`, `structural`, `focused` or `full` (the default); `ROKO_GATE_MODE` overrides it, and an
unknown value falls back to `full` with a warning. On a Graph run only `focused` has an effect: when impact analysis
(bounded by `[gates] impact_timeout_ms`) finds exactly one changed target, a simple authored `cargo test -p <pkg>`
step is narrowed to that target (`--test <name>`, or `--lib -- <module>::`). In any doubt the authored steps run as
written. `none` and `structural` are inert on a Graph run: the run warns once that they are, and
`roko config validate` reports it.

`[gates] compile_concurrency` (default 1; `ROKO_COMPILE_CONCURRENCY`) is how many of the runner's verify steps
that run `cargo` may compile at once per repository. A step waits for a slot before its timeout starts; the slots
are held in-process and as lock files under `<git common dir>/roko-build-slots/`, so concurrent runs in the same
repository share them. They serialize the runner's own cargo steps and an editor (ACP) session's cargo checks, not
cargo an agent runs.

---

## 5. Evidence

Every FAST run captures an evidence bundle ([08-evidence-bundles.md](08-evidence-bundles.md)). FAST requires the
run's event log to hold exactly one run start and one run terminal (`--require-events`), and checks free disk before
it launches anything (`--admit-resources`): below 5 GiB or 3 % free it refuses, unless `--allow-low-disk` (or
`ROKO_EVIDENCE_ALLOW_LOW_DISK=1`) overrides it, which the bundle records.

```bash
./dev.sh feedback --run-id <run-id>             # the run's DEBRIEF.md and validation
./dev.sh evidence-validate .roko/evidence/<run-id>  # strict checks; exits 1 for an invalid bundle
./dev.sh score --bundle-root .roko/evidence         # p50/p95 latency across captured runs
```

---

## 6. Caches and disk

`roko cache status` reports the workspace's build targets, run evidence and rotated log archives, and what
`.roko/`'s retention table has due, and changes nothing. `roko cache prune` prints the plan a prune would carry out,
the retention table's included, and deletes nothing without `--apply`:

| `roko cache prune` option | Default |
|---|---|
| `--apply` | off: report only |
| `--target-budget-gb` | 96, across the linked worktrees |
| `--evidence-budget-mb` | 2048 |
| `--min-age-hours` | 6: the youngest incremental partition a prune may pick under pressure |
| `--max-evidence-age-days` | 14 |
| `--keep-runs` | 10: the newest finished evidence runs always kept |

Under target pressure it picks old incremental partitions first and keeps compiled dependencies; a worktree target
nothing registers is a candidate once it is old enough. It keeps the newest finished evidence runs and the current
revision's, never touches a run without a terminal summary or a live log, refuses symlinks and paths outside the
workspace, and skips an entry whose lock (a workspace, a Cargo profile) another process holds; with
`--apply`, a skipped entry makes the command exit 1. The retention table (`roko_fs::retention`, the one `roko serve`
applies on its own) rotates and ages out the JSONL logs by the windows their readers read, ages out finished runs'
event histories after `[retention] run_history_days` (the newest `run_history_keep`, a run in progress and a plan's
last run kept), and deletes the orphan files `roko doctor` has listed for a release; an apply leaves it alone while a
roko serve or a plan run holds the workspace. `./dev.sh cache` runs the same command through
`target/debug/roko` or `target/release/roko`. `roko serve` has no cache routes; `GET /api/retention` reports the
table and what is due.

---

## 7. Benchmarks

`scripts/dev_benchmark.py` (`./dev.sh benchmark`) measures lanes such as FAST on fixed-commit fixtures, each
repetition in its own linked worktree with Cargo offline. It never runs `cargo clean`:

```bash
python3 scripts/dev_benchmark.py list                          # lanes and fixtures; runs nothing
python3 scripts/dev_benchmark.py run --dry-run --base <commit> # the matrix; runs nothing
./dev.sh benchmark history                                     # compare sessions; exit 1 on a regression
```

A real `run` needs `--roko-bin` with a matching `--binary-base`, and a lane that calls a provider needs
`--allow-network` and `--max-cost-usd`. Sessions are written to `.roko/benchmarks/<session>/` (`runs.jsonl`,
`scorecard.json`, `SCORECARD.md`), and `history` writes `history.json` and `HISTORY.md`. The lanes and fixtures
are in `benchmarks/dev-audit/manifest.json`, and [`benchmarks/dev-audit/README.md`](../../../../benchmarks/dev-audit/README.md)
has the full contract.

---

## 8. When not to use FAST

Use a normal `roko plan run` and the full checks when:

- the change is a release, a security sign-off, a migration or a broad refactor;
- correctness needs several independent checks rather than one;
- endpoint behaviour, browser output or the TUI is the evidence that matters;
- the agent has to compile or run a server to find the implementation;
- `target/debug/roko` is missing or does not hold the code being exercised;
- a missed regression would cost more than the time FAST saves.

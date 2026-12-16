# 31-08 -- Run Evidence Bundles

> **Parent:** [31-SELF-HOSTING.md](../../31-SELF-HOSTING.md) section 1.3
> **Code:** `scripts/run_evidence.py` (capture, `validate`, `feedback`, `score`), `dev.sh` (`run-evidence`,
> `evidence-validate`, `feedback`, `score`), `crates/roko-cli/src/graph_execution/event_log.rs` (the `--log-file`
> a Graph run writes)
> **See also:** [07-fast-development.md](07-fast-development.md) (every FAST run captures one)

An evidence bundle is a private, bounded record of one command's run: its output, its exit, the Graph state and
ledger rows it changed, the Git diff it left, and optional probes. `./dev.sh fast` captures one for every run, and
`./dev.sh run-evidence` captures one for any command. The collector builds and cleans nothing. The format is
schema version 2: every JSON artifact and JSONL row carries `schema_version`, and the validator rejects any other.

---

## 1. Commands

```bash
# Capture any command, output staying live
./dev.sh run-evidence --deadline 30 -- git status --short

# Capture a plan run with its event log in the bundle
./dev.sh run-evidence -- ./target/debug/roko plan run plans/example --log-file {bundle}/events.jsonl

# Inspect and check what was captured
./dev.sh feedback --run-id <run-id>             # DEBRIEF.md and the validation result
./dev.sh feedback --run-id <run-id> --json
./dev.sh evidence-validate .roko/evidence/<run-id>  # exits 1 for an invalid bundle
./dev.sh score --bundle-root .roko/evidence         # p50/p95 across bundles
```

`./dev.sh run-evidence` (alias `evidence`) runs `python3 scripts/run_evidence.py`; `evidence-validate`,
`feedback` and `score` run its `validate`, `feedback` and `score` subcommands. `--help` on each lists every
option.

| Capture option | Default | Meaning |
|---|---|---|
| `--deadline <seconds>` | 300 | The command's hard deadline; then SIGTERM to its process group, and SIGKILL after `--grace` |
| `--grace <seconds>` | 3 | Time between SIGTERM and SIGKILL |
| `--label <name>` | `command` | The label in the run id |
| `--bundle-root <dir>` | `.roko/evidence` | Where bundles go, relative to `--cwd` |
| `--cwd <dir>` | `.` | Where the command runs and Graph state is read |
| `--status-file`, `--status-interval` | `.roko/state/status.json`, 0.5 s | The status file sampled during the run |
| `--append-log <path>` | | Another append-only log to slice (repeatable) |
| `--admit-resources` | off | Check free disk before launch (section 2) |
| `--min-free-gib`, `--min-free-percent`, `--allow-low-disk` | 5, 3 | The disk floors, and the override |
| `--endpoint-base <url>`, `--endpoint <path>` | | GET probes after the command (section 3) |
| `--no-default-endpoints`, `--no-openapi`, `--allow-remote-endpoints`, `--endpoint-timeout` | | Narrow or widen the probes |
| `--cli-smoke`, `--text-snapshot`, `--png-hook` (`--browser-hook`) `NAME=COMMAND` | | Hooks after the command (section 3) |
| `--hook-timeout <seconds>` | 10 | Each hook's deadline |
| `--collect-roko-screenshots` | off | Import the one new `.roko/screenshots/run-*` directory the run made |
| `--require-events`, `--require-status-sample`, `--require-cli-smoke-pass`, `--require-endpoints-pass`, `--require-screenshots` | off | Promote that evidence from optional to required (section 5) |

The wrapped command gets the placeholder `{bundle}` (the bundle's directory) in its arguments and, in its
environment, `ROKO_EVIDENCE_RUN_ID` and `ROKO_EVIDENCE_BUNDLE`.

---

## 2. What a capture does

**Before the command.** The collector creates the bundle directory, `<bundle-root>/<UTC time>-<label>-<8 hex>`,
whose name is also the run id. A Graph run under the collector takes that run id and keeps its own records apart,
in `.roko/runs/<run id>/` (`attempts.jsonl`, its provenance `manifest.json`, `census.json`): the bundle's
`manifest.json` and the run's are two files in two directories. It records Git state, the host and cache facts, the byte offset of each append-only log
(`.roko/events.jsonl` and any `--append-log`), the four learning ledgers, and a fingerprint of every plan under
`.roko/state/graph/` (its activity log's size and head hash, its checkpoint's hash and run id). With
`--admit-resources` it records free disk, swap, memory and the Cargo target's size (measured with a 2 s cap), and
refuses to launch below `--min-free-gib` or `--min-free-percent` unless overridden; the decision is in
`resource-admission.json`.

**During the command.** Output is written to `stdout.log` and `stderr.log` while staying live on the terminal. The
status file is sampled only once it changes after launch, locked to the first run id it shows; a Graph run writes
it, so `summary.json` records the sampling as `sampled`. The process group is inventoried every second. At the
deadline the whole group gets SIGTERM, then SIGKILL; members left after the leader exits are killed too.

**After the command.**

- It slices the bytes each log gained during the command, keeping the JSON lines whose `run_id` is this run's,
  into `filtered-logs/`.
- It collects the Graph state of every plan whose fingerprint changed or that the event log names (section 4).
- It captures the Git diff and the names of new untracked files; their contents are not copied.
- It runs the probes and hooks the command line asked for.
- It computes `metrics.json` and `score.json`, writes `DEBRIEF.md`, and validates the bundle into
  `validation.json`.

**Run ids.** A Graph plan run given `--log-file` stamps every line of that log with `ROKO_EVIDENCE_RUN_ID`, so the
log and the bundle share one run id. A single plan's fresh run takes that id for its checkpoint too; a resumed
checkpoint keeps the id it recorded, and a run of several plans gives each checkpoint an id of its own
(`graph-<plan>-<uuid>`). The collector reads each plan's id from its `checkpoint.json`.

---

## 3. Probes and hooks

All of these are opt-in, run after the command, and run only when the command launched.

- **Endpoints.** With `--endpoint-base`, the collector sends GET requests only: a seed list of safe paths, the GET
  operations of `/api/openapi.json` (a path with a placeholder other than `{run_id}` or `{plan_id}` is never
  guessed), and each `--endpoint`. `--no-default-endpoints` keeps only the explicit paths, and `--no-openapi` skips
  discovery. It follows no redirect, sends no authorization header, makes at most 32 requests, and keeps to
  loopback bases unless `--allow-remote-endpoints` is given.
- **Hooks.** `--cli-smoke`, `--text-snapshot` and `--png-hook` take `NAME=COMMAND`. The command is split into
  arguments (`shlex`) and run without a shell, in its own process group, with the `--hook-timeout` deadline and
  bounded output. Hooks get the placeholders `{bundle}` and `{run_id}`, and a PNG hook also gets `{output}`, the
  file it must write. A hook's executable is the operator's trust decision.
- **Screenshots.** `--collect-roko-screenshots` imports exactly one new `.roko/screenshots/run-*` directory
  (`roko screenshot` makes them; `roko plan run` takes none), and records the import as skipped when there is not
  exactly one.

A probe that did not run is recorded as skipped, never as a pass.

---

## 4. Graph state

For each plan the command touched (at most 16; the rest are counted), `graph/NN-<plan>/` holds:

- `checkpoint.json`: the plan's checkpoint, redacted (`costs.json` too, for a checkpoint older than schema v5,
  which still wrote one);
- `activities.jsonl`: the plan's activity records for the checkpoint's run id, reduced to derived facts: per signal
  its id, kind, time, scalar tags such as `roko.gate.verdict`, body format and body size. Signal bodies hold agent
  output and are never copied. A resume of the same run is sliced from the offset taken before launch;
- `diagnose.json`: what `roko diagnose <plan> --json` answers, when the command was a `roko … plan run`.

`graph/ledgers/` holds the rows the learning ledgers (`.roko/learn/efficiency.jsonl`, `gate-failures.jsonl`,
`costs.jsonl`, `run-metrics.jsonl`) gained during the command that name a touched plan, with their fields cut to a
whitelist; rows that name no plan are counted and dropped. `graph/index.json` indexes it all: each plan's run id,
status, slice mode (`new`, `fresh`, `resumed` or `rewritten`) and verdict counts, and, for every gate timeout in
the event log, whether the gate-failure ledger recorded it as one (`gate_timeouts`).

The metrics read the event log's `run.started` and `run.completed` lines and the `dashboard.<kind>` lines between
them: `agent_spawned` is a launch, `prompt_assembled` adds its `estimated_tokens`, `retry_feedback` is a retry,
`gate_result` a verdict (and, when its output says `timed out after N ms`, a timeout timed from
`gate_rung_started`), and a `task_completed` that did not pass with no verdict for its task is a
`failed_before_gate` failure. The ledger rows keep their token counts; only secret-named fields are redacted.

---

## 5. Validation and exit codes

`validate` (run after every capture, and by `evidence-validate`, `feedback` and `score`) checks:

- the required files are there, parse, have private modes and no symlinks, and stay within their byte limits;
- exactly one terminal for the wrapper, with timeout, signal and exit codes that agree with the summary; a timed-out
  or failed command, or a refused launch, is never `succeeded`;
- when `events.jsonl` exists: exactly one run start, one terminal and one run id, every line carrying it, in
  timestamp order;
- the run id owns the status rows, the endpoint and screenshot records;
- endpoint evidence is GET-only, and PNGs are valid;
- no artifact holds a private key, an AWS access key, a provider token, a bearer token or a named secret's value;
- the bundle is at most 128 MiB;
- the Graph evidence: every artifact `graph/index.json` names exists, activity rows carry only their plan's run id
  and no bodies, and no failed or cancelled plan sits under a command reported `succeeded`.

Two findings are warnings: a plan named by `run.started` with no Graph evidence, and a gate timeout the
gate-failure ledger records as another failure kind. The `--require-*` policies a capture used are recorded and
applied again by later validations.

| Exit | When |
|---|---|
| the command's own code | Its exit, when the evidence is valid |
| 124 | The deadline passed (state `timeout`) |
| 125 | The command exited 0 but the evidence failed a check (`evidence_invalid`), or its event log grew past its limit (`artifact_limit`) |
| 75 | Resource admission refused the launch (`admission_failed`) |
| 127 | The command could not be started |
| 128 + N | The command was cancelled or killed by signal N |

`./dev.sh fast` always passes `--require-events --admit-resources`, so a FAST bundle needs one run start and one
terminal in the run's event log; a plan run that fails before it starts (a plan directory that does not exist, say)
writes none.

---

## 6. Layout

```text
manifest.json                identity, command, Git/host/cache facts, the policies chosen
command.txt                  the command, redacted, as a shell would show it
stdout.log, stderr.log       the command's output
events.jsonl                 the run's own event log, when the command writes it ({bundle}/events.jsonl)
events-validation.json       lifecycle and run-id checks of events.jsonl
status.jsonl                 the wrapper's start and its one terminal
status-samples.jsonl         status-file samples for this run
commands.jsonl               the command's timing, PID/PGID, exit and capture bounds
timings.json                 phase timings
processes.json(l)            the process-group inventory
resource-admission.json      the disk, swap, memory and target facts and the decision
machine.json, cache.json     host and cache facts
git-before.json, git-after.json, diff-before.patch, diff.patch, diff-stat.json, diff-stat.txt, untracked.txt
filtered-logs/               the lines appended for this run, with index.json
graph/                       index.json, NN-<plan>/, ledgers/ (section 4)
endpoints.json, endpoint-responses/   GET results and bodies
cli-smoke.json, cli-smoke/   hook results and their output
screenshots/                 manifest.json, text and PNG captures
metrics.json, score.json, gates.json, usage.jsonl
artifact-limits.json         which limits applied and whether any was hit
summary.json                 the terminal state and the artifact index
validation.json              the validator's result
DEBRIEF.md                   a deterministic, factual summary of the run
```

---

## 7. Privacy and bounds

The bundle directory is mode `0700` and its files `0600`. The collector records the names of credential variables,
never their values, and of the environment only an allowlist of non-secret variables (`ROKO_FAST_MODE`,
`ROKO_GATE_MODE`, `CARGO_TARGET_DIR`, …). It redacts secret-like JSON fields, `NAME=VALUE` arguments and the
value after a secret-like flag in the command and the hooks, URL passwords and bearer tokens, and spells the home
directory `~` in everything it writes itself. The run's `--log-file` keeps digests of agent and check output, not
the text (a check result keeps a redacted 240-byte excerpt).

What the command prints, the Git diff and the sliced logs are copied as they are, so they can still hold
sensitive data. Treat a bundle as private, and inspect it before you share it.

| Artifact | Limit |
|---|---|
| `stdout.log`, `stderr.log`, each diff | 16 MiB (output is marked where it was cut) |
| A filtered log | 8 MiB |
| The run's event log, and other JSON artifacts | 4 MiB; an event log that passes it stops the command (`artifact_limit`) and is cut at its last complete line |
| Git metadata | 4 MiB |
| A hook's output stream | 2 MiB |
| An endpoint response | 1 MiB |
| A screenshot | 8 MiB |
| Endpoint requests | 32 |
| The whole bundle | 128 MiB |

---

## 8. Boundaries

- Graph state is read under `--cwd`. A command that runs roko against another directory (`roko --workdir`) keeps its
  state there, and the bundle records `graph.skipped_reason`.
- `scripts/test_run_evidence_graph.py` runs a prebuilt `target/debug/roko` (or `ROKO_BIN`) on fixture plans with
  the fake provider `plans/portal-programme/_harness/fake-claude`: a success, an agent that exits before its first
  event, a verify step that overruns its timeout, a resume and a `--fresh` rerun, and `./dev.sh fast`.
- `./dev.sh score` aggregates whatever bundles exist; `./dev.sh benchmark` builds fixed-commit cold and warm
  matrices on top of this collector ([07-fast-development.md](07-fast-development.md) section 7).
- `roko serve` lists a run's bundle files at `GET /api/runs/{run_id}/bundle` (on loopback, or with API
  authentication on), and serves no file content. It looks for the bundle under `.roko/evidence/`.
- `roko cache prune` ages out terminal bundles under `.roko/evidence/` past their age or size budget, keeping the
  newest and the current Git revision's; it never counts a run's records in `.roko/runs/` as evidence.

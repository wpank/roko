# roko-learn

Learning subsystems -- episodic memory, pattern discovery, model routing, and feedback loops.

## What it does

Holds the stores a run learns into and the policies that read them back. Graph runs drive it
from roko-cli (`crates/roko-cli/src/graph_execution/plan_runner.rs` builds the feedback sinks,
`crates/roko-cli/src/graph_task_dispatch/` calls the stores per attempt); capture episodes reach it
through `runtime_feedback`'s `LearningRuntime`, which records a capture and trains nothing. The
crate doc in `src/lib.rs` maps every module by who uses it.

## Key types and modules

- `episode_logger` -- append-only JSONL record of agent turns (`.roko/episodes.jsonl`);
  `read_newest` and `read_since` read the last episodes from the log's end, not the whole log
- `playbook` -- reusable step sequences written from verified attempts; `playbook_rules` -- the
  playbook `Rule` type (no store holds rules)
- `cascade_router` -- cost/quality model cascade with tier routing
- `model_router` -- the LinUCB contextual bandit the cascade router wraps
- `bandits` -- the elastic weight consolidation regularizer LinUCB's arms carry
- `telemetry` / `loop_audit` -- a run's records, and the loop auditor and census that read them
- `homeostasis` / `self_model` -- the M1 controller and the M3 self-model
- `prompt_experiment` -- prompt A/B experiments, which Graph runs draw and settle
- `pattern_discovery` -- mining episodes for recurring shapes
- `provider_health` -- per-provider circuit breaker for LLM routing
- `latency` -- rolling latency EMAs and percentiles for routing feedback
- `anomaly` -- runaway loop, cost spike, and quality degradation detection
- `pareto` -- cost-quality Pareto frontier computation
- `spend_ceilings` -- the daily and session spend ceilings each paid path asks before a model call
- `costs_log` -- `costs.jsonl`, its one locked appender and the day's reader
- `efficiency` / `aggregate` -- per-turn efficiency JSONL telemetry
- `bayesian_confidence` -- Beta-Binomial confidence updating (AS-07)
- `conductor` -- learned intervention policy for conductor retries/aborts

## Usage

```rust
use roko_learn::episode_logger::EpisodeLogger;
use roko_learn::cascade_router::CascadeRouter;

let logger = EpisodeLogger::open(".roko/episodes.jsonl")?;
logger.log_turn(&turn)?;

let router = CascadeRouter::load(".roko/learn/cascade-router.json")?;
let model = router.select(&task_context)?;
```

## Architecture

Persisted state lives under `.roko/learn/`; shared JSON stores are written through a locked
read-merge-write so roko serve and a plan run can share a workspace. The cascade router and
prompt experiments feed back into dispatch's model and prompt choices.

## Who writes each store

Learned state, what a later dispatch reads back to choose, changes only from a settled verdict
on the Graph path. A capture (research, plan writing, agent exec, bench, chat, an ACP prompt) has
no verdict: its caller sets `success`. It records what it can know (its episode, its cost, its
provider's health) and trains nothing (find-e6f156, decided 2026-12-11). Paths are under
`.roko/learn/` unless they say otherwise.

| Store | Writer | Rule |
|---|---|---|
| `.roko/episodes.jsonl` | Graph runs (roko-cli `EpisodeSink`); captures (`LearningRuntime`, ACP) | append-only; a learner reads the episode's `learning_label` |
| `costs.jsonl` | the paid model calls of Graph runs, captures, chat, ACP prompts, roko serve and distillation, each through `CostsLog`, the log's one locked appender | append-only, a row per call or unit of calls; a rotated archive's rows count for their day, and the daily ceiling (`spend_ceilings`) reads the day again before every model call. A row with `priced = false` is an unknown cost, which the ceilings count as unknown; one with `priced_as` was counted at the rates of the priciest model the price snapshot knows because its own model has none, an estimate (bug-8793bc), on every path that writes rows (gap-b8291a); `CostsLog::fallback_cost` sums them, and `costs_log::run_priced_as` names them for a run (`runs_priced_as` for many runs from one read), which the run views mark beside SPENT (gap-fc9855). Fields are only ever added, so older binaries read newer rows |
| `efficiency.jsonl` | every priced model call: Graph runs, captures, chat, distillation | append-only, a row per call |
| `efficiency-summaries.jsonl`, `gate-outcomes.jsonl`, `retry-outcomes.jsonl`, `knowledge-seeds.jsonl`, `provider-model-outcomes.jsonl` | captures (`LearningRuntime`) | append-only records derived from the capture's episode |
| `provider-health.json` | the provider-call boundary: Graph dispatch, captures, ACP, serve | locked merge; the newest record per provider wins |
| `cascade-router.json`, `wal/` | Graph runs: the routing sink journals each settled outcome, and the run saves the router at its end (`ModelCallJournal`). Calls outside Graph runs (captures, chat, ACP, the vision loop, bench, roko serve) only read it (find-c4e0f8) | the router learns from its own picks' learning labels (decision 4111); a locked delta merge |
| `experiments.json` | Graph runs (roko-cli `graph_task_dispatch/prompt_experiment.rs`). An ACP prompt draws no arm, and roko serve's template dispatch and feedback settle no trial (find-c4e0f8) | a locked transaction; a trial settles once |
| `playbooks/` | Graph runs (`VerifiedPlaybookSink`, attempt outcomes, hindsight) | verified passes |
| `section-effects.json` | Graph runs, through `feedback_service` | model-call outcomes by prompt section |
| `gate-thresholds.json` | Graph runs (roko-cli `graph_task_dispatch/gate_learning.rs`) | `GateThresholds::update_locked` |
| the controllers' and auditors' stores (homeostasis, self-model, loop audit, run metrics, section bandit, reflexes, error patterns, knowledge feedback) | Graph runs | settled verdicts |
| `c-factor.jsonl` | `roko knowledge dream run`, `roko bench` (`refresh_cfactor_snapshot`); `roko status --cfactor` only reads it, and shows a snapshot it computes and does not record (`compute_cfactor_snapshot`) | a snapshot appended on request |
| `skills.json` | none: a person writes it, and a plan task that names skills (`skills = [...]`) gets their summaries in its prompt (roko-cli `dispatch/prompt_builder.rs`) | nothing learns skills (find-2630b0, find-f00e2a) |
| `latency-stats.json` | none: `roko config providers health`, `roko config models route --explain` and the dashboard read it | learned state that no Graph-path learner writes |

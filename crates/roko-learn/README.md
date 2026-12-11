# roko-learn

Learning subsystems -- episodic memory, pattern discovery, model routing, and feedback loops.

## What it does

Holds the stores a run learns into and the policies that read them back. Graph runs drive it
from roko-cli (`crates/roko-cli/src/graph_execution/plan_runner.rs` builds the feedback sinks,
`crates/roko-cli/src/graph_task_dispatch/` calls the stores per attempt); capture episodes reach it
through `runtime_feedback`'s `LearningRuntime`. The crate doc in `src/lib.rs` maps every module by
who uses it.

## Key types and modules

- `episode_logger` -- append-only JSONL record of agent turns (`.roko/episodes.jsonl`)
- `playbook` / `playbook_rules` -- reusable patterns extracted from episodes
- `skill_library` -- structured skills agents can invoke
- `cascade_router` -- cost/quality model cascade with tier routing
- `model_router` -- the LinUCB contextual bandit the cascade router wraps
- `bandits` -- the elastic weight consolidation regularizer LinUCB's arms carry
- `telemetry` / `loop_audit` -- a run's records, and the loop auditor and census that read them
- `homeostasis` / `self_model` -- the M1 controller and the M3 self-model
- `prompt_experiment` / `model_experiment` -- A/B experiment infrastructure
- `pattern_discovery` -- mining episodes for recurring shapes
- `provider_health` -- per-provider circuit breaker for LLM routing
- `latency` -- rolling latency EMAs and percentiles for routing feedback
- `anomaly` -- runaway loop, cost spike, and quality degradation detection
- `pareto` -- cost-quality Pareto frontier computation
- `budget` -- budget tracking and enforcement guardrails
- `context_pack_cache` -- cached prompts keyed by task fingerprint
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

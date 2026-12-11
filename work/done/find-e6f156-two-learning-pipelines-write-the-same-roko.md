+++
id = "find-e6f156"
kind = "finding"
title = "Two learning pipelines write the same .roko/learn stores under different rules: Graph runs feed sinks in roko-cli, while roko-learn's LearningRuntime (the deleted Runner-v2 loop's facade) takes only capture episodes and trains the cascade router and prompt experiments from unverified captures"
status = "done"
triage = "verified"
severity = "p1"
goal = "learning"
size = "L"
subsystem = ["roko-cli/runtime_feedback"]
created = 2026-12-10
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "cac9b3b3a"
source = "tmp/refactor-2026-12-09/audit/learn.md#LEARN-05"
anchors = ["crates/roko-learn/src/runtime_feedback/mod.rs::LearningRuntime::record_completed_run", "crates/roko-learn/src/runtime_feedback/records.rs::RunnerFeedbackEvent", "crates/roko-cli/src/agent_exec.rs::persist_capture_episode_distilled_by", "crates/roko-cli/src/bench.rs"]
links = { depends_on = [], blocks = [], related = ["bug-bf7bb8", "find-7574ec", "spec-7a71d6"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'record_runner_event|RunnerFeedbackEvent' crates/ && ! grep -q 'fn update_cascade_router' crates/roko-learn/src/runtime_feedback/mod.rs && cargo test -p roko-learn --lib runtime_feedback"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T16:37:41Z"
commit = "cac9b3b3a"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "cac9b3b3a, the lead decision of 2026-12-11 (a capture writes what it can know and no learned state): roko-learn LearningRuntime keeps the episode with its derived records, the cost row, bench efficiency event and the completion hook; the cascade update, experiment commit, skill mining, playbook and rule outcomes, local rewards, reflections, section effects, latency stats and the c-factor cadence are deleted with UpdateFrequency and RegressionConfig (the affect appraisal is unchanged, held). roko chat and ACP prompts record their calls without the router. The WAL replay moved to model_call_feedback.rs. Store owners are tabled in the roko-learn crate doc and README. Red first: a_capture_writes_no_learned_state failed on the old code (a capture wrote cascade-router.json). Green: rcargo test -p roko-learn (1250 lib, integration, doc), -p roko-acp (243 lib, 19 integration), -p roko-cli --lib (3675 passed, 8 ignored); clippy -D warnings on the three crates. The writers left outside Graph runs are filed as find-c4e0f8."
+++

## Problem

roko has two learning pipelines that write the same `.roko/learn` stores under different rules.

- **Graph runs** feed `FeedbackEvent`s to sinks built in `graph_execution/plan_runner.rs` (`EpisodeSink`,
  `VerifiedKnowledgeSink`, `VerifiedPlaybookSink`, `HindsightSink`, `ErrorPatternSink`, `HomeostasisSink`,
  `RoutingObservationSink`, `SelfModelOutcomeSink`, `DaimonPersistenceSink`), and per-attempt code in
  `graph_task_dispatch/` (`feedback.rs`, `gate_learning.rs`, `decision_log.rs`, `self_model.rs`, `prompt_experiment.rs`,
  `reflex_credit.rs`) calls roko-learn stores directly. Learners read the settled verdict's learning label.
- **roko-learn's `LearningRuntime`** (`runtime_feedback/mod.rs`) is the facade the deleted Runner-v2 loop fed. Only
  capture episodes reach it today: `roko research`, `roko plan generate`/`run --plan` and agent exec through
  `agent_exec::persist_capture_episode`, and `roko bench` (`bench.rs`). For one capture, `record_completed_run`
  appends the episode, saves post-gate reflections, inserts cost rows, updates provider health, appends provider-model
  outcomes, saves playbook rules, mines a skill every N episodes, writes task metrics, appends a c-factor snapshot,
  updates and saves `cascade-router.json`, commits prompt experiments and the static routing table, saves local rewards
  and runs the affect appraisal.

So `cascade-router.json` has three writers (`LearningRuntime::save_cascade_router`, roko serve, and the Graph path
through `ModelCallFeedback`'s journal) and the experiment store two. The cascade save is a locked delta merge
(bug-9c88ac), so updates are not lost, but the policies differ: a capture with no gate (`success` set by its caller)
trains the router and the experiments as a verified Graph attempt does. Half of the facade serves the loop that no
longer exists: `record_runner_event`/`RunnerFeedbackEvent`, `record_generation_outcome` and `UpdateFrequency`'s
router/experiment/skill/distiller cadences (the gate-threshold cadence went with find-7574ec).

## Why it matters

Two places to change for every learning rule, two cadences, and unverified captures training the router. This is the
structural root of CLAUDE.md's long-term priority 2 ("learning loops on the Graph path"). Audit finding LEARN-05.

## Where

`crates/roko-learn/src/runtime_feedback/mod.rs` (`record_completed_run`, `record_runner_event`,
`record_generation_outcome`), `crates/roko-learn/src/runtime_feedback/records.rs` (`RunnerFeedbackEvent`,
`UpdateFrequency`), `crates/roko-cli/src/agent_exec.rs::persist_capture_episode_distilled_by`,
`crates/roko-cli/src/bench.rs`, `crates/roko-cli/src/graph_execution/plan_runner.rs` (the sink set).

## Current state

Re-verified 2026-12-10 at de3698b09: `LearningRuntime::open*` is called only by `agent_exec.rs` (now the one capture
path, bug-bf7bb8) and `bench.rs` outside roko-learn; `record_runner_event`, `RunnerFeedbackEvent` and
`record_generation_outcome` have no caller outside roko-learn. spec-7a71d6, which CLAUDE.md still names as staging the
remaining loops, is closed.

## Plan

A decision first (the lead): which pipeline owns each store, and whether captures train the router.
1. Delete the dead facade: `record_runner_event`, `RunnerFeedbackEvent`, `RuntimeFeedbackWrite` if nothing else uses
   it, `record_generation_outcome`. No behaviour change.
2. Recommended: captures write what a capture can know (the episode, its costs, provider health) and no learned
   state. Shrink `LearningRuntime` to that, or replace it with the Graph path's `EpisodeSink` plus the cost and health
   writers, built once (roko-execution's `RuntimeServices` is the natural owner). Delete the cascade update, the
   experiment commit, skill mining, playbook-rule and local-reward saves and the affect appraisal from the capture path,
   with `UpdateFrequency`. This changes learning for research and plan-generation episodes: they stop moving the router
   and the prompt experiments.
3. Alternative: route captures through the Graph sinks unchanged, so both pipelines share one rule set; captures then
   train only what reads the learning label, which they do not have (they would train nothing that requires a verdict).
4. Write down in `crates/roko-learn/README.md` which module owns each `.roko/learn/*` file, and replace CLAUDE.md's
   spec-7a71d6 sentence.

## Done when

`rg -n 'record_runner_event|RunnerFeedbackEvent' crates` is empty, `LearningRuntime` no longer updates the cascade
router (both designs above take that from the capture path), and each `.roko/learn/*.json` file has one owning writer
(`[[verify]]` checks the first two; the ownership table is reviewed by hand).

## Notes

Affect (`appraise` in `record_completed_run`) is held (reg-d76ab0): moving or deleting it needs Will. LinUCB is held
(find-3d8bd4).

2026-12-10 (refactor round, RE1, commit 717f760f1): step 1 of the plan is done: `record_runner_event`,
`RunnerFeedbackEvent` and `record_generation_outcome` are deleted, with what only they used
(`RuntimeFeedbackWrite::merge` and four of its fields, `append_derived_episode_feedback`'s provider-outcome flag).
The first half of `[[verify]]` passes; the second (no cascade update on the capture path) waits on the decision above.

+++
id = "find-c4e0f8"
kind = "finding"
title = "Model-call surfaces outside Graph runs still write learned state: the vision loop, serve-runtime's bench dispatch and roko serve observe the cascade router, and ACP prompts and roko serve settle prompt-experiment trials, from unverified call outcomes"
status = "done"
triage = "verified"
severity = "p2"
goal = "learning"
size = "M"
subsystem = ["roko-learn/ownership"]
created = 2026-12-11
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "cc741ed36"
source = "refactor round 2026-12-09 (RH1, closing find-e6f156)"
anchors = ["crates/roko-cli/src/vision_loop/evaluator.rs::record_model_call_feedback", "crates/roko-cli/src/serve_runtime.rs::call_bench_model", "crates/roko-serve/src/dispatch.rs", "crates/roko-acp/src/bridge_events/experiments.rs::settle_acp_experiment"]
links = { depends_on = [], blocks = [], related = ["find-e6f156"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'fn (from_workdir|from_learn_dir)|ModelCallFeedbackRecorder::with_cascade_router' crates/roko-learn/src/model_call_feedback.rs && ! grep -q 'load_recovered_router' crates/roko-cli/src/serve_runtime.rs && ! grep -rqE 'assign_acp_experiment|settle_acp_experiment|record_acp_experiment_outcome' crates/roko-acp/src && ! grep -rqE 'record_cascade_router_observation|record_experiment_observation|save_cascade_router|cascade_journal' crates/roko-serve/src && grep -rqw 'fn an_acp_prompt_leaves_the_experiment_store_unchanged' crates/roko-acp/src && grep -rqw 'fn external_feedback_trains_no_router_and_settles_no_trial' crates/roko-serve/src && cargo test -p roko-acp --lib an_acp_prompt_leaves_the_experiment_store_unchanged && cargo test -p roko-serve --lib -- external_feedback_trains_no_router_and_settles_no_trial a_template_dispatch_leaves_the_router_unchanged a_quality_anomaly_trains_no_router serve_model_calls_train_no_router"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T20:23:40Z"
commit = "4a1d48fd3"
executor = "claude-agent"
via = "manual"
size = "M"
claimed_at = "2026-12-16T18:23:50Z"
forced = false
evidence = "No model call outside a Graph run writes the cascade router or settles a prompt-experiment trial (4a1d48fd3). roko-learn ModelCallFeedbackRecorder has one constructor, without_cascade_router (from_workdir, from_learn_dir, with_cascade_router gone); the vision evaluator uses it; serve-runtime bench dispatch records through a plain FeedbackService (bench_feedback_sink); roko serve model-call feedback, template dispatch, quality anomalies and the external-feedback loop write no router and settle no trial, and save_cascade_router, its saver, the shutdown save and serve journal are gone; ACP prompts draw no prompt-experiment arm (experiments.rs is routing.rs). The store table in roko-learn names one writer per store. Tests: an_acp_prompt_leaves_the_experiment_store_unchanged, a_launched_prompt_leaves_the_experiment_store_unchanged, external_feedback_trains_no_router_and_settles_no_trial, a_template_dispatch_leaves_the_router_unchanged, a_quality_anomaly_trains_no_router, serve_model_calls_train_no_router, a_bench_call_trains_no_router, the vision evaluator test; roko-learn and roko-acp tests (1518 passed), roko-serve tests (1142 passed), roko-cli lib 59, bin 47, cli_fallback 27, learning_wiring_census 4, phase0_wiring 6, learn_paths 7, tier_ladder_canary 1; clippy -D warnings on roko-learn, roko-acp, roko-serve, roko-cli and nightly rustfmt clean. Filed find-d8b57c and find-12cf1f."
+++

## Problem

find-e6f156 (the lead's decision of 2026-12-11) gave learned state to the Graph path: a capture, a call that no
check settles, records its episode, its cost and its provider's health, and trains nothing. That change covered
roko-learn's `LearningRuntime` (research, plan writing, agent exec, bench), `roko chat` and ACP prompts' router
observation. Other model-call surfaces outside Graph runs still write learned state from an unverified call outcome:

- **the cascade router** (`cascade-router.json`):
  - the vision loop (`crates/roko-cli/src/vision_loop/evaluator.rs::record_model_call_feedback`, through
    `ModelCallFeedbackRecorder::from_workdir`);
  - serve-runtime's bench dispatch (`crates/roko-cli/src/serve_runtime.rs::call_bench_model`, a router and journal
    of its own);
  - roko serve's template dispatch and gateway (`crates/roko-serve/src/dispatch.rs`, `ModelCallFeedbackRecorder::from_learn_dir`
    and `state.cascade_journal.observe_model_call`; `crates/roko-serve/src/service_factory.rs`);
- **the prompt experiments** (`experiments.json`):
  - ACP prompts assign a variant and settle its trial from the dispatch's outcome
    (`crates/roko-acp/src/bridge_events/experiments.rs::settle_acp_experiment`, called from `bridge_events/mod.rs`);
  - roko serve (`crates/roko-serve/src/feedback.rs`, `routes/meta.rs`, `routes/arenas.rs`).

So `cascade-router.json` and `experiments.json` still have writers besides Graph runs, under rules that differ from
the Graph path's (a model call's success instead of a settled verdict's learning label).

## Why it matters

find-e6f156's "Done when" asks for one owning writer per `.roko/learn` store. roko-learn's crate doc and README now
list these writers in the store table, as exceptions. Goal: learning.

## Where

The anchors above; the ownership table in `crates/roko-learn/src/lib.rs` ("Who writes each store").

## Current state

Filed at find-e6f156's close (refactor round 2026-12-09, worker RH1, branch work/refactor-learn3). The lead scoped
that change to the capture path, chat and ACP's router observation.

## Plan

A decision first (the lead, or Will for roko serve): is a serve template dispatch or a vision-loop call a capture?
If so, give each the recorder without the router (`ModelCallFeedbackRecorder::without_cascade_router`), drop
serve-runtime's bench router, and stop ACP prompts and serve settling prompt-experiment trials (or let them record
assignments only, with no outcome). Then the store table loses its exceptions.

## Done when

`[[verify]]` passes: no surface in roko-cli or roko-serve builds a recorder that observes the router, and ACP
prompts settle no experiment trial; the store table names one writer for each store.

## Decision and what changed

2026-12-16 (work/r2-learn), per the lead's instruction for this round (find-e6f156 stands: captures train nothing,
Graph runs own the learned stores): every surface named above is a capture, and none writes the router or settles a
trial any more.

- `ModelCallFeedbackRecorder` has one constructor, `without_cascade_router`; `from_workdir`, `from_learn_dir` and
  `with_cascade_router` are gone. The vision loop and roko serve's template dispatch use it.
- serve-runtime's bench dispatch records through a plain `FeedbackService` (`bench_feedback_sink`), with no router or
  journal of its own; `capture_runtime_model_slugs` is gone.
- roko serve: the model-call service's feedback observes nothing (it still routes with the router it loads at start);
  the template dispatch, a quality anomaly and external feedback (`feedback.rs`) write no router and settle no
  experiment trial; `AppState::save_cascade_router`, its 30 s saver, the shutdown save and the serve journal are gone.
- ACP prompts take no part in prompt experiments: no draw, no receipt, no settlement (`bridge_events/experiments.rs`
  is now `routing.rs`, the cascade pick alone). That is the only way an ACP prompt leaves `experiments.json`
  unchanged; recording assignments only would still write receipts.
- The verify changed: `settle_acp_experiment` moved to `prompt.rs` after the item was filed, so the old check on
  `bridge_events/mod.rs` passed while the call was still there.

Left, filed: `FeedbackService`'s router hook (`with_cascade_router`, `with_cascade_journal`) and
`ModelCallJournal::observe_model_call` now have no production caller; and roko serve's template dispatch still serves
a running prompt experiment's variant that nothing settles.

## Notes

The ACP experiment protocol (assignment receipts, bug-897879, bug-7e8dae) is more than one helper; removing its
settlement changes what `roko learn experiments` shows for ACP sessions.

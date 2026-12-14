+++
id = "find-c4e0f8"
kind = "finding"
title = "Model-call surfaces outside Graph runs still write learned state: the vision loop, serve-runtime's bench dispatch and roko serve observe the cascade router, and ACP prompts and roko serve settle prompt-experiment trials, from unverified call outcomes"
status = "open"
triage = "unverified"
severity = "p2"
goal = "learning"
size = "M"
subsystem = ["roko-learn/ownership"]
created = 2026-12-11
updated = 2026-12-11
source = "refactor round 2026-12-09 (RH1, closing find-e6f156)"
anchors = ["crates/roko-cli/src/vision_loop/evaluator.rs::record_model_call_feedback", "crates/roko-cli/src/serve_runtime.rs::call_bench_model", "crates/roko-serve/src/dispatch.rs", "crates/roko-acp/src/bridge_events/experiments.rs::settle_acp_experiment"]
links = { depends_on = [], blocks = [], related = ["find-e6f156"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'ModelCallFeedbackRecorder::(from_workdir|from_learn_dir)' crates/roko-cli/src crates/roko-serve/src && ! grep -q 'load_recovered_router' crates/roko-cli/src/serve_runtime.rs && ! grep -q 'settle_acp_experiment(' crates/roko-acp/src/bridge_events/mod.rs"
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

## Notes

The ACP experiment protocol (assignment receipts, bug-897879, bug-7e8dae) is more than one helper; removing its
settlement changes what `roko learn experiments` shows for ACP sessions.

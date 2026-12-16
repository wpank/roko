+++
id = "find-d8b57c"
kind = "finding"
title = "FeedbackService's cascade-router hook and ModelCallJournal::observe_model_call have no production caller since find-c4e0f8: only tests reach them"
status = "open"
triage = "verified"
severity = "p3"
goal = "learning"
size = "S"
subsystem = ["roko-learn/ownership"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
source = "refactor round 2026-12-09, round 2 (R2-10, closing find-c4e0f8)"
anchors = ["crates/roko-learn/src/feedback_service.rs::with_cascade_router", "crates/roko-learn/src/model_call_feedback.rs::observe_model_call"]
links = { depends_on = [], blocks = [], related = ["find-c4e0f8", "find-e6f156"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'pub fn with_cascade_(router|journal)' crates/roko-learn/src/feedback_service.rs && ! grep -q 'pub fn observe_model_call' crates/roko-learn/src/model_call_feedback.rs && cargo test -p roko-learn --lib model_call_feedback"
+++

## Problem

Since find-c4e0f8 nothing outside tests reaches `FeedbackService`'s router hook: `with_cascade_router`,
`with_cascade_journal` and the `observe_model_call` they enable (`crates/roko-learn/src/feedback_service.rs`), nor
`ModelCallJournal::observe_model_call` (`crates/roko-learn/src/model_call_feedback.rs`) behind it. The last production
callers (roko serve's service factory, serve-runtime's bench dispatch and the recorder's `from_learn_dir`) were
removed because a model call outside a Graph run trains no router. A Graph run observes the router through its
routing sink and `ModelCallJournal::journal_and_apply`, not through these.

## Why it matters

Dead code shaped like a feature: the next surface that wants a router "for learning" will find the hook and wire it
back, undoing find-e6f156 and find-c4e0f8. Goal: learning.

## Where

`crates/roko-learn/src/feedback_service.rs` (`cascade_router`, `cascade_journal`, `with_cascade_router`,
`with_cascade_journal`, `observe_model_call` and four tests around line 1499), `crates/roko-learn/src/model_call_feedback.rs`
(`ModelCallJournal::observe_model_call`, `model_call_context_vec`, `model_call_reward`, and the tests that journal
through `FeedbackService`), `crates/roko-cli/src/commands/learn_commits.rs` (a test).

## Current state

Left as it was by find-c4e0f8 (work/r2-learn, 2026-12-16) to keep that change to the surfaces.

## Plan

Delete the hook and `ModelCallJournal::observe_model_call` with their tests; keep the WAL replay tests by journaling
through `ModelCallJournal`'s routing-outcome path, which Graph runs use. Check `observe_model_call_on_router`
(`loop_canary.rs` uses it) separately.

## Done when

`[[verify]]` passes and roko-learn's tests pass.

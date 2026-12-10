+++
id = "find-f8889a"
kind = "finding"
title = "roko-learn compiled 18 modules no production path calls (about 5,900 lines: 15 with no caller at all, holdout behind an unused re-export, curriculum and task_metric used only by other modules' tests) and an orphan regret_tracker.rs nothing compiles"
status = "done"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-learn"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "0403958e0"
source = "tmp/refactor-2026-12-09/audit/learn.md#LEARN-01"
anchors = ["crates/roko-learn/src/lib.rs", "crates/roko-learn/src/loop_audit/loops.toml", "crates/roko-learn/src/baseline.rs::make_rich_metric"]
parent = "spec-9a3131"
links = { depends_on = [], blocks = [], related = ["gap-17e67c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-learn/src/holdout.rs && test ! -e crates/roko-learn/src/regret_tracker.rs && test ! -e crates/roko-learn/src/task_metric.rs && ! grep -qE '^pub mod (experiment_receipt|quality_judge|routing_extras|attention_fit|cross_session_cost|cross_workspace_transfer|experiment_cli|generational_metrics|hdc_search|meta_metrics|plasticity|prompt_compiler|tool_cap_learner|trigger_outcome|verbal_reflection|holdout|curriculum|task_metric);' crates/roko-learn/src/lib.rs && cargo test -p roko-learn --lib loop_audit"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:40:09Z"
commit = "0403958e0"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "0403958e0: 18 roko-learn modules and regret_tracker.rs deleted (about 6,100 lines); L-holdout's census findings point at census.rs::HOLDOUT_STATE; docs/v3 sections on the deleted modules removed. roko-learn lib 1302 passed, learning_wiring_census 4 passed."
+++

## Problem

roko-learn compiled 18 modules no production path calls, plus one file nothing compiles:

- no caller anywhere, not even inside the crate (15): `experiment_receipt`, `quality_judge`, `routing_extras`,
  `attention_fit`, `cross_session_cost`, `cross_workspace_transfer`, `experiment_cli`, `generational_metrics`,
  `hdc_search`, `meta_metrics`, `plasticity`, `prompt_compiler`, `tool_cap_learner`, `trigger_outcome`,
  `verbal_reflection`; most came in one batch (`b1f05cda7`, 2026-09-06, the "P4" capabilities);
- `holdout` (752 lines): only its root re-export, which nothing used; the loop census still read the
  `holdout-state.json` it wrote;
- used only by other modules' tests (2): `curriculum` (an episode-label test) and `task_metric` (a fixture builder for
  the baseline and regression tests); `task_metric`'s doc called it the learning subsystem's JSONL writer, which
  `runtime_feedback/persistence.rs` is;
- `regret_tracker.rs`: its `mod` line went in `244f564e1` (2026-09-21) and the file stayed.

Their docs claimed capabilities roko does not have ("LLM-generated verbal self-reflection after gate failure",
"DSPy-style prompt compiler").

## Why it matters

About 6,100 lines that read as features mislead readers and agents and turn up as false positives for CLAUDE.md rule 1.
Audit findings LEARN-01, LEARN-02 and LEARN-08.

## Where

`crates/roko-learn/src/lib.rs` (the module list), the deleted files, `crates/roko-learn/src/loop_audit/{loops.toml,spec.rs,census.rs}`
(L-holdout), `crates/roko-learn/src/baseline.rs` (the metric fixture now lives here, test-only).

## Current state

Re-verified on 2026-12-10 at de3698b09 with a one-pass scan of every `roko_learn::m`, `roko_learn::{…}` group (nested
braces included), `crate::m` and `super::m` in crates/ and apps/, split into test and non-test regions, plus a repo-wide
name search (docs, tools, fixtures). Deleted on branch work/refactor-learn.

## Plan

Delete the files and their `pub mod` lines and the holdout re-export. L-holdout stays a retired loop in the census:
its static findings point at the census's own `HOLDOUT_STATE` reader of a leftover file, as L-bid's do for the
attention bidders' file, so the census report is unchanged. The baseline and regression tests get their fixture from
`baseline::make_rich_metric` (test-only); the episode-label test drops its curriculum check.

## Done when

`[[verify]]` passes: the files are gone, lib.rs declares none of them, and the loop audit tests pass.

## Notes

`[learning] use_lookahead_router` was already inert (gap-17e67c lists it); with `routing_extras` gone it has no code
behind it at all. The same change removes what `docs/v3` said about `experiment_receipt`, `cross_session_cost` and
`trigger_outcome` (`depth/08-learning/experiments-ab.md` section 9.1, `23-PAYMENTS-ECONOMY.md` section 1.4,
`15-TRIGGERS.md` section 11 and its rows).

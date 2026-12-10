+++
id = "find-2b05a1"
kind = "finding"
title = "Model A/B experiments are a framework and a CLI (roko experiment model) that no dispatch path consults, so an experiment never changes which model runs"
status = "open"
triage = "unverified"
severity = "p2"
size = "M"
subsystem = ["roko-cli/experiment"]
created = 2026-12-10
updated = 2026-12-10
source = "tmp/refactor-2026-12-09/audit/learn.md#LEARN-10"
anchors = ["crates/roko-learn/src/model_experiment.rs", "crates/roko-cli/src/commands/experiment.rs", "crates/roko-cli/src/graph_task_dispatch/prompt_experiment.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }
+++

## Problem

Model A/B experiments are a framework and a CLI that no dispatch path consults. `crates/roko-learn/src/model_experiment.rs`
(about 1,000 lines) says so itself ("No dispatch path consults model experiments yet; `roko experiment model` manages
them"). Outside roko-learn only `roko experiment model` (`crates/roko-cli/src/commands/experiment.rs`) and two read-only
`roko learn` rows (`commands/learn.rs`) use it; nothing in `graph_task_dispatch/`, `dispatch/` or roko serve does. A
person can create, list and "conclude" a model experiment that never changes which model runs, and `roko learn
experiments` shows them beside prompt experiments, which do run.

## Why it matters

A feature-shaped no-op misleads whoever tunes roko. Audit finding LEARN-10 (`tmp/refactor-2026-12-09/audit/learn.md`).

## Where

`crates/roko-learn/src/model_experiment.rs`, `crates/roko-cli/src/commands/experiment.rs`,
`crates/roko-cli/src/commands/learn.rs` (the model-experiment rows), `crates/roko-cli/src/graph_task_dispatch/prompt_experiment.rs`
(where a variant would be drawn).

## Current state

Unchanged as of 2026-12-10 (de3698b09). The loop census lists the loop as L-model-exp.

## Plan

A decision first (the lead):
- (a) Wire it: draw the model variant in `graph_task_dispatch` where the prompt-experiment assignment happens, log the
  propensity on the attempt record, and settle the outcome with the verdict (a Graph-run test shows the assigned
  model comes from an active experiment).
- (b) Delete `model_experiment.rs`, `roko experiment model` and its `roko learn` rows, keeping a one-release
  parse-and-exit-1 stub per the CLI deprecation pattern (about -1,150 lines). Check docs and the Hermes plugin for
  `experiment model` first.
CLAUDE.md rule 2 ("wire, don't build") favours (a) if model experiments are wanted.

## Done when

(a) a Graph-run test shows an active experiment's variant running; or (b) `rg 'model_experiment|ModelExperiment' crates`
is empty and `roko experiment model list` exits 1 with its replacement.

## Notes

The census's L-model-exp registry entry follows whichever option is chosen.

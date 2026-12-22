+++
id = "find-2b05a1"
kind = "finding"
title = "Model A/B experiments are a framework and a CLI (roko experiment model) that no dispatch path consults, so an experiment never changes which model runs"
status = "done"
triage = "verified"
severity = "p2"
size = "M"
subsystem = ["roko-cli/experiment"]
created = 2026-12-10
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "cc741ed36"
source = "tmp/refactor-2026-12-09/audit/learn.md#LEARN-10"
anchors = ["crates/roko-learn/src/model_experiment.rs", "crates/roko-cli/src/commands/experiment.rs", "crates/roko-cli/src/graph_task_dispatch/prompt_experiment.rs"]
links = { depends_on = [], blocks = [], related = ["find-765147"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'ModelExperiment|mod model_experiment|route_with_experiments|model-experiments\\.json' crates/ --include='*.rs' && grep -q 'retired = { by = \"find-2b05a1\" }' crates/roko-learn/src/loop_audit/loops.toml && grep -rqw 'fn config_experiments_is_gone' crates/roko-cli/src && cargo test -p roko-cli --bin roko config_experiments_is_gone"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T20:23:47Z"
commit = "cc741ed36"
executor = "claude-agent"
via = "manual"
size = "M"
claimed_at = "2026-12-16T18:23:50Z"
forced = false
evidence = "Deleted, option b (cc741ed36): wiring was neither small nor sound, since model_selection.rs picks the model of captures that no check settles and Graph tasks pick each try by the ladder, so an arm per try settled by a verdict would be a new mechanism. Gone: roko_learn::model_experiment (and its save-time cascade-router sync), CascadeRouter::route_with_experiments and its test, roko config experiments (commands/experiment.rs, ConfigCmd::Experiments), the model rows of roko learn (text and --json experiments.model), docs (28-CLI section, tree and removed-commands row, 21-CONFIG, 08-LEARNING, two depth pages, roko-learn README); the loop census retires L-model-exp by find-2b05a1. No config key to list; no stub (find-8b5295 removed them). Verify: config_experiments_is_gone passes (roko-cli bin 47 passed incl. learn_all_reads_like_roko); cli_fallback 27, roko-learn lib 1244 and integration tests incl. the loop registry test; clippy and rustfmt clean."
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

## Decision

The lead's instruction (2026-12-16): wire it at the one model resolver if that is small and sound, else delete.
Deleted (option b), 2026-12-16 on work/r2-learn, because wiring is neither:

- not sound at the resolver: `crates/roko-cli/src/model_selection.rs` picks the model of calls outside plan runs
  (chat, research, plan writing), captures that no check settles, so a drawn arm there would never settle; and
  Graph tasks do not use it (`dispatch::model_routing::ModelRouter` picks each try's model, by the ladder's rung);
- not small on the Graph path: an arm drawn per try beside the ladder, its propensity on the attempt record and a
  verdict to settle it is a new mechanism, which no code has.

Gone: `roko_learn::model_experiment` (with the cascade-router sync its save did), `CascadeRouter::route_with_experiments`
and its test, `roko config experiments` (`commands/experiment.rs`), the model rows of `roko learn` (text and
`--json`'s `experiments.model`), the docs, and the loop census's L-model-exp, now retired by find-2b05a1. No config
key named model experiments, so there is nothing for the removed-keys list; `docs/v3/28-CLI.md`'s removed-commands
table has the command. No stub: the previous round removed the parse-and-exit stubs (find-8b5295), and no external
contract uses the command (the Hermes plugin only labels the loop id).

## Notes

The census's L-model-exp registry entry follows whichever option is chosen.

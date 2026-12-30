+++
id = "find-29396b"
kind = "finding"
title = "roko-dreams, roko-learn, roko-neuro, roko-daimon and roko-conductor keep pub items that no Rust line references"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-learn", "roko-daimon", "roko-neuro", "roko-dreams", "roko-conductor"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "0fb6ba241"
source = "audit orphans ORPH-20/ORPH-21, Appendix A (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-21"
anchors = ["crates/roko-conductor/src/conductor.rs", "crates/roko-daimon/src/phase2_stubs.rs", "crates/roko-daimon/src/lib.rs", "crates/roko-neuro/src/knowledge_store/gc.rs", "crates/roko-dreams/src/runner.rs", "crates/roko-learn/src/cascade_router.rs", "crates/roko-learn/src/playbook.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["find-2630b0"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqwE 'take_compound_patterns|apply_contagion|strategy_from_pad|increment_catalytic_scores|query_by_role_filler|plan_replay_with_affect|select_for_frequency_among_with_knowledge|promote_all_to_config' crates/roko-conductor/src crates/roko-daimon/src crates/roko-neuro/src crates/roko-dreams/src crates/roko-learn/src && cargo check -p roko-conductor -p roko-daimon -p roko-neuro -p roko-dreams -p roko-learn --all-targets"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T16:14:07Z"
commit = "0fb6ba241"
forced = false
evidence = "02843b9ca (conductor), 3ed6c146f (daimon), 9d9c14fbd (neuro), 317f3452f (dreams) and 0fb6ba241 (learn). Of orphans Appendix A 212 rows for the five crates, round 3 had deleted 81; these commits delete 127 and keep 4: save_dream_routing_advice and DreamRunner::rotate_dream_reports (dream runner writers, work/r4-io-dreams), CostTable::refresh_from_config (cost table, work/r4-acp-pricing), DreamRunner::with_model_caller (round 3 tests use it). Also deleted: CostsLog::cost_today and KnowledgeStore::query_with_affect (orphaned by round 3) and the next layer the per-crate rescan found. Rust: 3676 lines out, 81 in (-3595); docs/v3 and two READMEs: -217 net. Each row re-checked at b983bde81 with rg -w over crates, apps, tests and chain and against the held items. rcargo check --workspace --all-targets and clippy --workspace -D warnings: 0 warnings; nightly fmt clean; parked features cross-cut-functors, active-inference, cognitive-clock, channels, knowledge-decay, chain, groups, relay: check passes; layer check clean. rcargo test (roko-neuro hdc, roko-daimon cross-cut-functors): conductor lib 217, property 5, doc 4; daimon lib 100, pe09 4; dreams lib 67, roundtrip 3; learn lib 1184 and all 10 integration tests, doc 5; neuro lib 259, knowledge_workflows 8, property 7; roko-cli learning_wiring_census 4. All passed."
+++

## Problem

Round 3's orphans audit (`tmp/refactor-2026-12-09/r3/audit/orphans.md`, ORPH-20 and ORPH-21, Appendix A) lists the
pub items that no Rust line references, by file. For roko-dreams, roko-learn, roko-neuro, roko-daimon and
roko-conductor it listed 212 rows (about 3,000 lines). A pub item stays green in CI with no caller, because
rustc's dead-code lint never fires on a reachable `pub` item, so these read as features that run: per-crate
confidence and contagion in the daimon, resurrection and autocatalysis in the knowledge store, frequency-aware and
knowledge-aware routing variants in the cascade router, playbook deprecation and merging, experiment promotion to a
static-overrides file, and more.

## Why it matters

Goal `tooling`. Dead public API is most of what makes roko-dreams, roko-daimon and roko-learn hard to read, and it
keeps CLAUDE.md rule 2's "built but never connected" pattern alive. Round 3 deleted whole modules (dreams' phase-2
modules, three oracles); this item takes the rows left inside live modules.

## Where

The audit's Appendix A rows for `crates/roko-{dreams,learn,neuro,daimon,conductor}/src/`, the `pub use` lists that
re-export them (each crate's `lib.rs`, `knowledge_store/mod.rs`, `runtime_feedback/mod.rs`), the items they leave
dead, and the docs that name them (`docs/v3` chapters 08 to 11, 23, 30 and 36 and their depth pages, the dreams and
daimon READMEs).

## Current state

Each row was re-checked at b983bde81 with `rg -n -w '<name>' crates apps tests chain` (comments, `pub use` lines and
`mod` lines aside) and against the held work items (`rg -l '^hold = ' work/items`, then the names and files). Round 3
had already deleted 81 of the rows: the dreams `phase2` items (nine whole modules, and the listed items of
`advanced.rs` and `evolution.rs`), roko-learn's `oracles/{chain,witness}.rs`, `budget.rs`, `retrieval_outcome.rs`,
`heuristics::Calibrator` and `costs_log::fsync_enabled`, roko-conductor's `adapter.rs` and roko-daimon's
`blend_with_contrarian`.

## Plan

Delete the rows that are still dead, one commit per crate; then rerun the scan per crate and delete the next layer
(items only the deleted ones used, and helpers rustc now reports unused), with their tests where only they used
them. Keep: rows another round-4 worker's files hold, parked-feature code, items a held item plans to use, and items
only tests use (Appendix B is out of scope).

## Done when

The `[[verify]]` passes: the distinctive names are gone from the five crates, and the five crates' test suites pass.
`rcargo check --workspace --all-targets` has no warnings, the parked-feature checks CI runs pass, and the docs name
no deleted item as live.

## Notes

- Kept on purpose: `roko_dreams::save_dream_routing_advice` and `DreamRunner::rotate_dream_reports` (the dream
  runner's writers, work/r4-io-dreams); `CostTable::refresh_from_config` (the cost table, work/r4-acp-pricing);
  `CascadeRouter::select_tier_with_active_inference` and `BeliefState::belief_mut` (parked `active-inference`);
  `DreamRunner::with_model_caller` (round 3's tests now use it).
- `DaimonState`'s `crate_trackers`, `crate_confidence_map`, `error_patterns`, `fatigue_detector`, `borrowed_affect`,
  `novelty_filter` and `contrarian_tracker` stay as persisted fields of `.roko/daimon/affect.json` with nothing
  writing them; removing them (and their types) is a later choice.
- The audit's method cannot see a type referenced only from its own `impl` blocks. Ten more such types in these
  crates are dead and not part of this item: `DreamsEngine`, `PlanCompletionTriggerPolicy` (dreams),
  `EpisodeImportance`, `heuristics::{Claim, ReplicationLedger}` (learn), `ContextAssemblyWeights` (neuro),
  `RetrievalWeights`, `TierBias`, `DimensionWeights`, `SomaticField` (daimon).

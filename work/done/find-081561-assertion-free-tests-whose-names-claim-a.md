+++
id = "find-081561"
kind = "finding"
title = "Assertion-free tests whose names claim a result in roko-compose, roko-core, roko-agent and roko-fs (foraging bias, the Hermes default command, the reaper, process groups)"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-compose", "roko-core", "roko-agent/process", "roko-fs"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "3afc4d5cc"
source = "audit test-quality TQ-07 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-07"
anchors = ["crates/roko-compose/src/foraging.rs::active_inference_bias_lowers_visit_threshold", "crates/roko-core/src/config/schema.rs::cli_provider_command", "crates/roko-agent/src/process/group.rs", "crates/roko-agent/src/process/registry.rs", "crates/roko-agent/src/process/stderr.rs::very_long_line_is_not_snippet", "crates/roko-fs/src/cold_substrate.rs::name_is_correct"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'let _ = (killed|high_bias|cfg\\.is_provider_available)' crates/ && grep -rqw 'fn cli_provider_command' crates/roko-core/src/ && cargo test -p roko-core --lib provider_available_hermes_default_command && cargo test -p roko-compose --lib active_inference_bias_lowers_visit_threshold && cargo test -p roko-agent --lib -- process::group process::stderr && cargo test -p roko-fs --lib name_is_correct"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T20:05:07Z"
commit = "1da86fe70"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "foraging active_inference_bias_lowers_visit_threshold asserts rejection without bias and a visit at full bias; runtime_event no_higher_layer_types_in_envelope deleted; schema cli_provider_command (split out of is_provider_available_with_env, same answers) and provider_available_hermes_default_command asserts hermes for no, empty or blank command; registry reap_orphaned_children_returns_zero_when_empty deleted (covered by reaper_leaves_attached_children_alone; a global-registry assert would race kill_tree); process::group tests assert no descendants, group leadership via getpgid, and an empty signal list for a waited child; stderr very_long_line_is_not_snippet and cold_substrate name_is_correct assert their claims. Red first: each of the seven breaks failed its test. Verify static part passes; lib tests roko-core 1918, roko-compose 144, roko-agent 2091, roko-fs 154 passed, 0 failed."
+++

## Problem

Assertion-free tests whose names claim a result:

- `active_inference_bias_lowers_visit_threshold` (`crates/roko-compose/src/foraging.rs`):
  `if !no_bias.should_visit(&source) { let _ = high_bias.should_visit(&source); }`.
- `no_higher_layer_types_in_envelope` (`crates/roko-core/src/runtime_event.rs`): "if this test compiles, the layer
  boundary is intact", which cargo's dependency direction already enforces; it built one value.
- `provider_available_hermes_default_command` (`crates/roko-core/src/config/schema.rs`): "just verify it doesn't
  panic", `let _ = cfg.is_provider_available(&provider);`.
- `reap_orphaned_children_returns_zero_when_empty` (`crates/roko-agent/src/process/registry.rs`): `let _ = killed;`.
- `collect_descendants_no_children`, `set_process_group_does_not_panic`, `kill_process_group_with_no_child_pid`
  (`crates/roko-agent/src/process/group.rs`): the last never built a child.
- Found by the same scan: `very_long_line_is_not_snippet` (`crates/roko-agent/src/process/stderr.rs`, "just verify
  it doesn't panic") and `name_is_correct` (`crates/roko-fs/src/cold_substrate.rs`, which built a
  `SubstrateMigrator` and never asked a name).

## Why it matters

Each name promises a property no line checks; a reader trusts the name.

## Where

The files above. `crates/roko-core/src/config/schema.rs::cli_provider_command` is new: the command a CLI provider's
availability looks for, split out of `is_provider_available_with_env` so a test can check it without `PATH`.

## Current state

Audit finding TQ-07 (`tmp/refactor-2026-12-09/r4/audit/test-quality.md`), confirmed at c95f4bfc7.

## Plan

- foraging: numbers where the threshold rejects the source without bias and halves to accept it with full bias;
  assert both.
- runtime_event: delete.
- schema: assert `cli_provider_command` gives `hermes` for no, empty or blank command, the trimmed command otherwise,
  and none for an API provider.
- registry: delete; `reaper_leaves_attached_children_alone` covers an empty reap, and asserting
  `reap_orphaned_children() == 0` on the process-wide registry would race `kill_tree`, which registers a killed
  tree's descendants while other tests run.
- group: a childless process has no descendants; a child spawned after `set_process_group` leads its own group
  (`getpgid`); a waited child has no PID and signalling its group signals nothing.
- stderr: a comment line over 180 characters is no snippet while a short one is.
- cold_substrate: the store's `ColdStore::name()` is `archive_cold_substrate`.

## Done when

Each listed test asserts what its name says or is gone; the `[[verify]]` passes.

## Notes

Left as they are, honest "does not panic/hang" tests outside the crates touched here: roko-learn's
`event_bus_publish_with_no_subscribers_does_not_error`, roko-runtime's
`cancelled_future_resolves_immediately_if_already_cancelled`, `emit_does_not_block_when_channel_saturated` and
`factorized_belief_marginal_queries_work`.

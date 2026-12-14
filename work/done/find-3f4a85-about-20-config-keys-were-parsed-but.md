+++
id = "find-3f4a85"
kind = "finding"
title = "About 20 config keys were parsed but never read, including the whole [resources] GC and cleanup policy, role routing_overrides and the routing weights' knowledge_bias"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-core/config"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "f745cea90"
source = "audit core CORE-15 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD1 (core)"
anchors = ["crates/roko-core/src/config/loader.rs::REMOVED_CONFIG_KEYS", "crates/roko-core/src/config/schema.rs::ResourcesConfig", "crates/roko-core/src/config/agent.rs::RoleOverride", "roko.toml"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["gap-17e67c", "gap-01fb50", "bug-fce0a7", "gap-52df4c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn unread_keys_removed_from_the_schema_still_load_and_are_reported' crates/roko-core/src/config/loader.rs && ! grep -qE '^(gc_on_plan_start|knowledge_wave_context|auto_fix_model|default_template) =' roko.toml && cargo test -p roko-core --lib config::loader::tests::unread_keys_removed_from_the_schema_still_load_and_are_reported"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:57:44Z"
commit = "f745cea90"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "f745cea90 and cb0de2660 on work/refactor-core. Deleted 21 config fields nothing read (the [resources] GC and cleanup block with per_plan_disk_budget_mb, agent.roles.*.routing_overrides, routing.weights knowledge_bias and provider_pass_rate_weight, pipeline.default_template, conductor.auto_fix_model, two conductor watcher keys, three [learning] knobs, prompt.vcg_warmup_observations) with their defaults and preset values; each is in REMOVED_CONFIG_KEYS, which now takes a * segment, and validation walks a one-field table whose one key is removed (cb0de2660). The new test unread_keys_removed_from_the_schema_still_load_and_are_reported passes: a strict parse of a config setting every removed key loads, and validation reports exactly those keys as removed. roko.toml and docs/v2/19-CONFIG.md updated; gap-17e67c noted. Branch checks: clippy --workspace -D warnings and clippy -p roko-serve --features groups pass; test --workspace --no-fail-fast passed 17104 tests with one failure, the new CORE-15 test, fixed in cb0de2660 (roko-core lib then 1990 of 1990)."
+++

## Problem

A scan of every `pub` config field against `.field` reads in non-test code found keys that `roko.toml` accepts and
`roko config validate` passes but nothing reads, so setting them does nothing and says nothing:

- `[resources]`: `per_plan_disk_budget_mb`, `max_plan_disk_mb`, `gc_on_plan_start`, `gc_on_plan_end`,
  `gc_on_failure`, `target_cleanup_enabled`, `worktree_cleanup_on_complete`, `worktree_cleanup_on_failure`,
  `auto_cleanup_on_complete` (the whole GC and cleanup policy block; an operator who set
  `worktree_cleanup_on_failure = false` to keep a failed worktree got no effect).
- `agent.roles.<role>.routing_overrides` (`force_backend`, `force_tier`), documented as consulted by dispatch.
- `routing.weights.knowledge_bias` and `provider_pass_rate_weight`, at the top level and per tier.
- `pipeline.default_template` (a workflow template for the retired workflow engine, #276).
- `conductor.auto_fix_model`, `conductor.watchers.cost_overrun.warn_usd`,
  `conductor.watchers.ghost_turn.min_output_tokens`.
- `learning.knowledge_wave_context`, `learning.file_intel_max_entries`, `learning.warning_max_entries`.
- `prompt.vcg_warmup_observations` (already documented as ignored, kept only so configs still load).

## Why it matters

An inert key misleads the operator who sets it, inflates the config fingerprint and the docs, and keeps defaults and
presets alive for nothing.

## Where

`crates/roko-core/src/config/` (`schema.rs`, `agent.rs`, `learning.rs`, `routing.rs`, `gates.rs`, `presets.rs`) and
`loader.rs`'s `REMOVED_CONFIG_KEYS`; the repository's `roko.toml`; `docs/v2/19-CONFIG.md`.

## Current state

The fields, their defaults and preset values are deleted. Each key is in `REMOVED_CONFIG_KEYS`, so an old roko.toml
still loads (a strict `RokoConfig::from_toml` too) with a "was removed" warning, and `roko config set` refuses it with
the reason. `REMOVED_CONFIG_KEYS` entries may use a `*` segment (a role name, a routing tier), which the drop,
validation and `config set` paths all honour. The repository's roko.toml and the config docs no longer set or list
them.

Kept on purpose: `learning.dreams.trigger_on_plan_complete` (gap-01fb50 recommends keeping it with a warning),
the four `[learning.knowledge]` tier thresholds (bug-fce0a7: the lead decided to wire them),
`resources.worktree_max_age_secs` (gap-52df4c prefers wiring it), `audit.show_failing_hidden_tests` (spec S05 §4.4;
its burn mechanism exists in roko-gate), the showcase caps (held, gap-05c4c0 / CORE-16), and the relay, chain and
channels keys (parked features). The hot-reload request and platform identity fields the scan also listed are DTO
fields, not keys.

## Plan

As above.

## Done when

The `[[verify]]` passes: a config that sets every removed key loads and reports each one as removed.

## Notes

Config fingerprints change once for configs that set any of these keys.

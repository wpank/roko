+++
id = "bug-7ae4af"
kind = "bug"
title = "roko-core config tests set HOME and ROKO__ variables under TEST_ENV_LOCK while thirteen others loaded the global config and the environment without it, and read the person's own ~/.roko/config.toml"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["roko-core/config"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "b27e91d68"
source = "audit flaky-tests FLK-02 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/flaky-tests.md#FLK-02"
anchors = ["crates/roko-core/src/config/loader.rs::global_config_path_with", "crates/roko-core/src/config/loader.rs::merge_global_file_into", "crates/roko-core/src/config/loader.rs::isolated_load_options", "crates/roko-core/src/config/cache.rs::ConfigCache", "crates/roko-core/src/config/hot_reload.rs::try_reload_with", "crates/roko-core/tests/config_loader_integration.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rnE 'set_var\\(\"HOME\"|remove_var\\(\"HOME\"' crates/roko-core && grep -q 'fn global_config_path_with' crates/roko-core/src/config/loader.rs && grep -q 'fn isolated_load_options' crates/roko-core/src/config/loader.rs && ! grep -n 'LoadOptions::default()' crates/roko-core/tests/config_loader_integration.rs && cargo test -p roko-core --lib config -- --test-threads 16 && cargo test -p roko-core --test config_loader_integration -- --test-threads 16"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T14:06:20Z"
commit = "31316af96"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "31316af96: global_config_path_with(var) and merge_global_file_into(config, path) are the pure cores of global_config_path and merge_global_into, and the three HOME tests call them with a temp home, so no roko-core test sets HOME or USERPROFILE (grep finds none). Every config test that does not test the global merge or an env layer loads with isolated_load_options() (the integration file with isolated()); ConfigCache and try_reload take their options through private watched, unwatched and try_reload_with, which new, new_static and try_reload call with LoadOptions::default(), so production loads are unchanged; the three tests that set a variable keep TEST_ENV_LOCK and are now the only loads with an env layer on. Red first: main with an invalid ~/.roko/config.toml in the rcargo scratch HOME: 9 of 450 config lib tests and 4 of 19 config_loader_integration tests fail. This change with the same file: 30 of 30 runs of the 450 config lib tests and 10 of 10 runs of the 19 integration tests pass at 16 threads; on the final build without the file, 10 of 10 more. Suites under rcargo for the seven touched crates: 10945 passed, 0 failed, 60 ignored; clippy -D warnings clean; nightly fmt."
+++

## Problem

roko-core's config tests changed `HOME` and `ROKO__*` with `std::env::set_var` under `TEST_ENV_LOCK`, while other
config tests loaded with the global merge and the env layers on and did not take the lock:

- `global_config_path_returns_none_when_home_unset` removed `HOME` and `USERPROFILE`;
  `merge_global_into_returns_err_on_invalid_toml` pointed `HOME` at a temp dir whose `.roko/config.toml` is invalid
  TOML; `validated_loader_records_hierarchical_env_provenance` set `ROKO__AGENT__DEFAULT_MODEL`.
- Thirteen tests loaded with `LoadOptions::default()` (or `merge_global: true`) without the lock:
  `load_unified_reads_roko_toml`, `load_validated_rejects_orphaned_models_as_invariant_error`,
  `project_roko_toml_loads_successfully`, `strict_rejects_dangerously_skip_permissions`, the four `ConfigCache`
  tests (three took the lock, `force_reload_updates_config` did not), the two `try_reload` tests, and four
  integration tests in `tests/config_loader_integration.rs`.

Two failures followed. A race: while the invalid-`HOME` test held the lock, an unlocked load merged that invalid
file and failed with `GlobalConfigParse`; a `ROKO__*` variable set by a locked test leaked into an unlocked load.
And machine dependence: the unlocked tests read the person's own `~/.roko/config.toml`, which `roko config set`
writes by default. With an invalid one in a scratch `HOME`, 13 of them fail on main (9 lib, 4 integration), and
never on CI, which has no `~/.roko`. The SAFETY comments said "test is single-threaded; no other thread reads this
env var", which libtest makes false.

## Why it matters

A nondeterministic failure in the most-used crate's config tests, and a failure on exactly the machines where roko
is developed. CONTRIBUTING.md already says a test never reads the person's `~/.roko`.

## Where

- `crates/roko-core/src/config/loader.rs`: `global_config_path` / `global_config_path_with`, `merge_global_into` /
  `merge_global_file_into`, `TEST_ENV_LOCK`, `isolated_load_options`, and the tests above.
- `crates/roko-core/src/config/cache.rs::ConfigCache` (`watched`, `unwatched`, `force_reload`).
- `crates/roko-core/src/config/hot_reload.rs::try_reload` / `try_reload_with`.
- `crates/roko-core/src/config/mod.rs` (`load_config_tests`), `crates/roko-core/tests/config_loader_integration.rs`.

## Current state

Fixed on branch `work/r3-flakes-env`:

1. Pure cores: `global_config_path_with(var)` takes the variables as a function and `merge_global_file_into(config,
   path)` takes the path; the public functions pass roko's environment. The three `HOME` tests call the cores with
   a temp home, so no test sets `HOME` or `USERPROFILE`.
2. Every test that does not test the global merge or an env layer loads with `isolated_load_options()` (no global
   merge, no env layers; one `cfg(test)` helper next to `TEST_ENV_LOCK`, and `isolated()` in the integration file).
   `ConfigCache` and `try_reload` take their load options through private `watched`/`unwatched`/`try_reload_with`,
   which the public `new`, `new_static` and `try_reload` call with `LoadOptions::default()`, so production loads
   are unchanged; a cache that does not merge the global config no longer watches it.
3. The tests that set a variable (`ROKO__AGENT__DEFAULT_MODEL`, `ROKO__SERVE__AUTH__API_KEY`, `${VAR}` references)
   keep `TEST_ENV_LOCK`; they are the only loads with an env layer on, so the lock now orders every reader. Their
   SAFETY comments say so. The `ConfigCache` tests no longer take the lock.

## Plan

As above (the audit's steps 1, 2 and 4; for step 3 the lock, as the audit allows, since every env-layer load now
takes it).

## Done when

No `set_var("HOME"…)`/`remove_var("HOME"…)` in roko-core; the config tests pass at 16 threads repeatedly; and with
an invalid `~/.roko/config.toml` in a scratch `HOME` they all pass (13 fail on main). The `[[verify]]` runs the
static checks and the suites at 16 threads.

## Notes

Found by the round-3 flakiness audit (FLK-02), which named five unlocked tests; re-checking found thirteen (the
`ConfigCache`, `try_reload` and integration tests too). `config/routing.rs`'s `ladder_survives_a_config_load`, one
of the five, already loaded with the merge and env layers off. roko-acp's `ROKO_ACP_CASCADE_SELECT` has the same
shape (set under a local lock, read by unlocked tests; lower risk, it matters only when a cascade-router file
exists) and is not covered here. No unit test now runs a full load with `merge_global: true` and a controlled home;
`merge_global_config_into` keeps its own tests.

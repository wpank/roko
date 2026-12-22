+++
id = "bug-6f70e8"
kind = "bug"
title = "roko-serve's and roko-cli's tests leave temp workspaces in TMPDIR: writes that land after a test dropped its TempDir (about 90 provider-health.json.lock in roko-serve, costs.jsonl in roko-cli), as bug-0e081d's did in roko-acp"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-serve", "roko-cli", "roko-learn"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "9b42ba40d"
source = "W2's TMPDIR probe of main e440a3d02's 241 test binaries (refactor round, 2026-12-09)"
discovered_from = "agent:W2 (refactor round 2026-12-09), while fixing bug-0e081d"
anchors = ["crates/roko-learn/src/provider_health.rs::ProviderHealthRegistry", "crates/roko-serve/src/service_factory.rs", "crates/roko-neuro/src/episode_completion.rs::DistillationSpend"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-0e081d", "bug-234204"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_registry_that_recorded_nothing_writes_nothing' crates/roko-learn/src && grep -q 'background_writes::settled(temp.path())' crates/roko-cli/src/graph_task_dispatch/budget.rs && cargo test -p roko-learn --lib a_registry_that_recorded_nothing_writes_nothing && cargo test -p roko-serve --test plan_authoring && d=$(mktemp -d) && TMPDIR=$d cargo test -p roko-serve --test plan_authoring && [ -z \"$(ls -A \"$d\")\" ]"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T18:10:12Z"
commit = "e616ffc96"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-16T15:15:48Z"
forced = false
evidence = "b967b68b4 and e616ffc96, with work/r2-serve 28fbd9f25. The ~90 provider-health.json.lock dirs were ProviderHealthRegistry saves on drop of registries that recorded nothing; since b967b68b4 a save writes only the outcomes recorded since the last one, so they are gone (a_registry_that_recorded_nothing_writes_nothing). roko-cli lib costs.jsonl came from five graph_task_dispatch::budget tests dropping their TempDir while a background_writes cost row was pending (not the distillation); they wait for background_writes::settled. roko-serve routes::middleware full_auth_app dropped its TempDir before the request wrote api-keys.json; the router now holds it. A probe with an empty TMPDIR per binary: every roko-serve integration test binary and roko-cli lib leave nothing (roko-cli lib only the by-design roko-check-gh dir); roko-serve lib leaves only what files deleted on work/r2-serve write (routes::templates, routes::gateway) and the two routes::plans generation tests that work/r2-serve 28fbd9f25 makes wait for their operation task."
+++

## Problem

roko-serve's and roko-cli's tests leave temp workspaces behind in TMPDIR: a write lands after the test has dropped
its `TempDir`, creates the deleted directory again, or races its removal so that some of it stays. A run of main
e440a3d02's test binaries, each with an empty TMPDIR of its own, left:

- roko-serve lib: about 90 `.tmpXXXX/.roko/learn/provider-health.json.lock`, some with `.roko/events.jsonl`,
  `.roko/state/operations.jsonl`, `.roko/api-keys.json` or `.roko/templates/*.toml` beside it;
- roko-serve integration tests (`api_integration`, `job_lifecycle`, `job_runner_integration`, `plan_authoring`,
  `plan_execute`, `plan_revision`, `plan_run_set`): the same `provider-health.json.lock` directories;
- roko-cli lib: two `.tmpXXXX/.roko/learn/costs.jsonl`.

This is bug-0e081d's class (roko-acp's prompt returned before its learning writes landed) in two more crates.

## Why it matters

Goal tooling. Every test run leaves roko workspaces in TMPDIR, and it shows writes that outlive the thing that
started them: a caller that drops a workspace cannot rely on its state having settled.

## Where

- `ProviderHealthRegistry`'s `Drop` flushes a snapshot from its save worker (`save_snapshot` creates the
  `provider-health.json.lock`). A registry held by serve's state outlives a test whose `TempDir` drops first, or is
  dropped with the runtime after the test body ended.
- roko-cli's `.roko/learn/costs.jsonl` matches `DistillationSpend::record`, the spend of a detached episode
  distillation (`spawn_recorded_episode_distillation`) that runs after the test returned.

## Plan

1. Bisect each binary with an empty TMPDIR per module, then per test (`--exact`), to name the tests.
2. Per writer: make the test drop the state that owns the registry before its `TempDir`, or have the production
   owner flush and stop before it returns, as roko-acp's prompt now awaits its writes (bug-0e081d).

## Done when

Each binary above, run with an empty TMPDIR, leaves nothing there.

## Notes

2026-12-16 (R2-8, refactor round 2): fixed; the TMPDIR probe of 7af3bd6a6 and of the fix ran every test binary with an
empty TMPDIR each, and bisected what was left.

- roko-serve: the `provider-health.json.lock` directories (96 in the lib's run, and those of the integration tests)
  were `ProviderHealthRegistry`'s save on drop, which wrote a registry that had recorded nothing after the test's
  `TempDir` was gone. With bug-c3c2dc's change a save writes only the outcomes recorded since the last one, so a
  registry that recorded nothing writes nothing (`a_registry_that_recorded_nothing_writes_nothing`). Every
  integration test named above now leaves nothing.
- roko-cli lib's `.roko/learn/costs.jsonl`: not the episode distillation the item guessed, but
  `graph_task_dispatch::budget`'s tests (`no_budget_and_a_zero_daily_ceiling_let_a_spent_day_dispatch`,
  `plan_ceiling_refuses_an_unpriced_call`, and three with the same race) dropping their `TempDir` while an admitted
  call's cost row, a `background_writes::spawn` write, was pending. They wait for `background_writes::settled` first,
  as the other dispatch tests do.
- The rest of roko-serve lib's leftovers: `routes::middleware`'s `full_auth_app` dropped its `TempDir` before the
  test made its request, so the key registry's use record created it again (`api-keys.json`); the router now holds
  it. `feedback::tests` wrote `temp_dir()/roko-feedback-<uuid>` (now `tempdir()`, bug-d5cddf). The two
  `routes::plans` plan-generation tests are fixed on work/r2-serve (28fbd9f25); `routes::research` and
  `routes::templates`, the last ones, are deleted there.

After the fix (with work/r2-serve's), roko-cli lib leaves only the per-process `roko-check-gh-<pid>-…` directory of
`child_env::check_gh_config_dir`, which is by design (bug-234204's notes).

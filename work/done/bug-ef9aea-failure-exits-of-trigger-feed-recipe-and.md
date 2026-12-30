+++
id = "bug-ef9aea"
kind = "bug"
title = "Failure exits of trigger, feed, recipe and queue validate, login --check, replay and others printed nothing: their only message went to tracing, and one named a command that does not exist (CLI-09)"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["roko-cli"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "52a6d0cf8"
source = "audit cli-consistency CLI-09 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-09"
anchors = ["crates/roko-cli/src/cli_output.rs::CommandFailure", "crates/roko-cli/src/commands/trigger.rs::cmd_fire", "crates/roko-cli/src/commands/feed.rs::serve_not_running", "crates/roko-cli/src/commands/auth.rs::cmd_login"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'roko trigger enable' crates/roko-cli/src && grep -qw 'fn no_failure_exit_is_reported_only_to_tracing' crates/roko-cli/src/cli_output.rs && grep -qw 'fn silent_failures_say_what_failed' crates/roko-cli/tests/cli_failures.rs && cargo test -p roko-cli --lib cli_output::tests::no_failure_exit_is_reported_only_to_tracing && cargo test -p roko-cli --test cli_failures"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T19:31:08Z"
commit = "52a6d0cf8"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "Every CLI-09 site returns a CommandFailure that main reports through roko_cli::cli_output::report_error (error and hint on stderr, plus one JSON document on stdout under --json): trigger show/fire/history/create, feed, login --check, recipe and queue validate, graph run --quiet (names the failed node), plan list --waves and plan validate --dag (plans_dag), plan generate --from-notes, setup --yes, the piped stdin, replay, plan run pre-run validation (validate_before_run, spec_gate_before_run), job; the ACP runtime failure goes to stderr. The disabled-trigger hint names .roko/triggers/NAME.toml and enabled = true; no roko trigger enable remains. Red first: a characterization script found 18 commands at c95f4bfc7 exiting non-zero with empty stdout and stderr; on the branch each prints its failure with the exit code exit_codes.rs gives it. The source lint cli_output::tests::no_failure_exit_is_reported_only_to_tracing passes (its Python port flags 25 sites on main). tests/cli_failures.rs 6 passed; full roko-cli suite 4446 passed, 0 failed, 23 ignored; clippy -p roko-cli -D warnings clean; nightly fmt."
+++

## Problem

In a default shell (no `-v`, `ROKO_LOG` or `RUST_LOG`) tracing writes only `.roko/roko.log.<date>`, so a failure
exit whose only message is a `tracing::warn!` or `error!` looks like a silent exit 1. Run against local main
(c95f4bfc7) with a fenced environment, these exited non-zero with empty stdout and stderr: `roko trigger
show|fire|history` of a missing trigger, `trigger create` of an existing one, `trigger fire` of a disabled one,
`recipe validate` and `plan queue validate` of an invalid input, `login --api-key --check` without a credential,
`feed status|health|start|stop|discover` without roko serve, `graph run --quiet` of a failing graph, `plan list
--waves` with a cycle among the plans, `plan generate --from-notes` without notes, `printf '' | roko`, and `replay
<hash>` of a hash not in the log. `plan validate --dag` printed "No problems in 2 plans" and then exited 1 on the
same cycle, silently. `setup --yes` without a provider, `plan run`'s pre-run validation when it cannot read the
plans, and `roko acp` when its runtime cannot be built (before tracing exists) had the same shape. The disabled
trigger's message named `roko trigger enable`, a command that does not exist.

## Why it matters

A check that says nothing when it fails cannot be told from a crash; a person re-runs it with `-v` only if they
know the convention, and an agent driving roko has nothing to act on. `roko login --check` is the check the README
tells people to run.

## Where

- `crates/roko-cli/src/cli_output.rs`: `CommandFailure` (message, hint, code, details, exit code) and
  `report_error`, the one place a failure reaches the terminal; `main` calls it on every error a command returns.
- The converted sites: `commands/trigger.rs`, `feed.rs`, `auth.rs`, `recipe.rs`, `graph.rs`, `plan.rs` (`plan list
  --waves`, `plan generate --from-notes`, `plan queue validate`, `plan validate --dag`, `validate_before_run`,
  `spec_gate_before_run`), `setup.rs`, `util.rs` (`cmd_pipe`), `replay.rs` (with `crates/roko-cli/src/replay.rs`'s
  `From<ReplayError> for CommandFailure`), `acp.rs`.

## Current state

Fixed on branch `work/r4-cli-errors`: each site returns a `CommandFailure` (or prints its validator report), which
`main` prints as `error: …` plus `hint: …` on stderr and, under `--json`, as one error document on stdout. The
disabled-trigger hint names the binding file to edit (`set enabled = true in .roko/triggers/<name>.toml`). A
roko serve that does not answer is outside the request (exit 2); the rest exit 1. `feed list` stays a view: no
serve means no feeds, said in text and as `"serve_running": false` under `--json`, exit 0.

## Plan

Done as above. A source lint (`cli_output::tests::no_failure_exit_is_reported_only_to_tracing`) fails on a new
branch in `src/commands/` that logs to tracing, prints nothing and exits non-zero.

## Done when

The `[[verify]]` passes: no `roko trigger enable` in the sources, the lint passes, and `tests/cli_failures.rs` shows
each formerly silent command saying what failed, on stderr, with the right exit code.

## Notes

- Two sites belong to other round-4 branches and are listed in the lint's `CHANGED_ELSEWHERE`: `plan status`
  without a run (CLI-02, r4-cli-status, which makes it a view) and `show --follow` (CLI-06, r4-cli-misc). Delete
  each entry once it matches nothing.
- Audit: `tmp/refactor-2026-12-09/r4/audit/cli-consistency.md` CLI-09.

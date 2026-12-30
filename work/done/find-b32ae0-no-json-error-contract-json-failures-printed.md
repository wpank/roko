+++
id = "find-b32ae0"
kind = "finding"
title = "No JSON error contract: --json failures printed text with exit 2, or one of several hand-built {\"error\": ...} shapes (CLI-07)"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "52a6d0cf8"
source = "audit cli-consistency CLI-07 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-07"
anchors = ["crates/roko-cli/src/cli_output.rs::report_error", "crates/roko-cli/src/main.rs::main", "crates/roko-cli/src/exit_codes.rs", "crates/roko-cli/src/commands/job.rs::job_execute_locally"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-ef9aea"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'cli_output::report_error(&error, json)' crates/roko-cli/src/main.rs && ! grep -rqE '\"error\": *(\"lease_held\"|\"active_cancellation|\"roko serve is not running\"|format!\\(\"(trigger|feed))' crates/roko-cli/src/commands && grep -qw 'fn any_error_under_json_is_a_document' crates/roko-cli/tests/cli_failures.rs && cargo test -p roko-cli --lib cli_output::tests && cargo test -p roko-cli --test cli_failures any_error_under_json_is_a_document"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T19:31:18Z"
commit = "52a6d0cf8"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "main error path calls roko_cli::cli_output::report_error: error and hint on stderr, and under --json one {error, hint, code, details} document on stdout (the last three when set); a CommandFailure exits 1, or 2 from CommandFailure::system, and any other error exits 2, as exit_codes.rs and docs/v3/28-CLI.md Exit codes now document. The hand-built shapes in trigger, feed, job (a held lease is a refusal, exit 1, code lease_held; a failed run is one document with its fail receipt in details), replay (From ReplayError for CommandFailure replaces to_json and to_text) and plan status missing tasks.toml go through it; roko serve --detach/status/stop/restart keep their ok/error contract, which the Hermes plugin reads (its _last_json skips a document without ok, and onboard reads the stderr error line, which stays). error_hint moved to cli_output with its tests. tests/cli_failures.rs any_error_under_json_is_a_document passes; cli_output unit tests pass; full roko-cli suite 4446 passed, 0 failed. Remainders filed: find-958289 (EXIT_AGENT_FAILURE, run_cmd.rs is r4-cli-consent this wave), find-d93b6c (lookups that still exit 2)."
+++

## Problem

`roko` had no JSON error contract. `main` turned every error a command returned into `error: <msg>` on stderr and
exit 2, the "system error" code, so under `--json` a script got nothing on stdout, even for a typo
(`roko --json diagnose no-such-plan`). The commands that did print a JSON error built it by hand, in three shapes:
`{"error": "<message>"}` (trigger, feed, plan status), `{"error": "<message>", "hint": …}` (`plan status <dir>`
without a `tasks.toml`), and `{"job_id", "error": "<code>", "message", …}` (`job execute` with a held lease, which
also exited 0, and `job cancel` of an active job); `replay` printed a fourth,
`{"error": {"code", "message", "hash", "referenced_by"}}`. `job execute` printed its fail receipt as JSON and then
returned the error.

## Why it matters

An agent or script driving roko with `--json` had to special-case each command to learn what went wrong, and exit 2
meant "infrastructure" for plain bad input, so retry logic keyed on it retried typos.

## Where

- `crates/roko-cli/src/cli_output.rs`: `CommandFailure`, `report_error` and the error document; `error_hint`,
  moved there from `main.rs` with its tests.
- `crates/roko-cli/src/main.rs`: `main`'s error path calls `report_error(&error, cli.json)`; `run_command` returns a
  runtime that cannot be built as an error instead of a silent exit.
- `crates/roko-cli/src/exit_codes.rs`: what 0, 1 and 2 mean.
- The hand-built sites in `commands/trigger.rs`, `feed.rs`, `job.rs`, `replay.rs` and `plan.rs`
  (`report_missing_tasks_toml`).

## Current state

Fixed on branch `work/r4-cli-errors`. Under `--json` every failure is one line on stdout,
`{"error": "<message>", "hint": …, "code": …, "details": …}` (the last three only when set), and the text stays on
stderr (the Hermes plugin reads stderr's `error:` line when `config preset chat-host --json` refuses). Exit codes
mean what `exit_codes.rs` says: a `CommandFailure` exits 1 (the answer is no, what was asked about is not there, or a
refusal) or 2 (`CommandFailure::system`: something outside the request); any other error exits 2. `job execute` with
a held lease is a refusal now (exit 1, code `lease_held`), and a failed job run is one document with its fail
receipt in `details`. `roko serve --detach|status|stop|restart --json` keep `{"ok": false, "error": {…}}`: the
Hermes plugin reads it, and its `_last_json` ignores a document without `ok`.

## Plan

Done as above. Not done here: deleting `EXIT_AGENT_FAILURE` (run_cmd.rs is another round-4 worker's file) and moving
the lookup errors that still exit 2 as plain errors onto `CommandFailure` (filed separately).

## Done when

The `[[verify]]` passes: `main` reports through `report_error`, the old hand-built shapes are gone from
`src/commands/`, and `tests/cli_failures.rs` sees an unclassified error under `--json` as the document, exit 2.

## Notes

Audit: `tmp/refactor-2026-12-09/r4/audit/cli-consistency.md` CLI-07. The `plan status` no-run branch (plan.rs) is
r4-cli-status's (CLI-02); its JSON keeps the `{"error"}` key until that branch makes it a view.

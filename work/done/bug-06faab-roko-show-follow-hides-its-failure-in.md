+++
id = "bug-06faab"
kind = "bug"
title = "roko show --follow hides its failure in the log, hard-codes localhost:6677, sends no credentials, and drops the subject, --since and --json"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/show"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "d83e1c70a"
source = "round 4 CLI audit, finding CLI-06 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-06"
anchors = ["crates/roko-cli/src/commands/show.rs::ShowArgs", "crates/roko-cli/src/runner/sse_stream.rs::SseStreamClient"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'default_value = \"http://localhost:6677\"' crates/roko-cli/src/commands/show.rs && grep -rqw 'fn follow_refuses_what_it_would_drop' crates/roko-cli/src && grep -rqw 'fn refused_credentials_end_the_stream_with_an_error' crates/roko-cli/src && cargo test -p roko-cli --bin roko follow_ && cargo test -p roko-cli --lib sse_stream"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:59:26Z"
commit = "0de353d2b"
forced = false
evidence = "0de353d2b (docs in d83e1c70a): show --follow streams --serve-url, else the workspace serve (discover_workspace_server), else DEFAULT_SERVE_URL; it sends workspace_credentials to the workspace serve and only the resolved API key elsewhere, so the launch token never leaves; SseStreamClient tries the next credential on 401 or 403 and fails without retrying a refusal; failures are the command error main prints with its hint; --json prints one JSON line per event; --follow and --dashboard refuse a subject and --since, --serve-url needs --follow. follow_refuses_what_it_would_drop (red before) and follow_sends_the_launch_token_only_to_the_workspace_serve (bin), refused_credentials_end_the_stream_with_an_error, an_unreachable_serve_is_an_error_naming_it and json_mode_prints_each_event_as_one_line (lib) pass."
+++

## Problem

`roko show --follow` streamed `/api/events` from a hard-coded `http://localhost:6677` (the `--serve-url` default
literal in `ShowArgs`), sent no credentials (`SseStreamClient` set no `Authorization`), and when it failed it logged
the reason with `tracing::error!` and exited 1: with no serve running, the terminal showed only "Streaming events
from …" and then nothing. A serve that `roko serve --detach` moved to another port was never found, a serve with auth
on (the default: it writes a launch token) refused every request, and `roko show costs --follow`,
`roko show --follow --since 1d` and `roko show --follow --json` silently dropped the subject, `--since` and `--json`
(as `--dashboard` dropped them).

## Why it matters

The one "watch live" entry point failed silently in the common cases.

## Where

`crates/roko-cli/src/commands/show.rs` (`ShowArgs`, `cmd_show`), `crates/roko-cli/src/runner/sse_stream.rs`
(`SseStreamClient`), `crates/roko-cli/src/serve_client.rs` (`discover_workspace_server`, `workspace_credentials`).

## Plan

Default to the workspace's own serve (`discover_workspace_server`, the lookup `roko serve status` uses), else
`DEFAULT_SERVE_URL`; send the credentials a client of that serve sends (`workspace_credentials`: an API key, then
the launch token), trying the next on 401/403, and only the resolved API key to any other server (never this
workspace's launch token); return the failure as an error so `main` prints it with its hint; make `--follow` and
`--dashboard` refuse a subject and `--since`, and `--serve-url` need `--follow`; under `--json`, print each event
as one JSON line on stdout.

## Done when

The `[[verify]]` passes: the argument conflicts, the credential choice, the refused-credentials error and the JSON
lines are tested.

## Notes

Found by the round 4 CLI audit, finding CLI-06 (`tmp/refactor-2026-12-09/r4/audit/cli-consistency.md`).

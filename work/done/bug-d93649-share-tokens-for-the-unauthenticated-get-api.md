+++
id = "bug-d93649"
kind = "bug"
title = "Share tokens for the unauthenticated GET /api/shared/{token} were guessable: run id or creation time plus 16 bits of the pid"
status = "done"
triage = "verified"
severity = "p1"
goal = "core"
size = "S"
subsystem = ["roko-serve/shared_runs"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "b1035405e"
source = "refactor round 2026-12-09, audit finding CORE-04 (tmp/refactor-2026-12-09/audit/core.md)"
discovered_from = "agent:audit-core (refactor round 2026-12-09)"
anchors = ["crates/roko-serve/src/routes/shared_runs.rs::create_share", "crates/roko-serve/src/routes/shared_runs.rs::load_transcript_record", "crates/roko-cli/src/run.rs::write_shared_workflow_run"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn shares_of_one_run_get_distinct_unguessable_tokens' crates/roko-serve/src/routes/shared_runs.rs && ! grep -rq 'process::id() as u16' crates/ --include='*.rs' && ! grep -rqw 'generate_share_token' crates/ --include='*.rs' && cargo test -p roko-serve --lib routes::shared_runs::"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:54:38Z"
commit = "b1035405e"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "b1035405e on work/refactor-serve. shared_runs owns the share format: ShareToken is <selector>-<verifier>, 64 and 128 bits from OsRng in hex; the record at .roko/shared/<selector>.json keeps the verifier SHA-256 and a read compares it with middleware::constant_time_eq; a record with a verifier never opens by its selector; write_share is the one writer (the route and roko run --share) and never overwrites; records older binaries wrote still open by their own name. roko_core::generate_share_token and the unrouted get_run_json are gone. Red first: shares_of_one_run_get_distinct_unguessable_tokens failed (both shares of run-x got run-x-4c52). After: roko-serve passes in full (lib 1113 and every integration test), roko-core lib 2063, roko-cli run::tests 33; clippy (CI form) clean on roko-core, roko-serve and roko-cli."
+++

## Problem

A share link is a capability URL: `GET /api/shared/{token}` and `GET /runs/{token}` serve the shared
transcript (prompt, output, runtime events) to anyone holding the token, with no auth (`routes/mod.rs` mounts
`shared_runs::public_routes()` outside the auth layers when `public("shared")`). Yet the tokens were guessable:

- `POST /api/runs/{id}/share` minted `format!("{}-{:04x}", id, std::process::id() as u16)`: the run id plus 16
  bits of the pid. Sharing the same run twice in one serve process returned the same token and record.
- `roko run --share` used `roko_core::generate_share_token()`: the creation time in ms plus
  `(millis as u16) ^ (pid as u16)`, 16 bits derived from that same time and the pid. Its doc promised
  `<rand_hex>`.

Anyone who knows a run id (or roughly when a run was shared) could enumerate at most 65,536 candidates and read
the transcript.

## Why it matters

Security (p1): share transcripts hold prompts and agent output; an unguessable token is their only protection.

## Where

- `crates/roko-serve/src/routes/shared_runs.rs::create_share` (minting), `load_transcript_record` (the read
  path both public routes use).
- `crates/roko-cli/src/run.rs::write_shared_workflow_run` (`roko run --share`).
- `crates/roko-core/src/lib.rs::generate_share_token` (the kernel-root helper).

## Current state

Fixed on branch work/refactor-serve (refactor round 2026-12-09, audit finding CORE-04).

## Plan

- One token type in `shared_runs`, the one owner of the share format: `ShareToken` = `<selector>-<verifier>`,
  64 and 128 bits from `OsRng`, lowercase hex. The record lives at `.roko/shared/<selector>.json` and keeps only
  the verifier's SHA-256; a read compares the presented verifier's hash with it in constant time
  (`middleware::constant_time_eq`), so the file lookup never sees the secret, and a listing of the directory
  holds no working link. A record with a verifier hash never opens by its selector alone.
- One writer, `shared_runs::write_share`, used by the route and by `roko run --share`; it never overwrites.
- Records older binaries wrote (no verifier hash) still open by their own file name; a current-format token
  never opens one.
- Delete `roko_core::generate_share_token`, its test, and the unrouted `get_run_json` handler.

## Done when

`shares_of_one_run_get_distinct_unguessable_tokens` (failed before: both shares of `run-x` got `run-x-4c52`)
and the other `routes::shared_runs` tests pass; no `process::id() as u16` or `generate_share_token` remains.

## Notes

Each share now mints its own token and expiry; re-sharing a run no longer returns the earlier record (that
reuse only worked within one serve process, because the pid was part of the token).

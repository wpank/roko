+++
id = "find-94b2e5"
kind = "finding"
title = "Two copies of the transcript secret scrubber, in roko-cli share.rs and roko-serve shared_runs.rs, decide what a shared run leaks"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-core/obs"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "8e7f8182c"
source = "tmp/refactor-2026-12-09/audit/cli-misc.md#MISC-17"
anchors = ["crates/roko-cli/src/share.rs::scrub_share_text", "crates/roko-serve/src/routes/shared_runs.rs::scrub_share_text"]
links = { depends_on = [], blocks = [], related = ["find-7242cd"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test \"$(grep -rl 'fn long_hex_secret_regex' crates --include='*.rs' | wc -l | tr -d ' ')\" = 1 && grep -rq 'fn long_hex_secret_regex' crates/roko-core/src && cargo test -p roko-serve shared_runs && cargo test -p roko-cli --lib share"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T17:09:28Z"
commit = "8e7f8182c"
forced = false
evidence = "roko-core LogScrubber::scrub_transcript (obs/scrub.rs) is the one transcript rule set (patterns and literals, then long hex and base64 runs); roko-cli share.rs (with its .env literal values) and roko-serve routes/shared_runs.rs redact through it, so fn long_hex_secret_regex is defined once, in roko-core. a_shared_transcript_loses_its_secrets (roko-core), the roko-serve shared_runs tests and the roko-cli share tests pass, with the three crates full suites."
+++

## Problem

Two copies of the transcript secret scrubber decide what a shared run leaks:

- `crates/roko-cli/src/share.rs::scrub_share_text` (used by `run.rs::write_shared_workflow_run`): `LogScrubber` plus
  the literal values of `~/.roko/.env` and `.roko/.env`, then a pass over long hex and base64 strings;
- `crates/roko-serve/src/routes/shared_runs.rs` (`scrub_run_transcript`, `scrub_share_text`,
  `scrub_long_secret_like_strings`, `long_hex_secret_regex`, `long_base64_secret_regex`) for shares made through
  serve.

share.rs's own doc says it "mirrors" the serve copy. Two copies drift, and the weaker one decides what leaks.

## Why it matters

Shared transcripts leave the machine; their redaction should be one rule set with one test table.

## Where

The two files above; `roko_core::obs::LogScrubber` is the shared base.

## Current state

find-7242cd deleted share.rs's unused gist uploader and left the scrubber; the serve copy is unchanged (roko-serve was
another worker's crate in the 2026-12-09 refactor round).

## Plan

Move the scrubber (env-file literal loading, the long hex/base64 pass) into roko-core beside `LogScrubber` as one
`TranscriptScrubber`; use it from run.rs and shared_runs.rs; merge the two test sets into one table there.

## Done when

`rg -n 'fn long_hex_secret_regex' crates` finds one definition, in roko-core; the shared_runs route tests and the
roko-cli share/secret canary tests pass.

## Notes

`/api/runs/{id}/...` shared-run output must redact exactly as before: run serve's shared_runs tests.

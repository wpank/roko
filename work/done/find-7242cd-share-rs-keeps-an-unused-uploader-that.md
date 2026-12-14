+++
id = "find-7242cd"
kind = "finding"
title = "share.rs keeps an unused uploader that publishes run transcripts as public gists"
status = "done"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-cli"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "bb1ece836"
source = "tmp/refactor-2026-12-09/audit/cli-misc.md#MISC-17"
anchors = ["crates/roko-cli/src/share.rs::scrub_share_text"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'gist create|fn share_run|fn upload_gist' crates/roko-cli/src && cargo test -p roko-cli --lib share::tests"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T02:08:32Z"
commit = "ed8cb1dbf"
executor = "claude-agent"
forced = false
evidence = "ed8cb1dbf: share_run, share_run_via, upload_gist (gh gist create --public), render_markdown_transcript, ShareResult, their tests and the stub gh are deleted; share.rs is the scrubber run.rs applies before it writes a shared transcript, with its tests. roko-serve shared_runs.rs keeps its own copy of the scrubber passes (left to its owner). rcargo test -p roko-cli --lib passes."
+++

## Problem

`crates/roko-cli/src/share.rs` kept a public-gist uploader nobody called: `share_run`, `share_run_via`,
`upload_gist` (`gh gist create --public`), `render_markdown_transcript` and `ShareResult`, documented as
"retained as infrastructure for a future Gist-upload feature". Its test is the one that published real public gists
until bug-17e9ac stubbed `gh`. The module's only production use is `scrub_share_text`, which `run.rs`'s
`write_shared_workflow_run` applies to a run's prompt and output.

## Why it matters

An unused path that publishes transcripts publicly is a standing privacy risk if someone wires it casually.

## Where

`crates/roko-cli/src/share.rs`.

## Current state

Re-checked on 2026-12-11: `rg -w 'share_run|share_run_via|upload_gist|render_markdown_transcript|ShareResult'`
finds only share.rs. roko-serve's `routes/shared_runs.rs` still has its own copy of the scrubber's passes
(`scrub_share_text`, `scrub_long_secret_like_strings` and the two regexes); merging the two into one roko-core
`TranscriptScrubber` crosses into roko-serve and is left to its owner.

## Plan

Delete the uploader, the transcript renderer, `ShareResult`, their tests and the stub `gh`; keep the scrubber and
its tests, with a module doc that says what it is for.

## Done when

`rg -n 'gist create|fn share_run|fn upload_gist' crates/roko-cli/src` is empty and the share.rs scrubber tests and
`tests/secret_canary.rs` pass.

## Notes

If a share feature comes back, it should default to a secret gist and ask first.

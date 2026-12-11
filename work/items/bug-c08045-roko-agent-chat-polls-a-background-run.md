+++
id = "bug-c08045"
kind = "bug"
title = "roko agent chat polls a background run's status forever when serve answers 404, and neither chat front end's poll has a deadline"
status = "open"
triage = "unverified"
severity = "p2"
size = "S"
subsystem = ["roko-cli/chat"]
created = 2026-12-11
updated = 2026-12-11
source = "tmp/refactor-2026-12-09/audit/cli-misc.md#MISC-04"
anchors = ["crates/roko-cli/src/serve_client.rs", "crates/roko-cli/src/chat_inline/dispatch.rs::send_and_receive", "crates/roko-cli/src/chat.rs::wait_for_run_completion"]
links = { depends_on = [], blocks = [], related = ["find-ca7ccf"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_run_serve_forgot_fails_the_turn_instead_of_polling_forever' crates/roko-cli/src/chat_inline/dispatch.rs && grep -q 'pub async fn wait_for_run(' crates/roko-cli/src/serve_client.rs && cargo test -p roko-cli --lib a_run_serve_forgot_fails_the_turn_instead_of_polling_forever"
+++

## Problem

When serve answers a chat message with a background run id, both `roko agent chat` front ends poll
`GET /api/run/{id}/status` every 500 ms until the run finishes. The inline UI's loop
(`chat_inline/dispatch.rs::send_and_receive`) never looked at the HTTP status, and every field of its status struct
is `#[serde(default)]`, so serve's 404 for a run it no longer knows (`{"error": "run not found"}`, as after a serve
restart or an eviction) decoded as "not finished" and the loop polled forever. Neither loop had a deadline (the line
mode's copy in chat.rs did check the status code).

## Why it matters

A serve restart hung the chat UI with a request every 500 ms, and the user had no error to act on.

## Where

`crates/roko-cli/src/serve_client.rs::wait_for_run` (the one wait), `crates/roko-cli/src/chat_inline/dispatch.rs::send_and_receive`,
`crates/roko-cli/src/chat.rs::wait_for_run_completion`.

## Current state

Fixed by this item's commit: both front ends wait through `serve_client::wait_for_run`, which fails on a request
error, a non-2xx answer (naming the status and serve's error text) or an undecodable body, and stops at a deadline
(the agent timeout). The token estimates (`len / 4` when serve reports no usage) and the hard-coded Opus baseline
are not part of this item: find-ca7ccf's plan covers them.

## Plan

Done as described.

## Done when

`a_run_serve_forgot_fails_the_turn_instead_of_polling_forever` passes (it timed out after 10 s before the fix).

## Notes

Source: tmp/refactor-2026-12-09/audit/cli-misc.md MISC-04 (the poll part).

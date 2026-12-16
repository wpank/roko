+++
id = "bug-f7d278"
kind = "bug"
title = "roko deploy registers GitHub webhooks for check_run, which the webhook route refuses, and not check_suite, the event it graduates CI failures from"
status = "open"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/deploy"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
source = "find-7fc5db split (refactor round 2, R2-9 sec, 2026-12-16)"
discovered_from = "find-7fc5db"
anchors = ["crates/roko-cli/src/commands/server.rs::register_deployment_github_webhooks", "crates/roko-serve/src/routes/webhooks.rs"]
links = { depends_on = [], blocks = [], related = ["find-7fc5db"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'WebhookEventType::CheckSuite' crates/roko-cli/src/commands/server.rs"
+++

## Problem

`register_deployment_github_webhooks` (`crates/roko-cli/src/commands/server.rs`) subscribes the repository's webhook to
`push`, `pull_request`, `issues`, `issue_comment`, `pull_request_review` and `check_run`. The webhook route
(`crates/roko-serve/src/routes/webhooks.rs`) maps `check_suite` (completed) to a CI signal and answers a `check_run`
delivery with 400, so a deployed roko never sees a CI result.

## Why it matters

CI failures are never graduated on a deployed instance (find-7fc5db point 5).

## Where

The two files in the anchors.

## Current state

Split out of find-7fc5db. `commands/server.rs` belonged to R2-5 and `roko-serve` to R2-7 in refactor round 2.

## Plan

Register `check_suite` instead of `check_run` (an existing hook is left as it is; say so in the deploy output), and
test the event list.

## Done when

The verify passes.

+++
id = "find-479221"
kind = "finding"
title = "deployments.rs keeps its own constant-time compare, token_eq, a copy of the middleware's constant_time_eq that every other roko-serve credential check uses"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-serve/deploy"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "ce4c92da7"
source = "follow-up of SR2-01 (bug-343df3), refactor round 3, 2026-12-28"
discovered_from = "item:bug-343df3"
anchors = ["crates/roko-serve/src/routes/deployments.rs::authenticate_worker_callback_token", "crates/roko-serve/src/routes/middleware.rs::constant_time_eq"]
links = { depends_on = [], blocks = [], related = ["bug-343df3"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qw 'fn token_eq' crates/roko-serve/src/routes/deployments.rs && grep -q 'middleware::constant_time_eq' crates/roko-serve/src/routes/deployments.rs && cargo test -p roko-serve --lib routes::deployments"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T17:35:43Z"
commit = "ce4c92da7"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "deployments.rs no longer has token_eq; authenticate_worker_callback_token compares the callback token verifiers with crate::routes::middleware::constant_time_eq, the one constant-time compare every other roko-serve credential check uses (the two were identical: length check, XOR fold, black_box). Behaviour unchanged, proved by the existing callback tests: deployments_callback_accepted, deployments_callback_requires_auth, deployments_callback_worker_token_passes_full_auth_stack and callback_verifier_survives_deployment_persistence pass; rcargo test -p roko-serve --lib 959 passed; clippy -D warnings clean."
+++

## Problem

`crates/roko-serve/src/routes/deployments.rs` has its own constant-time byte comparison, `token_eq`, which the
worker-callback check (`authenticate_worker_callback_token`) uses. It is a copy, line for line, of
`routes::middleware::constant_time_eq`, which every other credential check in roko-serve uses (the API key, the
admin key, shared-run tokens, webhooks, and since SR2-01 the worker task token through
`deploy::bearer_is_worker_token`). Two copies of a security primitive can drift: a fix to one misses the other.

## Why it matters

CLAUDE.md rule 1 (one implementation of each thing). Reported as a follow-up of SR2-01 (bug-343df3), whose fix
added another caller of `constant_time_eq`.

## Where

- `crates/roko-serve/src/routes/deployments.rs::token_eq` and its caller
  `authenticate_worker_callback_token`.
- `crates/roko-serve/src/routes/middleware.rs::constant_time_eq`: the one to keep.

## Current state

Read from the code at 6cc95ee07: the two functions are identical (length check, XOR fold, `black_box`).

## Plan

Delete `token_eq` and call `crate::routes::middleware::constant_time_eq`; the callback tests prove the behaviour
is the same.

## Done when

`token_eq` is gone, and roko-serve's deployment tests (the callback's token checks) pass: the `[[verify]]`.

## Notes

roko-plugin has its own `constant_time_eq` (`crates/roko-plugin/src/registry.rs`), in another crate with no
dependency on roko-serve; not part of this item.

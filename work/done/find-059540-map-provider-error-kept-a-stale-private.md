+++
id = "find-059540"
kind = "finding"
title = "map_provider_error kept a stale private copy of the billing classifier and matched HTTP statuses as bare substrings, so its text could disagree with classify_failure_text about the same failure"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-agent/provider"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "9d31a3890"
source = "audit agent-providers PROV-03 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RG1 (providers2)"
anchors = ["crates/roko-agent/src/provider/mod.rs::describe_failed_call"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["gap-38e879"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -nE 'contains\\(\"40[24]\"\\)|contains\\(\"429\"\\)' crates/roko-agent/src/provider/mod.rs && grep -rqw 'fn a_typed_failure_keeps_its_class_through_the_description' crates/roko-agent/src && cargo test -p roko-agent --lib a_typed_failure_keeps_its_class_through_the_description"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T01:51:20Z"
commit = "9d31a3890"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "describe_failed_call (was map_provider_error) names the provider and keeps a failed call's words, adding what to check for a refused connection; the stale billing copy, the bare 401/402/404/429 substring branches and the error-only api_key_env plumbing of both HTTP backends are gone. a_typed_failure_keeps_its_class_through_the_description checks auth, rate limit and billing refusal keep their class through the description and that digits in a count decide nothing; rcargo test -p roko-agent lib passed; clippy -D warnings clean."
+++

## Problem

`provider::map_provider_error` kept a stale private copy of the billing classifier and matched status codes as bare
substrings of the whole message (`contains("402")`, `contains("404")`, `contains("429")`), so a request id or token
count holding those digits could misfire, and its billing branch promised "This provider will be skipped for the
remainder of this run", which nothing does. Its text was then re-classified downstream by `classify_failure_text`,
so the two classifiers could disagree about the same failure.

## Why it matters

Provider health, the circuit breaker and Graph failover read failure text; a second, drifting classifier at the
HTTP edge makes their input depend on which branch matched first. Since PROV-02 and bug-cdf0a9 every answered call
is classified by `error_classify::classify_http_failure`, so the status branches only ever saw calls that got no
answer, or typed errors already rendered.

## Where

- `crates/roko-agent/src/provider/mod.rs::describe_failed_call` (was `map_provider_error`)
- callers: `openai_compat_backend.rs` (`decorate_error`, a streamed call that got no answer),
  `provider/anthropic_api/tool_loop.rs` (`classify_failure`), `hermes/http_adapter.rs` (`run`)

## Current state

Fixed on work/refactor-providers2 (2026-12-11, RG1): `describe_failed_call` names the provider and keeps the
failure's words, adding only what to check for a refused connection; the status and billing branches and the
error-message-only `api_key_env` plumbing of both HTTP backends are gone.

## Plan

Done: narrow the function to calls that got no answer and typed errors rendered for a person; test that a typed
failure keeps its class through the description and that digits in a count decide nothing.

## Done when

The verify passes: no bare status substring checks remain in provider/mod.rs and the typed-input test passes.

## Notes

Source: tmp/refactor-2026-12-09/audit/agent-providers.md, PROV-03. User-facing wording changed for the few calls
that reached the removed branches.

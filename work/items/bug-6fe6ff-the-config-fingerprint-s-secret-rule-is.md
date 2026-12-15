+++
id = "bug-6fe6ff"
kind = "bug"
title = "The config fingerprint's secret rule is wrong both ways: any key containing token is redacted, so max_output_tokens and role_token_budgets don't change the hash, while password- and secret-named values are hashed in (CORE-06)"
status = "open"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-core"]
created = 2026-12-14
updated = 2026-12-14
last_verified = 2026-12-14
source = "the refactor round's audits (tmp/refactor-2026-12-09/audit/), re-checked on main 0e1f86c01 on 2026-12-14"
discovered_from = "agent:team-lead (refactor round 2026-12-09)"
anchors = ["crates/roko-core/src/config/fingerprint.rs::is_secret_key"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn changing_max_output_tokens_changes_the_fingerprint' crates/roko-core/src/config/fingerprint.rs && grep -qw 'fn changing_a_password_leaves_the_fingerprint' crates/roko-core/src/config/fingerprint.rs && ! grep -qw 'fn is_secret_key' crates/roko-core/src/config/fingerprint.rs && cargo test -p roko-core --lib config::fingerprint::tests"
+++

## Problem

`crates/roko-core/src/config/fingerprint.rs::is_secret_key` treats a key as secret when it is `secrets`, ends with
`_key` or contains `token`. So:
- `max_output_tokens`, `role_token_budgets` and other `*token*` budget keys are replaced by `REDACTED` before hashing:
  two runs whose token budgets differ get the same config fingerprint;
- keys named `password`, `secret`, `passphrase` or `*_secret` are not redacted, so their values feed the hash.

## Why it matters

Goal core. The fingerprint is the run manifest's record of which config a run used (gap-8cb382): it should change
when a budget changes and should never be computed over secret values.

## Plan

Decide secrets by one list shared with the env registry's secret marking and the log scrubber (names ending
`_key`, `_token`, `_secret`, `password`, `passphrase`, `secrets`), not by substring; keep numbers and booleans out of
redaction as today. Tests: changing `max_output_tokens` changes the fingerprint; changing a `password` value doesn't.

## Done when

Those two tests pass and `config_fingerprint_is_order_independent_and_redacts_secrets` still does.

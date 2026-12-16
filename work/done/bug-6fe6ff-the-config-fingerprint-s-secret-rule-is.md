+++
id = "bug-6fe6ff"
kind = "bug"
title = "The config fingerprint's secret rule is wrong both ways: any key containing token is redacted, so max_output_tokens and role_token_budgets don't change the hash, while password- and secret-named values are hashed in (CORE-06)"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-core"]
created = 2026-12-14
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "3d570b8b9"
source = "the refactor round's audits (tmp/refactor-2026-12-09/audit/), re-checked on main 0e1f86c01 on 2026-12-14"
discovered_from = "agent:team-lead (refactor round 2026-12-09)"
anchors = ["crates/roko-core/src/config/fingerprint.rs::is_secret_key"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn changing_max_output_tokens_changes_the_fingerprint' crates/roko-core/src/config/fingerprint.rs && grep -qw 'fn changing_a_password_leaves_the_fingerprint' crates/roko-core/src/config/fingerprint.rs && ! grep -qw 'fn is_secret_key' crates/roko-core/src/config/fingerprint.rs && cargo test -p roko-core --lib config::fingerprint::tests"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:09:24Z"
commit = "3d570b8b9"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:25:14Z"
forced = false
evidence = "fingerprint::is_secret_key is gone; redact asks child_env::is_secret_config_key, which reads the word list is_secret_env_name (log scrubber, env registry, child env) reads: the last word of a config key, any word of an env-shaped key, and extra_headers. Red first: changing_max_output_tokens_changes_the_fingerprint (800 vs 900) and changing_a_password_leaves_the_fingerprint failed under the old rule and pass; config_fingerprint_is_order_independent_and_redacts_secrets passes with a sixth golden case (hash from the blake3 Python package); secret_marks_follow_the_secret_name_rule holds the env registry to the rule."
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

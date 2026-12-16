+++
id = "gap-9462b3"
kind = "gap"
title = "The config loader still decides secret keys by substring (SECRET_KEY_FRAGMENTS), apart from the word rule the fingerprint, env registry and log scrubber share"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-core"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "35972715e"
source = "bug-6fe6ff follow-up; tmp/refactor-2026-12-09/audit/core.md#CORE-06"
discovered_from = "agent:refactor-2026-12-09 R2-1 (safety)"
anchors = ["crates/roko-core/src/config/loader.rs::is_secret_key"]
links = { depends_on = [], blocks = [], related = ["bug-6fe6ff"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qw 'SECRET_KEY_FRAGMENTS' crates/roko-core/src/config/loader.rs && grep -q 'is_secret_config_key' crates/roko-core/src/config/loader.rs && cargo test -p roko-core --lib config::loader::tests::a_secret_in_the_project_roko_toml_is_moved_or_refused"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:58:13Z"
commit = "35972715e"
by = "R2-9 sec (refactor round 2)"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:58Z"
forced = false
evidence = "35972715e: is_secret_key asks child_env::is_secret_config_key and SECRET_KEY_FRAGMENTS is deleted; AUTHORIZATION joins the shared word list. every_schema_key_the_substring_rule_hid_is_still_secret walks the schema tree and finds no string-valued secret key lost; a_secret_in_the_project_roko_toml_is_moved_or_refused and roko-core lib (1982) pass."
+++

## Problem

`crates/roko-core/src/config/loader.rs::is_secret_key` decides which config values are secrets for
`roko config show --effective` redaction, `secret_fields` (the loader's refusal of a project roko.toml that holds a
literal secret) and the values a loaded config adds to the process's secret scrubber. It matches substrings
(`SECRET_KEY_FRAGMENTS`: `api_key`, `secret`, `token`, `password`, `credential`, `authorization`, ...), minus keys
ending `_env`. bug-6fe6ff gave the config fingerprint the word rule the env registry and the log scrubber use
(`child_env::is_secret_config_key`, `is_secret_env_name`); the loader is the one rule left that decides by
substring, so `max_output_tokens` or `tokenizer_ratio` are "secret" keys to it (harmless only because it redacts
strings alone) and the two rules can disagree on a new key.

## Why it matters

Goal core (CORE-06): one rule for "is this a secret", so a fix in one place reaches every reader.

## Where

`crates/roko-core/src/config/loader.rs` (`SECRET_KEY_FRAGMENTS`, `is_secret_key`, `redact_secrets_in_toml_keyed`,
`visit_secrets`, `config_text_holds_secrets`); the rule to share is `crates/roko-core/src/child_env.rs`
(`is_secret_config_key`, `SECRET_SEGMENTS`).

## Current state

The fingerprint, the env registry and the log scrubber share one word list (bug-6fe6ff). On roko's own config
schema the loader's substring rule and the word rule agree except for `authorization`, which the word list lacks;
`extra_headers` is special-cased in both.

## Plan

Make the loader ask `child_env::is_secret_config_key`, add `AUTHORIZATION` to the shared word list if Will agrees
(it also marks such environment variables secret), delete `SECRET_KEY_FRAGMENTS`, and run the loader's secret tests
(`a_secret_in_the_project_roko_toml_is_moved_or_refused`, `config_show_redact` in roko-cli).

## Done when

The verify passes: the loader has no substring rule of its own.

## Notes

The loader's rule gates a security refusal (a project roko.toml holding a literal secret); a change must not let a
secret through: compare the two rules over every key of the schema tree in a test first.

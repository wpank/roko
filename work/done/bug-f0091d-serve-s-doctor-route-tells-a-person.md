+++
id = "bug-f0091d"
kind = "bug"
title = "serve's doctor route tells a person to set <provider>_api_key, a variable no provider reads, with config set-secret"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-serve/routes"]
created = 2026-12-17
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "02a37d3b8"
source = "find-026cb8 (refactor round 2, R2-16 decide, 2026-12-17)"
discovered_from = "find-026cb8"
anchors = ["crates/roko-serve/src/routes/doctor.rs::check_provider_keys"]
links = { depends_on = [], blocks = [], related = ["find-026cb8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'config secrets set' crates/roko-serve/src/routes/doctor.rs && ! grep -q '_api_key <value>' crates/roko-serve/src/routes/doctor.rs"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T13:38:02Z"
commit = "02a37d3b8"
by = "commit trailer"
executor = "unknown"
forced = false
evidence = "02a37d3b8: check_provider_keys in crates/roko-serve/src/routes/doctor.rs gives the fix roko config secrets set <api_key_env> (and tells a provider with no api_key_env to set one). Red first: provider_key_fix_names_the_variable_the_provider_reads failed on the old set-secret text and passes now; roko-serve routes::doctor 6 passed."
+++

## Problem

roko serve's doctor route (`check_provider_keys`, `crates/roko-serve/src/routes/doctor.rs`) answers a provider
with no key with the fix `roko config set-secret {name}_api_key <value>`, `{name}` being the provider's table name.
That variable is one no provider reads: a provider reads the variable its `api_key_env` names (for the catalog's
providers `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, ...), so following the fix stores a key roko never loads, and the
check stays failed. The fix also uses `config set-secret`, which find-026cb8 turned into a hidden alias of
`roko config secrets set`, and puts the key on the command line, in shell history.

## Why it matters

The doctor's fix is what a person copies; this one cannot work.

## Where

`crates/roko-serve/src/routes/doctor.rs::check_provider_keys`.

## Plan

Name the provider's `api_key_env` (or the catalog's variable for its kind) and the command that asks for the key:
`roko config secrets set <API_KEY_ENV>`. A provider whose `api_key_env` is unset gets a fix that says to set it.

## Done when

The fix names the variable the provider reads and `roko config secrets set`; a route test pins it.

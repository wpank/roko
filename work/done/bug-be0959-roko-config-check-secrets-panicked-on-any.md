+++
id = "bug-be0959"
kind = "bug"
title = "roko config check-secrets panicked on any config with a ${VAR} reference: a blocking reqwest client dropped inside the command's tokio runtime"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-cli/commands"]
created = 2026-12-17
updated = 2026-12-30
last_verified = 2026-12-17
last_verified_rev = "c5fcf7fbf"
source = "find-026cb8 red test (refactor round 2, R2-16 decide, 2026-12-17)"
discovered_from = "find-026cb8"
anchors = ["crates/roko-cli/src/secrets.rs::check_config_secrets"]
links = { depends_on = [], blocks = [], related = ["find-026cb8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn check_secrets_still_checks_and_names_the_command_that_replaces_it' crates/roko-cli/tests && cargo test -p roko-cli --test config_secrets check_secrets_still_checks_and_names_the_command_that_replaces_it"
superseded = "2026-12-30: eb7275b7a removed the config check-secrets alias (kept one release, find-026cb8) with its test; verify 2 runs the same config with a ${VAR} reference through config secrets check"
superseded_by = "eb7275b7a"

[[verify]]
command = "grep -qw 'fn secrets_check_reports_which_config_references_are_set' crates/roko-cli/tests/config_secrets.rs && cargo test -p roko-cli --test config_secrets secrets_check_reports_which_config_references_are_set"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T11:29:23Z"
commit = "c5fcf7fbf"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "c5fcf7fbf: roko_cli::secrets::check_config_secrets (config secrets check, and the check-secrets alias) uses the async reqwest client; crates/roko-cli/tests/config_secrets.rs check_secrets_still_checks_and_names_the_command_that_replaces_it failed on e2e1fb6e4 (exit 101, the tokio runtime-drop panic) and passes at c5fcf7fbf."
+++

## Problem

`roko config check-secrets` panicked on any config file that holds a `${VAR}` reference: tokio's "Cannot drop a
runtime in a context where blocking is not allowed" (exit 101). `cmd_check_secrets`
(`crates/roko-cli/src/config_cmd.rs`) built a `reqwest::blocking::Client`, which owns a runtime of its own, inside
`dispatch_config`, which runs on the command's tokio runtime; dropping that client there panics. A config without
references returned before it built the client, so only the case the command exists for crashed.

## Why it matters

The command's whole job is the `${VAR}` check, and the error hints for a provider 401 point at it
(`error_hint` in `crates/roko-cli/src/main.rs`).

## Where

`crates/roko-cli/src/config_cmd.rs::cmd_check_secrets` (moved by find-026cb8 to
`crates/roko-cli/src/secrets.rs::check_config_secrets`).

## Plan

Use the async `reqwest::Client` and await the GitHub and Slack checks.

## Done when

`roko config check-secrets` and `roko config secrets check` report a set `${VAR}` reference and exit 0
(`crates/roko-cli/tests/config_secrets.rs`).

+++
id = "bug-adf799"
kind = "bug"
title = "A provider CLI loses GIT_CONFIG_KEY_<n>, whose KEY word looks like a credential's, but keeps GIT_CONFIG_COUNT and GIT_CONFIG_VALUE_<n>, so git fails in every agent of a person whose environment sets git config that way"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-core/child_env"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "found while fixing bug-751680 (refactor round 3, 2026-12-28)"
discovered_from = "item:bug-751680"
anchors = ["crates/roko-core/src/child_env.rs::is_secret_env_name", "crates/roko-core/src/child_env.rs::CredentialScrub::strips"]
links = { depends_on = [], blocks = [], related = ["bug-751680"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn git_environment_config_stays_whole_in_a_child' crates/roko-core/src/child_env.rs && cargo test -p roko-core --lib child_env::tests::git_environment_config_stays_whole_in_a_child"
+++

## Problem

git reads configuration from the environment as `GIT_CONFIG_COUNT=<n>` with `GIT_CONFIG_KEY_<i>` and
`GIT_CONFIG_VALUE_<i>` for each `i < n` (git 2.31+; CI systems and wrappers use it for `safe.directory`,
`http.extraHeader`, `credential.helper`). roko's secret-name rule (`child_env::is_secret_env_name`) calls
`GIT_CONFIG_KEY_0` a credential's name because one of its words is `KEY`, so `CredentialScrub` strips it from every
provider CLI and MCP server, while `GIT_CONFIG_COUNT` and `GIT_CONFIG_VALUE_0` stay. git then finds the count without
its key; its `config.c` reports `missing config key GIT_CONFIG_KEY_0` and the command fails, so every git call an
agent makes fails for a person whose environment sets these variables.

Not run: the agent harness refused to run git with injected config, so this is read from git's source
(`git_config_from_env` / `config.c`), not reproduced.

## Why it matters

A Claude, Codex or Gemini agent whose git calls all fail cannot inspect or commit its work. Found while writing
bug-751680's over-matching guard (`GIT_*` variables must survive).

## Where

- `crates/roko-core/src/child_env.rs::is_secret_env_name` (the `KEY` word) and `CredentialScrub::strips`.

## Current state

`GIT_CONFIG_VALUE_<i>` may itself hold a credential (`http.extraHeader=Authorization: Bearer …`), so keeping only the
keys is not enough either: the three must stay or go together.

## Plan

Treat git's environment config as one unit: when `GIT_CONFIG_COUNT` is set, keep `GIT_CONFIG_KEY_<i>` whatever its
name says, and decide `GIT_CONFIG_VALUE_<i>` by its key (a value under `http.extraHeader` or `credential.*` is a
secret: then drop the count and all its pairs, or the whole unit); test with a child env holding the three.

## Done when

A provider CLI's environment never holds `GIT_CONFIG_COUNT` without every `GIT_CONFIG_KEY_<i>` and
`GIT_CONFIG_VALUE_<i>` it counts; the verify's test passes.

## Notes

The gate and check policies do not admit `GIT_*` at all (not allowlisted), so only the provider-CLI and MCP policy is
affected.

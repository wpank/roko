+++
id = "bug-adf799"
kind = "bug"
title = "A provider CLI loses GIT_CONFIG_KEY_<n>, whose KEY word looks like a credential's, but keeps GIT_CONFIG_COUNT and GIT_CONFIG_VALUE_<n>, so git fails in every agent of a person whose environment sets git config that way"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-core/child_env"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "d426546f8"
source = "found while fixing bug-751680 (refactor round 3, 2026-12-28)"
discovered_from = "item:bug-751680"
anchors = ["crates/roko-core/src/child_env.rs::is_secret_env_name", "crates/roko-core/src/child_env.rs::CredentialScrub::strips"]
links = { depends_on = [], blocks = [], related = ["bug-751680"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn git_environment_config_stays_whole_in_a_child' crates/roko-core/src/child_env.rs && cargo test -p roko-core --lib child_env::tests::git_environment_config_stays_whole_in_a_child"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T17:33:37Z"
commit = "d426546f8"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "GIT_CONFIG_KEY_<i> is no credential name (is_secret_env_name); an entry key or value is a credential when it is a URL with credentials, holds a secret shape (obs::scrub::holds_secret_shape) or is an HTTP header whose name is a credential (AUTHORIZATION: basic ...), in CredentialScrub::strips; CredentialScrub::git_config_env gives a child the config whole (surviving entries renumbered from 0 with their count; none when the count is stripped or unreadable or a counted entry is missing; never a variable git would not read), used by CredentialScrub::apply and apply_credential_scrub_from (crates/roko-core/src/child_env.rs). roko itself uses the triple only on the cloud worker clone and push, set explicitly. Red first: git_environment_config_stays_whole_in_a_child ran git in the child env and git 2.39.5 exited 128 (error: missing config key GIT_CONFIG_KEY_0, fatal: unable to parse command-line config); a_child_gets_git_s_environment_config_as_git_reads_it kept GIT_CONFIG_VALUE_0 with no count. Green: both pass; rcargo test -p roko-core -p roko-serve --lib 1992 and 959 passed, roko-agent mcp::client process:: harness:: 253 passed, clippy -D warnings clean on roko-core, roko-serve and roko-cli, nightly fmt applied."
+++

## Problem

git reads configuration from the environment as `GIT_CONFIG_COUNT=<n>` with `GIT_CONFIG_KEY_<i>` and
`GIT_CONFIG_VALUE_<i>` for each `i < n` (git 2.31+; CI systems and wrappers use it for `safe.directory`,
`http.extraHeader`, `credential.helper`). roko's secret-name rule (`child_env::is_secret_env_name`) calls
`GIT_CONFIG_KEY_0` a credential's name because one of its words is `KEY`, so `CredentialScrub` strips it from every
provider CLI and MCP server, while `GIT_CONFIG_COUNT` and `GIT_CONFIG_VALUE_0` stay. git then finds the count without
its key; its `config.c` reports `missing config key GIT_CONFIG_KEY_0` and the command fails, so every git call an
agent makes fails for a person whose environment sets these variables.

Reproduced on 2026-12-28 in a test that runs git in a child's environment built by `apply_credential_scrub_from`
(the agent harness still refuses git with injected config from its own shell, but not from a test): git 2.39.5
exits 128 with `error: missing config key GIT_CONFIG_KEY_0` and `fatal: unable to parse command-line config`.

## Why it matters

A Claude, Codex or Gemini agent whose git calls all fail cannot inspect or commit its work. Found while writing
bug-751680's over-matching guard (`GIT_*` variables must survive).

## Where

- `crates/roko-core/src/child_env.rs::is_secret_env_name` (the `KEY` word) and `CredentialScrub::strips`.

## Current state

`GIT_CONFIG_VALUE_<i>` may itself hold a credential (`http.extraHeader=Authorization: Bearer …`), so keeping only the
keys is not enough either: the three must stay or go together.

Who uses the triple (checked 2026-12-28): in roko, only the cloud worker, which gives its clone and push one entry
(its GitHub credential header, `worker/cloud.rs::git_credential_env`), set explicitly on those two commands, which
the scrub leaves alone. roko gives no agent one. The victims are people (CI containers, devcontainers, wrappers)
whose own environment sets them: every provider CLI, every MCP server, and roko's own scrubbed git commands (serve's,
ACP's, the worker's commit and push) inherited a count without its keys.

Fixed on branch `work/r3-worker-followups`, as the lead asked (keep `KEY_n` with its `VALUE_n`, scrub a value only
when it is a secret's shape):

1. `GIT_CONFIG_KEY_<i>` is no credential's name (`is_secret_env_name`): its `KEY` is git's word.
2. An entry's key or value is a credential's when it is a URL with credentials (the existing value rule), holds one
   of roko's credential formats (`obs::scrub::holds_secret_shape`: `ghp_…`, a JWT, a PEM key), or is an HTTP header
   whose name is a credential's (`AUTHORIZATION: basic …`, `X-Api-Key: …`), as `http.extraHeader` carries one
   (`CredentialScrub::strips`).
3. `CredentialScrub::git_config_env` hands a child the config whole: the entries neither of whose variables is
   stripped, numbered again from 0 with their count; none of it when the count is stripped (a `.env` name) or git
   could not read it (no number, a counted entry missing); never a variable git would not read. Both
   `CredentialScrub::apply` and `apply_credential_scrub_from` use it.

## Plan

Done as above, red first.

## Done when

A provider CLI's environment never holds `GIT_CONFIG_COUNT` without every `GIT_CONFIG_KEY_<i>` and
`GIT_CONFIG_VALUE_<i>` it counts; the verify's test passes.

## Notes

The gate and check policies do not admit `GIT_*` at all (not allowlisted), so only the provider-CLI and MCP policy is
affected. An entry whose value is a proxy URL with credentials (`http.proxy`) goes too: the proxy exemption is the
variable's (`HTTPS_PROXY`), not git's. `GIT_CONFIG_PARAMETERS`, which git itself exports to the commands it runs for
`git -c`, is not covered: its name is no credential's and its value is not judged.

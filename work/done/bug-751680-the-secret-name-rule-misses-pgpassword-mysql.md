+++
id = "bug-751680"
kind = "bug"
title = "The secret-name rule misses PGPASSWORD, MYSQL_PWD, *_PASS, *_PAT, *_DSN, NPM_CONFIG__AUTH, DOCKER_AUTH_CONFIG and URLs with a password, so they reach every agent's environment unscrubbed, and free-form config keys such as api_key_prod are no longer redacted"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-core/child_env"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "07c3718de"
source = "audit safety-r2 SR2-04 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/safety-r2.md#SR2-04"
anchors = ["crates/roko-core/src/child_env.rs::is_secret_env_name", "crates/roko-core/src/child_env.rs::is_secret_config_key", "crates/roko-core/src/child_env.rs::CredentialScrub::strips", "crates/roko-fs/src/observability.rs::is_env_file_secret", "crates/roko-core/src/config/loader.rs::redact_secrets_in_toml_keyed"]
links = { depends_on = [], blocks = [], related = ["gap-9462b3", "bug-6fe6ff"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_provider_cli_loses_pgpassword_and_a_url_with_a_password' crates/roko-core/src/child_env.rs && grep -qw 'fn the_bash_tool_drops_credentials_its_allowlist_admits' crates/roko-std/src/tool/builtin/bash.rs && cargo test -p roko-core --lib child_env::tests && cargo test -p roko-std --lib tool::builtin::bash::tests"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T13:58:24Z"
commit = "07c3718de"
by = "r3-secret-names (refactor round 3)"
executor = "claude-agent"
via = "manual"
model = "claude-opus-5-5"
forced = false
evidence = "07c3718de: child_env::is_secret_env_name counts PASS, PWD, PAT and DSN and any word ending in PASSWORD, TOKEN or SECRET (PGPASSWORD), and AUTH, COOKIE and PRIVATE unless the last word names a place, an owner or a mode (SSH_AUTH_SOCK, KEYCLOAK_AUTH_URL, AUTH_MODE, CARGO_REGISTRIES_PRIVATE_INDEX stay settings); PWD and OLDPWD never count. is_secret_env_value (a URL with userinfo; roko-fs observability test moved to roko-core as is_credential_url) drops such a variable from gate, check and provider-CLI environments, proxy variables excepted, and RunScrubber::install registers every such value of roko environment. is_secret_config_key counts api_key, private_key and auth_token anywhere unless the key ends in env; qualifier words stay out of config keys so serve.auth settings stay in the fingerprint; config_fingerprint_golden.json describes the rule and gains a 7th case computed with the reference blake3 package. Red first on HEAD production code: 11 new tests failed (PGPASSWORD and db_pass not secret, api_key_prod not redacted, a provider CLI kept DATABASE_URL and GITHUB_PAT, a check kept GOPROXY with a password, the bash tool printed NPM_CONFIG__AUTH, install left the DATABASE_URL password in clear). Green on the branch tree: rcargo test -p roko-core -p roko-agent -p roko-fs -p roko-std 4849 passed, 0 failed; roko-cli lib 3616 passed, 0 failed, 8 ignored, plus config_secrets, config_show_redact, secret_canary, secrets_and_git_guard_canary and tool_audit_evidence 26 passed; roko-serve route subset 221 passed; clippy -D warnings clean on roko-core, roko-agent, roko-fs, roko-std and roko-cli; nightly fmt. Filed bug-adf799."
+++

## Problem

roko's one secret-name rule (`child_env::is_secret_env_name`: some `_`-separated word is KEY, KEYS, APIKEY, TOKEN,
AUTHTOKEN, AUTHORIZATION, SECRET(S), PASSWORD, PASSWD, PASSPHRASE or CREDENTIAL(S)) misses common credential
variables: `PGPASSWORD` (one word), `MYSQL_PWD`, `REDIS_PASS`/`SMTP_PASS`, `GITHUB_PAT`, `SENTRY_DSN`,
`NPM_CONFIG__AUTH`, `DOCKER_AUTH_CONFIG`, and any variable whose value is a URL with credentials
(`DATABASE_URL=postgres://user:pass@host/db`). `CredentialScrub::strips` removes from a provider CLI's or MCP server's
environment only provider keys, secret-named variables and `.env` names, so these reach Claude, Codex, Gemini and the
other CLIs from the shell. The gate policy drops them only where its allowlist does not admit them, and it admits
`NPM_*`, `npm_config_*`, `GO*` and `CARGO_*`: an `NPM_CONFIG__AUTH` or a `GOPROXY` with a password reaches every
check and the bash tool. Nothing registers a shell variable's credential URL with the log scrubber.

Round 2 (35972715e, gap-9462b3) also moved the config loader's redaction to the last-word rule: a free-form key such
as `api_key_prod` or `private_key_hex` is no longer redacted by `config show` or serve's config route, nor refused in
a project `roko.toml`.

## Why it matters

An agent's `env` or `echo $PGPASSWORD` puts the value in the transcript the provider receives and in roko's logs.
Safety audit of round 2, SR2-04 (p2).

## Where

- `crates/roko-core/src/child_env.rs`: `SECRET_SEGMENTS`, `is_secret_env_name`, `is_secret_config_key`,
  `CredentialScrub::strips`, `gate_env_keeps`, `check_env_removal`.
- `crates/roko-fs/src/observability.rs`: `is_env_file_secret` (the URL value test), `RunScrubber::install`.
- `crates/roko-core/src/config/loader.rs`: `is_secret_key`, `redact_secrets_in_toml_keyed`, `visit_secrets`.

## Current state

Found by the round-3 safety audit (static). Checked against 552af8dad: the cases above hold.

## Plan

1. Secret words: add PASS, PWD, PAT, DSN; a word ending in PASSWORD, TOKEN or SECRET is a credential's; AUTH, COOKIE
   and PRIVATE count unless the name ends in a word for where a credential is, whose it is or how it is used
   (`SSH_AUTH_SOCK`, `KEYCLOAK_AUTH_URL`, `AUTH_MODE`, `CARGO_REGISTRIES_PRIVATE_INDEX` stay settings). The exact
   names `PWD` and `OLDPWD` are never secret.
2. URL values: move observability's value test to roko-core (`child_env::is_credential_url`); a child loses a
   variable holding one (`is_secret_env_value`), except a proxy variable, which every child needs to reach the
   network; `RunScrubber::install` registers every such value of roko's environment with the scrubber.
3. Config keys: `private_key`, `api_key` and `auth_token` anywhere in a key make it a secret's, unless it ends in
   `env`.
4. Over-matching guard: `PATH`, `PWD`, `OLDPWD`, `HOME`, `CARGO_*`, `RUSTFLAGS`, an `*_AUTH_URL` without credentials
   and `GIT_*` survive.

## Done when

The verify passes: the new child_env tests (names, config pairs, a provider CLI losing `PGPASSWORD` and a URL with a
password, the over-matching guard, the check policy) and the bash tool's test.

## Notes

The gate env stays an allowlist; a project whose check needs one of these variables names it exactly in
`[gates] env_passthrough` (`[agent] env_passthrough` for agents), which wins over every exclusion.

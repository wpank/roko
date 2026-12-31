+++
id = "find-158fff"
kind = "finding"
title = "CLAUDE.md's command reference misses about 35 live subcommands, and the five config aliases kept for one release (find-026cb8) are two releases old"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/commands"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "d83e1c70a"
source = "round 4 CLI audit, finding CLI-14 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-14"
anchors = ["CLAUDE.md", "crates/roko-cli/src/commands/config_cmd.rs::ConfigCmd"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'renamed(\"config' crates/roko-cli/src && grep -rqw 'fn claude_md_lists_every_command' crates/roko-cli/src && cargo test -p roko-cli --bin roko claude_md_lists_every_command"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:39:56Z"
commit = "2c4fc6ab6"
forced = false
evidence = "eb7275b7a removed config init and wizard, config doctor, set-secret, check-secrets and providers validate with their arms, tests and docs; no consumer runs them (the Hermes plugin runs init and config preset chat-host; no script or published guide names them), and each is now a usage error (config_help_lists_secrets_and_validate_and_the_old_spellings_are_gone). 2c4fc6ab6 added the 45 missing subcommands to the CLAUDE.md reference, and claude_md_lists_every_command walks the clap tree against it: red before (listed 45), green after."
+++

## Problem

CLAUDE.md's "CLI commands reference" (tracked, and loaded into every agent session) missed about 35 live
subcommands, among them commands that write (`doctor clean`, `plan budget raise`, `learn rollback`), and nothing
checked it against the clap tree. The five config aliases that find-026cb8 kept "for one release" (`config init` and
`config wizard`, `config doctor`, `config set-secret`, `config check-secrets`, `config providers validate`) shipped in
two releases (PR #91 and PR #92) and were still there, each with its `renamed(...)` note, its dispatch arm, its tests
and its docs; `config init` also carried its own `--model`, a fourth shadow of a global flag (CLI-04).

## Why it matters

The reference is what agents read to choose a command; the writing commands are the ones they most need to know
about. A promised removal that does not happen becomes permanent surface.

## Where

`CLAUDE.md` ("CLI commands reference"), `crates/roko-cli/src/commands/config_cmd.rs` (`ConfigCmd::{Init, Doctor,
SetSecret, CheckSecrets}`, `ConfigProviderCmd::Validate`, `renamed`), their tests (`main_tests.rs`,
`tests/config_secrets.rs`, `tests/config_validate.rs`, `tests/setup_global.rs`, `tests/cli_fallback.rs`) and docs
(`docs/v3/21-CONFIG.md`, `docs/v3/28-CLI.md`, `docs/v3/depth/00-architecture/configuration-schema.md`,
`crates/roko-execution/README.md`).

## Plan

Remove the five aliases with their arms, tests and docs (no consumer runs them: not the Hermes plugin, which runs
`roko init` and `config preset chat-host`, nor a script, test or published guide). Bring the reference in line with
the clap tree, and add a test that every visible subcommand appears in it, so it cannot drift again.

## Done when

`claude_md_lists_every_command` passes and `rg -n 'renamed\("config' crates/roko-cli/src` finds nothing.

## Notes

Found by the round 4 CLI audit, finding CLI-14 (`tmp/refactor-2026-12-09/r4/audit/cli-consistency.md`).
`plans/qa-workflow-validation` T03 (not run) asked for a script running `roko config doctor`; it names
`roko config validate --quick` now.

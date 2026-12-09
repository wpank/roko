+++
id = "find-026cb8"
kind = "finding"
title = "roko config has 21 subcommands with two secret stores (set-secret vs secrets set), three health checks and three onboarding paths, and main.rs special-cases five of its arms"
status = "open"
triage = "unverified"
severity = "p3"
goal = "core"
size = "L"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-09
source = "audit agent-cmd CMD-10 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/commands/config_cmd.rs::ConfigCmd", "crates/roko-cli/src/config_cmd.rs"]
links = { depends_on = [], blocks = [], related = ["bug-9f4bb6", "gap-17e67c"], supersedes = [], duplicate_of = "" }
+++

## Problem

`config set-secret` ("Store a secret in `~/.roko/.env` as `NAME=VALUE`", config_cmd.rs:153) and `config check-secrets` sit beside `config secrets set|get|list|rotate` ("profile-aware secrets", config_cmd.rs:245, `roko_cli::secrets::dispatch_secrets`). `config doctor` ("basic config health"), `config validate` ("syntax, schema, and semantic references") and `config providers validate` overlap, and `roko doctor` exists too. Onboarding: `roko init`, `roko setup` (calls `cmd_init`, setup.rs:99/196) and `roko config init` (the global-config wizard in src/config_cmd.rs).

## Why it matters

two places write secrets with different rules; three health checks and three onboarding commands to keep consistent; the dispatch in main.rs special-cases five of the 21 arms, so adding one means touching both.

## Where

crates/roko-cli/src/commands/config_cmd.rs (4,394 lines; `ConfigCmd` = Init Show Path Doctor Edit Set SetSecret CheckSecrets Validate Migrate Export Env Providers(8) Models(2) Subscriptions(3) Events Experiments Plugins(5) Secrets(4) Mcp(3) Preset(4)); src/config_cmd.rs (2,993 lines, library); main.rs:2149-2178 (five special-cased arms before `dispatch_config`)

## Current state

Not done in the 2026-12-09 refactor round (RC3 reached CMD-01..06, 08, 12 and 13 on work/refactor-cmd). Note
that work/refactor-cmd already removed the per-command `--workdir`/`--json` fields, the deprecated commands and
the typed-overrides layer, so line numbers in the audit text below have moved.

## Plan

(1) fold `set-secret`/`check-secrets` into `config secrets set` / `config secrets check` and delete the flat pair (keep them as hidden aliases for one release with an `eprintln!` warning). (2) Merge `config doctor` into `config validate` (one report; `--quick` for the cheap part). (3) Make `roko setup` the one interactive onboarding: `config init` becomes `setup --global`. (4) Let `dispatch_config` own every arm, so main.rs has one line `Command::Config { cmd } => commands::config_cmd::dispatch(cli, cmd).await`. (5) Rename the two `config_cmd.rs` files so they differ (`src/config_wizard.rs` for the library one).

## Done when

main_tests parse tests for the kept paths; `rg -n 'SetSecret|CheckSecrets' crates/roko-cli/src` only in the alias shim.

## Notes

Risk: docs and the guide mention `config set-secret` (`rg -n 'set-secret' docs README.md CLAUDE.md`); memory notes `roko config set` writes global config by default (bug-9f4bb6) — keep that fix in view.
Audit: tmp/refactor-2026-12-09/audit/cli-cmd.md CMD-10 (existing: bug-9f4bb6 (config set target), gap-17e67c (inert config knobs)   reverses: none).

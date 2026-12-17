+++
id = "find-026cb8"
kind = "finding"
title = "roko config has 21 subcommands with two secret stores (set-secret vs secrets set), three health checks and three onboarding paths, and main.rs special-cases five of its arms"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "L"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "8de909797"
source = "audit agent-cmd CMD-10 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/commands/config_cmd.rs::ConfigCmd", "crates/roko-cli/src/config_cmd.rs"]
links = { depends_on = [], blocks = [], related = ["bug-9f4bb6", "gap-17e67c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -f crates/roko-cli/src/config_cmd/wizard.rs && ! test -e crates/roko-cli/src/config_cmd.rs && grep -q 'Setup(commands::setup::SetupArgs)' crates/roko-cli/src/main.rs && grep -rqw 'fn cli_parses_setup_global' crates/roko-cli/src && test -f crates/roko-cli/tests/setup_global.rs && cargo test -p roko-cli --bin roko cli_parses_setup_global && cargo test -p roko-cli --test setup_global"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T16:37:47Z"
commit = "8de909797"
forced = false
evidence = "8de909797 and the setup commit before it on work/r2-cli3: roko setup --global is the global-config wizard (commands/setup.rs, SetupArgs and setup_global), config init and config wizard are hidden aliases that print roko setup --global, the no-provider hints name roko setup; src/config_cmd.rs is src/config_cmd/ with one documented module per subcommand and the same API. Checks: cli_parses_setup_global, cli_parses_config_wizard_alias and the config help test pass; tests/setup_global.rs (setup --global writes the global config; config init still does and names its replacement) passes; the 28 config_cmd tests pass in their new modules; config_secrets, config_validate and config_show_redact pass; help of every other command unchanged."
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

2026-12-16 (R2-5, work/r2-cli): step (4) is done: `dispatch_config` owns every `roko config` arm and main.rs
has one line for it (the five `unreachable!` arms are gone). The rest is not, for these reasons. (1) The two
secret commands write different stores: `config set-secret` writes `~/.roko/.env` (loaded into the process
environment at startup), `config secrets set` writes the profile store `.roko/secrets.toml`; folding one into
the other picks which store provider keys live in, which is a design call (and R2-9's config-loader secrets
work is in flight). (2)/(3) change spellings the docs and the guide use (`config set-secret`, `config init`),
so they need the alias plan the lead chooses. (5) The library `config_cmd.rs` holds the config file writers
(`write_checked_config`, `append_checked_config`), validate, migrate, edit and doctor as well as the wizard, so
`config_wizard.rs` would misname it; a split, not a rename, is the fix.

2026-12-17 (R2-16 decide, branch work/r2-decide-config): steps (1) and (2) are done. (1), Will's decision
"provider keys in ~/.roko/.env": `roko config secrets set|get|list|rotate NAME [VALUE]` keeps a provider key in
`~/.roko/.env` (the file every command loads first); `--project` keeps a `namespace.key` secret in
`.roko/secrets.toml` as before; `roko config secrets check` is the old `check-secrets`; `roko setup` and
`config set` of a secret key write through the same `.env` writer (`roko_cli::secrets::set_env_file_var`);
`config set-secret` and `config check-secrets` are hidden aliases that print their replacement (c5fcf7fbf; it
also fixed bug-be0959, `check-secrets` panicking on any `${VAR}`). (2) `roko config validate [--quick]` is the one
config health check (it reports the settings `plan run` ignores, `--quick` leaves out the base URL probes);
`config doctor` runs `validate --quick` and `config providers validate` runs `validate`, both hidden aliases that
print their replacement (abed6554c). Left: (3) one onboarding path: `roko config init` (the global-config wizard,
`run_init_wizard`, eight flags) still sits beside `roko setup` and `roko init`; the plan stays `roko setup --global`
with the wizard's flags and `config init`/`config wizard` as hidden aliases with a notice (README.md's "Config
management" and CLAUDE.md name `config init`; the Hermes plugin runs only `roko init` and `config preset
chat-host`, which stay). (5) the library `src/config_cmd.rs` split is still open. The aliases go after one
release: delete `ConfigCmd::{SetSecret, CheckSecrets, Doctor}` and `ConfigProviderCmd::Validate` then.

2026-12-17 (R2-20, work/r2-cli3): steps (3) and (5) are done. (3) `roko setup --global` is the global-config
wizard, with its flags (`--agent`, `--budget`, `--enable-gates`, `--path`, `--non-interactive`, `--yes`, and the
global `--model`); `config init` and `config wizard` are hidden aliases that print `roko setup --global`; the
no-provider hints (doctor, chat, roko-execution's diagnostics) name `roko setup`. (5) `src/config_cmd.rs` is
`src/config_cmd/`, one documented module per subcommand (wizard, show, validate, write, migrate, edit, set), with
the same public API; the binary's `commands/config_cmd.rs` keeps the name, as the parsing half of the same
commands. CLAUDE.md's CLI table still names `config init` (it runs, as the alias): left for its owner. When the
aliases go, delete `ConfigCmd::Init` too.

## Plan

(1) fold `set-secret`/`check-secrets` into `config secrets set` / `config secrets check` and delete the flat pair (keep them as hidden aliases for one release with an `eprintln!` warning). (2) Merge `config doctor` into `config validate` (one report; `--quick` for the cheap part). (3) Make `roko setup` the one interactive onboarding: `config init` becomes `setup --global`. (4) Let `dispatch_config` own every arm, so main.rs has one line `Command::Config { cmd } => commands::config_cmd::dispatch(cli, cmd).await`. (5) Rename the two `config_cmd.rs` files so they differ (`src/config_wizard.rs` for the library one).

## Done when

main_tests parse tests for the kept paths; `rg -n 'SetSecret|CheckSecrets' crates/roko-cli/src` only in the alias shim.

## Notes

Risk: docs and the guide mention `config set-secret` (`rg -n 'set-secret' docs README.md CLAUDE.md`); memory notes `roko config set` writes global config by default (bug-9f4bb6) — keep that fix in view.
Audit: tmp/refactor-2026-12-09/audit/cli-cmd.md CMD-10 (existing: bug-9f4bb6 (config set target), gap-17e67c (inert config knobs)   reverses: none).

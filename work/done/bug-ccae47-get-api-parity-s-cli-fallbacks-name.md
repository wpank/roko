+++
id = "bug-ccae47"
kind = "bug"
title = "GET /api/parity's CLI fallbacks name a command that does not exist (roko chat --agent) and carry prose no one can type"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-serve/parity"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "d83e1c70a"
source = "round 4 CLI audit, finding CLI-10 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-10"
anchors = ["crates/roko-serve/src/parity.rs::build_parity_matrix", "crates/roko-cli/src/main_tests.rs::parity_cli_fallbacks_are_commands_roko_parses"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn parity_cli_fallbacks_are_commands_roko_parses' crates/roko-cli/src && ! grep -q 'roko chat --agent' crates/roko-serve/src/parity.rs && cargo test -p roko-cli --bin roko parity_cli_fallbacks_are_commands_roko_parses"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:39:39Z"
commit = "bce8900b4"
forced = false
evidence = "bce8900b4: every cli_fallback of build_parity_matrix is a command line with placeholders only. Agent detail names roko agent status --name <id> (roko chat does not exist); the prose is gone; episodes name roko learn episodes and signals roko replay <hash>, which parse. parity_cli_fallbacks_are_commands_roko_parses (roko-cli bin) parses each with try_parse_cli: red before (unexpected argument (live), green after; roko-cli bin suite 432 passed."
+++

## Problem

`GET /api/parity` (`roko_serve::parity::build_parity_matrix`, served by `parity_handler` in
`crates/roko-serve/src/routes/status/health.rs`) tells a client which CLI command shows each dashboard feature. Its
`cli_fallback` for "Agent detail" was `roko chat --agent <id>`, a command that does not exist (`roko chat` is refused
as an unknown subcommand; the chat is `roko agent chat`). Five more rows carried prose inside the command
(`roko plan run <dir> (live output)`, `roko status (agent count)`, `roko replay (walks signal DAG)`, …), which no one
can paste, and `roko replay` for Episodes does not parse (it needs a signal hash; episodes are `roko learn episodes`).
Nothing checked the strings against the clap tree.

## Why it matters

The parity matrix exists so a surface can tell a person what to type; these rows sent them to an error.

## Where

`crates/roko-serve/src/parity.rs` (`build_parity_matrix`, `ParityEntry::cli_fallback`); the check is in roko-cli
(`crates/roko-cli/src/main_tests.rs`), which can parse with the binary's clap tree (`try_parse_cli`).

## Plan

Make every `cli_fallback` a command line (placeholders in `<…>`, no prose), naming the command that shows the
feature's data; add a roko-cli test that parses each one with `try_parse_cli`.

## Done when

`parity_cli_fallbacks_are_commands_roko_parses` passes and no row names `roko chat`.

## Notes

Found by the round 4 CLI audit, finding CLI-10 (`tmp/refactor-2026-12-09/r4/audit/cli-consistency.md`).

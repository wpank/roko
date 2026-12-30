+++
id = "find-9e9384"
kind = "finding"
title = "main.rs says no subcommand declares its own copy of a global flag, but eleven did (diagnose --verbose, vision-loop --model, agent chat --model, acp --config, graph run --quiet, ...)"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/main"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "d83e1c70a"
source = "round 4 CLI audit, finding CLI-04 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-04"
anchors = ["crates/roko-cli/src/main.rs::Cli", "crates/roko-cli/src/agent_serve.rs::AgentCmd"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-ac770a", "bug-ed20cf"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn no_subcommand_declares_a_global_flag' crates/roko-cli/src && grep -rqw 'fn diagnose_takes_the_global_verbose' crates/roko-cli/src && cargo test -p roko-cli --bin roko -- no_subcommand_declares_a_global_flag diagnose_takes_the_global_verbose"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:39:51Z"
commit = "6b010b0ee"
forced = false
evidence = "6b010b0ee: the eleven args with a global id are gone or renamed. diagnose and knowledge query read cli.verbose, agent chat cli.model, acp cli.config, graph run cli.quiet (the global takes -q); the learn efficiency and episodes model filters, never applied, are deleted (bug-ac770a filed for the rest); the route and probes clear positionals have their own ids; vision-loop (b13037f91) and config init (eb7275b7a) went before. no_subcommand_declares_a_global_flag listed all eleven before and passes now, checking globals at every level; diagnose_takes_the_global_verbose was red on -v and passes."
+++

## Problem

`main.rs`'s module doc says the global flags (`--workdir`, `--json`, `--model`, `--verbose`, …) are declared once, on
`Cli`, and "no subcommand declares its own copy, so no command can read one differently or ignore it". The audit
named two that did; a walk of the clap tree found eleven args with a global's id: `diagnose --verbose`, `vision-loop
--model`, `agent chat --model`, the hidden `config init --model`, `acp --config`, `graph run --quiet` (`-q`),
`knowledge query --verbose`, `learn efficiency --model`, `learn episodes --model`, and the positionals
`config models route <MODEL>` and `learn probes clear <MODEL>`, whose field is named `model`.

clap skips a global's definition in a subcommand that has an arg of the same id (`_propagate_global_args`: "already
exists"), so the copy is what parses there, with its own help and shorts: `roko diagnose p -v` was a usage error.
And clap gives the two the one value by id (`propagate_globals`), so the shadow was never a separate flag:
`roko config models route X` set the global model override to X, which the route then reported as forced by
`--model`, and a `roko --model Y config models route X` lost Y.

## Why it matters

The doc's guarantee is why nobody checks a new command for a shadowed global; eleven existed.

## Where

`crates/roko-cli/src/main.rs` (module doc, `Cli::quiet`, `Command::Diagnose` and its arm, the graph arm),
`crates/roko-cli/src/agent_serve.rs` (`AgentCmd::Chat`), `commands/acp.rs` (`AcpArgs`), `commands/graph.rs`
(`GraphCmd::Run`, `cmd_graph`), `commands/knowledge.rs` (`KnowledgeCmd::Query`), `commands/learn.rs`
(`LearnCmd::Efficiency`, `LearnCmd::Episodes`, `ProbesCmd::Clear`), `commands/config_cmd.rs`
(`ConfigModelCmd::Route`), `commands/vision_loop.rs` (bug-166751), `ConfigCmd::Init` (removed with the expired
aliases, find-158fff).

## Plan

Where the copy meant what the global means, delete it and read the global: `diagnose` and `knowledge query` read
`cli.verbose` (gaining `-v`), `agent chat` and `vision-loop` `cli.model`, `acp` `cli.config`, `graph run`
`cli.quiet` (the global gains the short `-q`, which only `graph run` had). The `learn efficiency/episodes` model
filters were never applied (bug-ac770a): delete them. The two positionals keep their field and get their own id
(`route_model`, `probe_model`). Add a test that walks `Cli::command()` and fails on any subcommand arg whose id is
a global's, at any level.

## Done when

`no_subcommand_declares_a_global_flag` passes and `roko diagnose p -v` parses (`diagnose_takes_the_global_verbose`).

## Notes

Found by the round 4 CLI audit, finding CLI-04 (`tmp/refactor-2026-12-09/r4/audit/cli-consistency.md`). The audit
said the shadowed global was dropped; it is not (its value is shared by id), but its definition is.

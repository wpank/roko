+++
id = "q-d0ec63"
kind = "question"
title = "Should every command that deletes or rewrites a store preview by default and act only with --apply (or --yes off a terminal)? Four conventions decide it today (CLI-15)"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli/commands"]
created = 2026-12-31
updated = 2026-12-31
last_verified = 2026-12-31
source = "refactor round 4 CLI audit, CLI-15 (tmp/refactor-2026-12-09/r4/audit/cli-consistency.md)"
anchors = ["crates/roko-cli/src/commands/doctor.rs", "crates/roko-cli/src/commands/knowledge.rs", "crates/roko-cli/src/commands/cache.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }
+++

## Question

Should every roko command that deletes or rewrites a store preview by default and act only when asked?

Today four conventions decide whether a command acts (round 4's CLI audit, CLI-15, in
`tmp/refactor-2026-12-09/r4/audit/cli-consistency.md`):

- **`--apply`, preview by default:** `roko cache prune`, `roko run-index repair`.
- **`--dry-run`, act by default:** `roko knowledge gc` (deletes entries), `knowledge signal-archive`,
  `config migrate`, `config preset`.
- **`--yes`, ask by default:** `roko run --plan`, `config preset`.
- **Nothing at all, acts at once:** `roko doctor clean` (deletes orphaned, `.corrupted` and stale lock files),
  `roko learn rollback <store> --to N`, `roko learn probes clear --all`, `roko agent delete --name X`.

A person or an agent can't tell from a command's name whether it acts, and roko's own agents run CLI commands, so
the default matters for safety.

## Options

1. **One rule (the audit's proposal):** a command that deletes or rewrites a store previews by default and acts with
   `--apply`; on a terminal it may ask instead, and off one it needs `--yes`. `--dry-run` stays an accepted no-op
   for one release where the default flips. Written in CONTRIBUTING.md, with a test per command that its default
   changes no file. It changes defaults people use, so it goes in the release notes.
2. **Leave the conventions as they are**, and only make `doctor clean`, `learn rollback` and `learn probes clear
   --all` take `--yes` off a terminal.
3. **Leave everything as it is.**

## Why it matters

A default that acts is the one an agent or a script hits by accident; `roko cache prune` is the only store-rewriting
command whose default is safe today.

## Where

- `crates/roko-cli/src/commands/cache.rs`, `commands/run_index.rs`, `commands/knowledge.rs`, `commands/config_cmd.rs`,
  `commands/config_preset.rs`, `commands/run_cmd.rs`, `commands/doctor.rs`, `commands/learn.rs`, `agent_serve.rs`.

## Done when

- [ ] Will has chosen, and the choice is recorded here (and a fix item filed if it is option 1 or 2).

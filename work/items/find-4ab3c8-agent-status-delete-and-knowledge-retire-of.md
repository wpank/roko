+++
id = "find-4ab3c8"
kind = "finding"
title = "agent status/delete and knowledge retire of an unknown name still exit 2 (library lookups, and agent's hint says run roko init); effects show, history, resume and knowledge dream report print their failure by hand, with no error document under --json (find-d93b6c remainder)"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "find-d93b6c worker, round 4 wave 3 (2026-12-30)"
discovered_from = "find-d93b6c"
anchors = ["crates/roko-cli/src/agent_serve.rs", "crates/roko-neuro/src/knowledge_store/retire.rs", "crates/roko-cli/src/commands/effects.rs", "crates/roko-cli/src/commands/history.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["find-d93b6c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "cargo build -p roko-cli --bin roko && d=$(mktemp -d) && mkdir -p \"$d/.roko\" && (HOME=\"$d\" target/debug/roko --workdir \"$d\" agent status --name nosuch >/dev/null 2>&1; test $? -eq 1) && (HOME=\"$d\" target/debug/roko --workdir \"$d\" knowledge retire nosuch --reason x >/dev/null 2>&1; test $? -eq 1) && HOME=\"$d\" target/debug/roko --workdir \"$d\" --json effects show nosuch 2>/dev/null | python3 -c 'import json, sys; assert \"error\" in json.load(sys.stdin)'"
+++

## Problem

find-d93b6c moved the lookups in `crates/roko-cli/src/commands/` onto
`CommandFailure::not_found` (exit 1, a hint, the code `not_found`). Some lookups and failures it did
not reach, because their error comes from library code or is printed by hand:

- `roko agent status --name <unknown>` and `agent delete --name <unknown>` exit 2 ("agent 'x' not
  found (no manifest at …)", from `crates/roko-cli/src/agent_serve.rs`), and `error_hint` adds a
  wrong hint, "run `roko init` to create a workspace", because the message names `.roko/` and "not
  found".
- `roko knowledge retire <unknown id> --reason …` exits 2 ("no knowledge entry `x` in …", a `bail!`
  in `crates/roko-neuro/src/knowledge_store/retire.rs`).
- `roko effects show <unknown>` ("no effect x"), `roko history <unknown>` ("session not found"),
  `roko resume <unknown run>` and `roko knowledge dream report` without a provider exit 1, but print
  their failure by hand: no `error:` prefix for some, and under `--json` nothing on stdout, where the
  contract puts the error document.

## Why it matters

A script keyed on exit 2 as "the system is down" retries a typo; one reading `--json` gets an empty
stdout for a failure. The wrong `roko init` hint sends a person to re-initialize a workspace that is
fine.

## Where

`crates/roko-cli/src/agent_serve.rs` (the agent manifest lookups), the `knowledge retire` handler in
`crates/roko-cli/src/commands/knowledge.rs` (or a typed not-found error from
`KnowledgeStore::retire`), `crates/roko-cli/src/commands/effects.rs`, `commands/history.rs`, the
`resume` handler in `commands/plan.rs`, the dream report in `commands/knowledge.rs`.

## Plan

Return `CommandFailure::not_found(…).with_hint(…)` for each lookup (the agent list, `roko knowledge
query`, `roko effects list`, `roko history`, `roko status`), and turn each hand-printed failure into
a returned `CommandFailure`, so `main` reports it once, on stderr and under `--json` as the document.

## Done when

The `[[verify]]` passes: `agent status` and `knowledge retire` of an unknown name exit 1 and print
the error document under `--json`.

## Notes

Found by the find-d93b6c worker (round 4 wave 3, branch `work/r4-cli-exits`), which kept its change
to `commands/` as that item scoped it; `agent_serve.rs` is near the agent chat code another wave-3
worker changed.

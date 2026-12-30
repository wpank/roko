+++
id = "find-016fe2"
kind = "finding"
title = "Thirteen read-only commands still print text, or nothing, under --json: learn playbooks/sections/experiments list, knowledge custody list and dream journal, five config views, explain, graph show, daemon status (find-595223 remainder)"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "find-595223 worker probe, round 4 wave 3 (2026-12-30)"
discovered_from = "find-595223"
anchors = ["crates/roko-cli/src/commands/learn.rs", "crates/roko-cli/src/commands/config_cmd.rs", "crates/roko-cli/src/commands/graph.rs::cmd_graph_show", "crates/roko-cli/src/cli_output.rs::CommandFailure"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["find-595223"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "cargo build -p roko-cli --bin roko && d=$(mktemp -d) && mkdir -p \"$d/.roko\" && touch \"$d/roko.toml\" && for c in 'learn playbooks' 'learn sections' 'learn experiments list' 'knowledge custody list' 'knowledge dream journal' 'config show' 'config path' 'config providers list' 'config models list' 'config secrets list' 'daemon status'; do HOME=\"$d\" target/debug/roko --workdir \"$d\" --json $c 2>/dev/null | python3 -c 'import json, sys; json.load(sys.stdin)' || exit 1; done"
+++

## Problem

`--json` is a global flag, so every command accepts it. find-595223 gave `whoami`, `logout`,
`login --api-key --check`, the `index` commands and `run --dry-run` a JSON form, and made `setup`,
`init`, `dashboard`, `demo` and an asking `login` refuse the flag (`CommandFailure::json_unsupported`,
exit 1). A probe of the read-only commands in a scratch workspace on the branch that did it
(`work/r4-cli-exits`) finds these still printing text, or nothing, under `--json` and exiting 0:

- `roko learn playbooks`, `learn sections`, `learn experiments list`: their empty state prints text
  ("Playbook store: empty", "Section outcomes: no data", "No experiments found").
- `roko knowledge custody list` (nothing on stdout), `knowledge dream journal` (text).
- `roko config show`, `config path`, `config providers list`, `config models list`,
  `config secrets list`.
- `roko explain <topic>`, `roko graph show <file>`, `roko daemon status`.

## Why it matters

A script that asks for JSON gets text it cannot parse, with exit 0: the `--json` contract in
`docs/v3/28-CLI.md` ("Exit codes") promises a JSON answer, the error document, or the
`json_unsupported` refusal.

## Where

The handlers of the commands above in `crates/roko-cli/src/commands/` (`learn.rs`, `knowledge.rs`,
`config_cmd.rs`, `util.rs` or `explain.rs`, `graph.rs::cmd_graph_show`, `server.rs` for the daemon);
`crates/roko-cli/src/cli_output.rs::CommandFailure::json_unsupported` is the refusal.

## Plan

For each: a view a script reads (the `learn` and `config` lists, `graph show`, `daemon status`,
`custody list`, `dream journal`) gets a JSON form, its empty state included (`[]` or a document with
the empty list); a page for a person (`explain`) refuses `--json` with `json_unsupported`, as
find-595223 did for `setup` and `dashboard`.

## Done when

The `[[verify]]` passes: each command listed prints one JSON document under `--json`.

## Notes

Found by the find-595223 worker (round 4 wave 3, branch `work/r4-cli-exits`) with a probe that ran
79 read-only commands under `--json` and parsed their stdout; these are the ones left. `knowledge
dream report` without a provider exits 1 with its failure only on stderr (see the companion item on
hand-printed failures).

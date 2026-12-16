+++
id = "find-794ad5"
kind = "finding"
title = "roko's --resume, --effort, --role and --headless are global flags that most commands ignore and plan run rejects by hand"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "a7cbe0c44"
source = "audit agent-cmd CMD-07 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/main.rs::Cli", "crates/roko-cli/src/commands/plan.rs::graph_unsupported_flags"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn agent_flags_parse_only_where_they_apply' crates/roko-cli/src/ && cargo test -p roko-cli --bin roko agent_flags_parse_only_where_they_apply"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T15:39:28Z"
commit = "a7cbe0c44"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-16T15:15:20Z"
forced = false
evidence = "a7cbe0c44 (tests fixed in 7f39f3e2e; a flag given before its subcommand is named in the error since adf8d43ab): --role and --effort (AgentArgs, env ROKO_ROLE/ROKO_EFFORT) live on run and research, --resume on research, --role on config providers test and models route; --headless (roko daemon start) is gone; graph_unsupported_flags lost its two arms. main_tests agent_flags_parse_only_where_they_apply: plan run --effort is an UnknownArgument error, run --effort high parses; bin suite 422 passed."
+++

## Problem

`--resume` ("Resume a previous session by ID") and `--effort` are declared `global = true`, so clap accepts them on every subcommand; `plan run` stops on them ("`--resume <session>` resumes an agent session; resume a plan run with ..."), `run_cmd.rs:481-484` and `util.rs:514-517` read them, and the other ~55 commands ignore them silently. `--role` ("Set the agent role / persona") is read only to label run requests (run_cmd.rs:481) while the config wizard says "no config key sets the agent persona since `[prompt] role` was removed" (src/config_cmd.rs:38-40). `--headless` ("Run as a headless daemon", main.rs:336-338) is read only when no subcommand is given (main.rs:1920), so `roko --headless plan run ...` ignores it.

## Why it matters

flags that look global but work in two places invite wrong assumptions; `plan run` needs a hand-written rejection list (gap-d60281) because clap cannot reject them.

## Where

main.rs:282-365 (`Cli`), main.rs:2450-2460 (`GlobalCliFlags`), main.rs:2517-2537 (env fallbacks), commands/plan.rs:3458-3498 (`graph_unsupported_flags` rejects `--resume <session>` and `--effort`)

## Current state

Not done in the 2026-12-09 refactor round (RC3 reached CMD-01..06, 08, 12 and 13 on work/refactor-cmd). Note
that work/refactor-cmd already removed the per-command `--workdir`/`--json` fields, the deprecated commands and
the typed-overrides layer, so line numbers in the audit text below have moved.

## Plan

make `--resume`, `--effort`, `--role` and `--headless` non-global and declare them only on the commands that read them (`run`, the one-shot/pipe path). Then delete their arms from `graph_unsupported_flags`. Keep `--config`, `--repo`, `--json`, `--quiet`, `--verbose`, `--color`, `--log-format`, `--model`, `--timing`, `--no-serve` global.

## Done when

main_tests parse tests: `roko plan run --effort high plans/x` is a usage error; `roko run --effort high "a b"` parses.

## Notes

Risk: scripts that pass `--effort` before the subcommand (`roko --effort high run ...`) break; keep the env fallbacks (main.rs:2517-2537).
Audit: tmp/refactor-2026-12-09/audit/cli-cmd.md CMD-07 (existing: none   reverses: none).

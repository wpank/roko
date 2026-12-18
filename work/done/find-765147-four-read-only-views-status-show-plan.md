+++
id = "find-765147"
kind = "finding"
title = "Four read-only views (status, show, plan status, diagnose) walk .roko/ each their own way and can disagree on spend; learn gates, learn knowledge-stats and config experiments duplicate other views"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "L"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "2dd338184"
source = "audit agent-cmd CMD-09 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/commands/show.rs", "crates/roko-cli/src/commands/status.rs::cmd_status", "crates/roko-cli/src/commands/learn.rs::LearnCmd"]
links = { depends_on = [], blocks = [], related = ["bug-2839c4", "bug-df0e79"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'spent_usd: checkpoint.spent_usd()' crates/roko-cli/src/commands/diagnose.rs && grep -q 'costs_path()' crates/roko-cli/src/commands/diagnose.rs && cargo test -p roko-cli --lib plan_status_reads_like_the_glass"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T12:33:13Z"
commit = "2dd338184"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "L"
claimed_at = "2026-12-17T10:40:59Z"
forced = false
evidence = "One SPENT: status and show costs read runs through status_view::collect, plan status and diagnose through diagnose::build_report, both from CheckpointInspection::spent_usd; diagnose --json graph_run.spent_usd and run_state.total_cost_usd are SPENT and total_cost_usd the plan calls in the cost ledger (2dd338184); plan_status_reads_like_the_glass (red first: 0.15 vs 0.84) pins one figure for a running fixture run across status, plan status and diagnose --json. config experiments went this round (find-2b05a1); learn gates and learn knowledge-stats stay, kept on purpose by round v8 (gap-cb1a87), the lead s call"
+++

## Problem

`show` reads costs from `.roko/learn/efficiency.jsonl` (show.rs:1371 "No {kind} cost events in .roko/learn/efficiency.jsonl"), while `status --details` reads `.roko/learn/costs.jsonl` through `CostsLog` (util.rs:799-833), so the two can disagree on spend (the design system's "SPENT means one thing", memory: run_readings_one_definition). `show` (overview, costs, agents, knowledge, plans, learning, history, work id), `status` (running/last runs/next + internals), `plan status` (one plan's last run) and `diagnose` (one plan's failure) have no shared model; each walks `.roko/` itself.

## Why it matters

~8,000 lines of overlapping read paths; numbers disagree between commands; users cannot tell which command answers "what did this cost / what failed".

## Where

`roko status` (commands/util.rs:694-1285, 590 lines; status.rs is a 3-line re-export), `roko show` (commands/show.rs, 2,134 lines), `roko plan status` (commands/plan.rs), `roko diagnose` (commands/diagnose.rs, 5,161 lines, library code); duplicates: `learn gates` (learn.rs:625) = `learn inspect gates` (learn.rs:1241) ⊂ `show learning` ⊂ `status --details`; `learn knowledge-stats` (learn.rs:632) vs `knowledge stats` (knowledge.rs:382); `config experiments` ("model A/B experiments", config_cmd.rs:233) vs `learn experiments` ("prompt A/B experiments", learn.rs:26)

## Current state

Not done in the 2026-12-09 refactor round (RC3 reached CMD-01..06, 08, 12 and 13 on work/refactor-cmd). Note
that work/refactor-cmd already removed the per-command `--workdir`/`--json` fields, the deprecated commands and
the typed-overrides layer, so line numbers in the audit text below have moved.

2026-12-16 (R2-5, work/r2-cli, 513ba293b): one SPENT for the checkpoint readers. `CheckpointInspection::spent_usd`
(settled spend plus the open tries' held calls from one commit, design system §4.8) is what `roko status`,
`roko plan status` and `roko diagnose` read; status read the settled spend alone before, so a running run read
$0.15 there and $0.84 in plan status (`plan_status_reads_like_the_glass` now asserts both). The money, percent
and time formats are shared too (find-6d8372, d9f377879). What remains: `show` still reads spend from
`.roko/learn/efficiency.jsonl` (costs by model/task/day) and `run_metrics.jsonl` (recent runs), and `status
--details` plus the today/month figures from `costs.jsonl`, so `show costs` can still disagree with `status`;
there is no shared `workspace_view` module yet; `diagnose --json`'s `total_cost_usd` and `graph_run.spent_usd`
are the settled ledger, not SPENT. `learn gates` and `learn knowledge-stats` are not deleted: round v8's
learn views (gap-cb1a87) kept `knowledge-stats` as one of the learn family on purpose, so whether they go is
for the lead. `config experiments` (model A/B) vs `learn experiments` (prompt A/B) is still undecided.

2026-12-16 (R2-12, work/r2-chat): `roko show` reads spend where `roko status` does. Its summary, by
model/task/day, overview total, work-item and plan costs come from the cost ledger (`.roko/learn/costs.jsonl`, one
row per call), and its recent runs are `status_view::collect`'s runs with the SPENT `roko status` and `roko plan
status` show; it reads no spend from efficiency.jsonl or run-metrics.jsonl any more (the gate pass rate still comes
from the efficiency log's verdicts). Still open: a shared `workspace_view` module, `diagnose --json`'s
`total_cost_usd` and `graph_run.spent_usd` (the settled ledger, not SPENT), and the lead's calls on `learn gates`,
`learn knowledge-stats` and the two experiments commands.

## Plan

settle on three verbs and one data layer: `status` (workspace now: running, recent runs, next), `plan status <plan>` (one plan; `diagnose` becomes `plan status --why`, or stays as an alias), `show <subject>` (history and learning state). Move the readers into one library module (e.g. `roko_cli::workspace_view` built on `status_view` and the run records) that all of them call, with SPENT from one source. Delete `learn gates` (keep `learn inspect gates`), `learn knowledge-stats` (keep `knowledge stats`), and fold `status --details`'s cost and threshold sections into `show costs` / `show learning`. Decide whether model A/B (`config experiments`) and prompt A/B (`learn experiments`) are one experiments store; if not, rename one so the names say which.

## Done when

the CLI view integration tests (`rg -ln 'show costs|status --details|learn gates' crates/*/tests`, memory: cli_view_text_needs_integration_tests) updated; one SPENT figure for a fixture run from `status`, `show costs` and `plan status`.

## Notes

Risk: CLI text changes break integration tests and the TUI if it shares renderers; the Hermes plugin reads MCP `run_status`, not these commands.
Audit: tmp/refactor-2026-12-09/audit/cli-cmd.md CMD-09 (existing: bug-2839c4 and bug-df0e79 touch `roko show` numbers; run_readings work (gap-2cd0ec, bug-29f52f) reverses: none).

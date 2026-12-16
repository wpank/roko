+++
id = "find-655406"
kind = "finding"
title = "roko backlog still drives the frozen tmp/backlog/; its one live subcommand (audit, plan TOML vs Graph runs) belongs under roko plan"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "a5f1b8207"
source = "audit agent-cmd CMD-11 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/commands/backlog.rs", "crates/roko-cli/src/commands/plan.rs::PlanCmd"]
links = { depends_on = [], blocks = [], related = ["gap-082a14"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'tmp/backlog|DEFAULT_BACKLOG_DIR' crates/roko-cli/src && grep -qw 'fn cmd_plan_audit' crates/roko-cli/src/commands/plan_audit.rs && cargo test -p roko-cli --bin roko plan_audit"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:22:41Z"
commit = "853c874b8"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-16T15:15:20Z"
forced = false
evidence = "853c874b8: backlog audit is roko plan audit (commands/plan_audit.rs, its 7 audit tests kept); backlog list, mark-done, plan generate --from-backlog, plan_generate's backlog helpers and --fix-safe (which repaired only tmp/backlog/00-INDEX.md) are deleted; rg -n 'tmp/backlog|DEFAULT_BACKLOG_DIR' crates/roko-cli/src is empty; CLAUDE.md and docs name roko plan audit."
+++

## Problem

module doc: "`list` reads the markdown specs in `tmp/backlog/<N>-*.md` ... and `mark-done` writes a status line"; work/README.md:8: "This folder replaces `tmp/backlog/` and `.roko/GAPS.md`, which are frozen." `mark-done` writes into the frozen folder. `backlog audit` has nothing to do with the backlog: it "reconciles plan TOML status against the Graph runs on record" (`.roko/state/graph/`). `tmp/` is gitignored, so a fresh clone has no backlog at all. The `--from-backlog` loop reports per-id failures with `tracing::error!`/`info!` (invisible, see CMD-02).

## Why it matters

a top-level command advertised in `--help` and CLAUDE.md for a retired system; the useful audit is hidden under the wrong noun; CLAUDE.md priority 3 plans a `roko work` CLI that "extends `roko backlog`".

## Where

crates/roko-cli/src/commands/backlog.rs (1,334 lines), main.rs:866-871, commands/plan.rs:1463-1540 (`plan generate --from-backlog`), `roko_cli::plan_generate::DEFAULT_BACKLOG_DIR`

## Current state

Not done in the 2026-12-09 refactor round (RC3 reached CMD-01..06, 08, 12 and 13 on work/refactor-cmd). Note
that work/refactor-cmd already removed the per-command `--workdir`/`--json` fields, the deprecated commands and
the typed-overrides layer, so line numbers in the audit text below have moved.

## Plan

move `backlog audit` to `roko plan audit` (same code, `--fix-safe` included). Delete `backlog list`, `backlog mark-done` and `plan generate --from-backlog` (or re-point `--from-backlog` at `work/items/<id>` if the `roko work` CLI is wanted; that is a product decision for Will). Remove the CLAUDE.md row.

## Done when

`rg -n 'tmp/backlog|DEFAULT_BACKLOG_DIR' crates/roko-cli/src` empty; `roko plan audit` passes the existing audit tests moved from backlog.rs.

## Notes

Risk: scripts calling `roko backlog audit` (check tools/ and .github); gap-082a14 (Graph runs never write task status back to tasks.toml) is the reason the audit finds mismatches — fix that and most audit codes go away.
Audit: tmp/refactor-2026-12-09/audit/cli-cmd.md CMD-11 (existing: gap-082a14   reverses: none).

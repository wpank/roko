+++
id = "gap-31d286"
kind = "gap"
title = "docs/v3 still describes the safety machinery find-2acc74 deleted: AgentWarrant, the safety budget, the temporal monitor, AllowlistGuard and SpendingLimiter"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "55320c105"
source = "refactor round 2 (R2-N1 docs) while closing gap-904c78"
discovered_from = "gap-904c78"
anchors = ["docs/v3/12-SAFETY.md", "docs/v3/depth/05-agent/safety-layer.md", "docs/v3/depth/12-safety/adaptive-risk.md", "docs/v3/depth/12-safety/temporal-logic.md"]
lane = "docs"
links = { depends_on = ["gap-5a09e2"], blocks = [], related = ["find-2acc74", "gap-904c78", "gap-5a09e2"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'AgentWarrant|SafetyBudgetTracker|TemporalMonitor|AllowlistGuard|SpendingLimiter|OperationalConfidenceTracker|safety/(risk|temporal|allowlist|spending)[.]rs' docs/v3 && python3 tools/docs_integrity/check_markdown_links.py"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T15:32:36Z"
commit = "55320c105"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:16:16Z"
forced = false
evidence = "docs/v3 describes the safety layer as it is (55320c105): 12-SAFETY.md sections 3, 8.2, 12 and 14 cover check_plugin_tier, the real AgentContract and restricted contract, the per-turn caps and plan budget, and say no temporal logic runs; safety-layer.md and permits-allowlists.md match the code and the one tool policy; adaptive-risk.md and the 17-/18- copies are deleted, capability-tokens.md and temporal-logic.md are marked design only. The verify grep finds nothing and check_markdown_links.py passes; Docs Lint stale-phrase and citation steps pass."
+++

## Problem

find-2acc74 (`f1386baaf`, 2026-12-09) deleted the safety machinery production never switched on: the OCaps warrant
(`AgentWarrant`), the adaptive safety budget (`safety/risk.rs`: `SafetyBudgetTracker`, `OperationalConfidenceTracker`,
the Kelly and irreversibility helpers), the temporal monitor (`safety/temporal.rs`: `TemporalMonitor`, `LtlProperty`),
`safety/allowlist.rs` (`AllowlistGuard`) and `safety/spending.rs` (`SpendingLimiter`). docs/v3, the canonical tree,
still describes all of them as live controls, in about 58 lines over 11 pages:

- `docs/v3/12-SAFETY.md`: sections 3.2 (AgentWarrant), 8.3 (AllowlistGuard), 9.3 (Temporal Monitoring), 12.1-12.4
  (Safety Budget, Operational Confidence, Irreversibility Scoring, Spending Limits);
- `docs/v3/depth/05-agent/safety-layer.md` and its near-copy `18-safety-policies.md`: the status banner ("temporal
  monitoring ... live"), the "Temporal Monitoring" and "Safety Budget" sections, the "Additional Safety Submodules"
  rows `allowlist`, `risk`, `spending` and `capabilities` (AgentWarrant), and the "Implementation Sources" rows
  `temporal.rs`, `risk.rs` and `capabilities.rs` (AgentWarrant);
- `docs/v3/depth/12-safety/adaptive-risk.md`, `capability-tokens.md`, `temporal-logic.md`, `taint-tracking-ifc.md`,
  `mev-protection.md`, `docs/v3/depth/19-tools/safety-hooks.md`, `docs/v3/depth/00-architecture/five-layer-taxonomy.md`
  and `naming-and-glossary.md`.

`grep -rnE 'AgentWarrant|SafetyBudgetTracker|TemporalMonitor|AllowlistGuard|SpendingLimiter|OperationalConfidenceTracker|safety/(risk|temporal|allowlist|spending)\.rs' docs/v3`
lists the lines.

## Why it matters

Readers of the canonical docs look for controls that do not exist and trust protections roko does not have (a spending
limiter, an adaptive risk budget, LTL monitoring of tool calls). That is the failure find-2acc74 named for the code
("reads like a control that runs").

## Where

The pages above; the code facts are in `crates/roko-agent/src/safety/mod.rs` (the `SafetyLayer` and its module list)
and `crates/roko-agent/src/dispatcher/production_safety_chain.rs` (the stages that run).

## Current state

gap-904c78 (refactor round 2, worker R2-N1) rewrote the shell-command parts of these pages (BashPolicy, GitPolicy and
the Python guard became the one `check_shell_command` policy) and left the rest alone. gap-5a09e2 (open, r2-safety) is
reshaping the seven layers that decide whether a tool may run; describe the result after it merges.

## Plan

1. After gap-5a09e2 merges, delete the sections and rows that describe the deleted types, rather than rewriting them
   as plans; where a page's subject is a deleted mechanism (`adaptive-risk.md`, `temporal-logic.md`,
   `capability-tokens.md`), either delete the page and its sidebar entry (`docs/v3/.vitepress/config.ts`) or reduce
   it to the research background with one line saying roko does not implement it.
2. `depth/05-agent/18-safety-policies.md` and `17-dispatcher-architecture.md` are near-copies of `safety-layer.md` and
   `dispatcher-architecture.md`, which the sidebar lists; nothing outside the copies links them (as with the other
   numbered pages `09-` to `19-` in that directory). Delete the copies, so a fix lands once.

## Done when

The verify passes, and the link check and Docs Lint still pass.

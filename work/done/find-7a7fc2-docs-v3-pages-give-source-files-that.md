+++
id = "find-7a7fc2"
kind = "finding"
title = "docs/v3 pages give source files that refactor rounds 1 to 3 deleted as live sources"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs/v3"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "a70df3268"
source = "audit orphans ORPH-50 (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-50"
anchors = ["docs/v3/38-SIGNAL-ANALYSIS.md", "docs/v3/31-SELF-HOSTING.md", "docs/v3/depth/31-self-hosting/02-replan-loop.md", "docs/v3/depth/06-composition/symbol-resolution.md", "docs/v3/depth/17-groups/privacy-filtering.md", "docs/v3/depth/04-execution/runtime-harness.md", "docs/v3/depth/23-payments/budget-enforcement.md", "docs/v3/depth/09-memory/knowledge-store-neurostore.md", "docs/v3/depth/00-architecture/cognitive-energy-model.md", "crates/roko-gate/src/agent_judge.rs::parse_judge_score"]
lane = "docs"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'quality_judge' docs/v3 crates/roko-gate/src && ! grep -q 'BUILT-UNWIRED' docs/v3/31-SELF-HOSTING.md docs/v3/depth/31-self-hosting/02-replan-loop.md && ! grep -q 'Source: .crates/roko-compose/src/symbol_resolver.rs. --' docs/v3/depth/06-composition/symbol-resolution.md && ! grep -q '^// crates/roko-primitives/src/hdc_migration.rs' docs/v3/depth/09-memory/knowledge-store-neurostore.md && ! grep -q '^.crates/roko-execution/src/builder.rs.$' docs/v3/depth/04-execution/runtime-harness.md && ! grep -q 'provides a standalone USD-denominated energy model' docs/v3/depth/00-architecture/cognitive-energy-model.md && python3 tools/docs_integrity/check_markdown_links.py"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:02:39Z"
commit = "1f564bd62"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "1f564bd62 makes each page describe the code as it is (+65/-59 lines). Re-running the audit deleted-file scan at 72adfe066 found the audit pages plus cognitive-energy-model (roko-runtime energy.rs, 56202b327) and the roko-std scorer.rs row in signal-scoring-dimensions (983854c3f). quality_judge.rs (0403958e0): the LLM-judge rung (roko-gate llm_judge_gate.rs, agent_judge.rs) in 38-SIGNAL-ANALYSIS and prompt-security, the c-factor module in 16-COORDINATION and collective-intelligence metrics, roko-compose scorers in signal-scoring-dimensions, and agent_judge.rs doc no longer claims a copy. replan_controller.rs (192d14d20): 31-SELF-HOSTING, 02-replan-loop and 08-LEARNING say it was deleted and the sections are design. group_context_bidder.rs and symbol_resolver.rs (55353028b): privacy-filtering section 3 and symbol-resolution status say no code implements them; the status table stops calling them implemented. builder.rs and guards.rs (fcce1cf84): runtime-harness names run_graph_plan and drive_controller, budget-enforcement the spend ceilings. hdc_migration.rs and energy.rs: deleted. Part 1 additions were fixed on main or name live files (GraduationCell, plan_mutation.rs are ORPH-08). The re-run scan, this branch own deletions included, lists only pages that say the file is gone; check_markdown_links.py, check_member_readmes.py and crate_graph.py --check pass; verify passes."
+++

## Problem

docs/v3 pages give source files that refactor rounds 1 to 3 deleted as live sources, without saying so (orphans audit
ORPH-50). Re-run at main (72adfe066), the audit's deleted-file scan (every `.rs` file deleted since 336650bb7, looked up
in docs/v3) finds, outside the pages that already carry a removal note:

- `crates/roko-learn/src/quality_judge.rs` (deleted in 0403958e0): 38-SIGNAL-ANALYSIS, 16-COORDINATION,
  depth/16-coordination/12-collective-intelligence-metrics ("Wired"), depth/12-safety/prompt-security,
  depth/01-signal/signal-scoring-dimensions; also roko-gate's `agent_judge.rs` doc comment;
- `crates/roko-execution/src/replan_controller.rs` (192d14d20): 31-SELF-HOSTING ("is built and tested"),
  depth/31-self-hosting/02-replan-loop, 08-LEARNING ("has no caller");
- `crates/roko-compose/src/group_context_bidder.rs` and `symbol_resolver.rs` (55353028b):
  depth/17-groups/privacy-filtering, depth/06-composition/symbol-resolution (whose status table calls the resolver
  "Implemented");
- `crates/roko-execution/src/builder.rs` and `guards.rs` (fcce1cf84): depth/04-execution/runtime-harness,
  depth/23-payments/budget-enforcement;
- `crates/roko-primitives/src/hdc_migration.rs` (a867eb828): depth/09-memory/knowledge-store-neurostore;
- `crates/roko-runtime/src/energy.rs` (56202b327, not in the audit): depth/00-architecture/cognitive-energy-model;
- `crates/roko-std/src/scorer.rs` (983854c3f, round 3): depth/01-signal/signal-scoring-dimensions.

The audit's Part 1 additions are already fixed on main (05-AGENT's `McpLaunch`, 30-CONDUCTOR's `SelfHealingPolicy`)
or name files that still exist (02-CELL's `GraduationCell` and roko-execution's README `plan_mutation.rs`, ORPH-08's).

## Why it matters

docs/v3 is the canonical reference (Will's decision of 2026-12-10). A page that names a deleted file as its source
sends agents looking for it, and the next one may rebuild it.

## Where

The pages above, and `crates/roko-gate/src/agent_judge.rs`'s doc comment.

## Plan

Describe each page's code as it is: point a source row at the code that does the job now (the LLM-judge rung, the
c-factor module, the spend ceilings, `run_graph_plan`, roko-index's symbol lookup), or say the file was deleted and the
section describes a design. Re-run the scan.

## Done when

The `[[verify]]` passes, the docs link checker passes, and the re-run scan lists only pages that say the file is gone.

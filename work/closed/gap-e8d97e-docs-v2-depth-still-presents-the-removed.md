+++
id = "gap-e8d97e"
kind = "gap"
title = "docs/v2-depth still presents the removed PRD pipeline as current"
status = "superseded"
triage = "verified"
severity = "p3"
size = "M"
subsystem = ["docs"]
created = 2026-10-02
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "bff7538ef"
source = "tmp/workflow-audit (roko-7d migration, 2026-10-02)"
discovered_from = "audit:tmp/workflow-audit/"
anchors = ["docs/v2-depth/02-block/enrichment-pipeline.md", "docs/v2-depth/00-index/05-vision-and-positioning.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rlE 'roko prd|/api/prds|auto_plan|PRD publish|PRD published|PrdExtract|PRD [Ee]xtract|PRD Requirements|PRD -> [Pp]lan|\\.roko/prd' docs/v2-depth --include='*.md' | grep -v RESEARCH-PROMPT | grep -q ."

[closed]
at = 2026-12-10
at_ts = "2026-12-10T19:38:49Z"
commit = "bff7538ef"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "Superseded by gap-2339aa. Will made docs/v3 the canonical docs tree on 2026-12-10 and docs/v2-depth moved to docs/archive/v2-depth (bff7538ef), an archived tree that is not maintained: docs/archive/README.md says so and that the code is right where a page disagrees. The canonical tree no longer presents the PRD pipeline as current (workflow-audit migration, 2026-10-02), and docs/v2, where the 19-CONFIG note pointed, now carries a superseded banner on every page."
+++

## Problem

`docs/v2-depth/` still describes the removed PRD pipeline as current in 18 files: for example the enrichment
pipeline's PRD step (`02-block/enrichment-pipeline.md`), PRD-driven replanning
(`03-graph/plan-phases-and-actions.md`: "the task list is regenerated from the PRD"), the `/api/prds` routes
(`16-surfaces/05-http-api-and-realtime.md`) and PRD publish subscriptions
(`20-deployment/02-daemon-and-subscription-system.md`). The PRD pipeline, `roko prd`, `/api/prds*` and the
`[prd]` config were removed on 2026-10-02 (`tmp/workflow-audit/`).

## Why it matters

Readers and agents that search the docs find the PRD flow described as the way roko works.

## Where

`grep -rl PRD docs/v2-depth --include='*.md'` (18 files on 2026-10-02, including six `RESEARCH-PROMPT-*.md`
prompts that may be kept as historical inputs).

## Current state

The workflow-audit migration updated `docs/v3/` (72 files), `docs/v2/` (API-REFERENCE, CLI-REFERENCE,
INTEGRATION-GUIDE and the chapter files) and two `docs/v2-depth/` files.

## Plan

For each file: reword the PRD step as "the plan's request or spec" where the mechanism survives (the 8,000-character
source cut now applies to the request), or mark the section historical where it does not (publish, Atelier,
`/api/prds`). Leave `RESEARCH-PROMPT-*.md` as they are, with a one-line historical note.

## Done when

- No non-prompt v2-depth file presents the PRD pipeline as current. Verify:
  `! grep -rlE 'roko prd|/api/prds|auto_plan|PRD publish|PRD published|PrdExtract|PRD [Ee]xtract|PRD Requirements|PRD -> [Pp]lan|\.roko/prd' docs/v2-depth --include='*.md' | grep -v RESEARCH-PROMPT | grep -q .`

## Notes

- Found by the workflow-audit migration (session roko-7d, 2026-10-02). docs/v1 is deprecated and out of scope.
- 2026-10-03 (wave-8 follow-up, PK39/gap-222d47): the same class of staleness also affects `docs/v2/19-CONFIG.md`
  (the top-level `docs/v2` tree, not `docs/v2-depth`) — its `### 8.17 [prompt] -- PromptConfig` section
  (lines 800-807) still documents `composition_strategy`'s `vcg` option and `vcg_warmup_observations` as live,
  meaningful fields ("Minimum bidder observations before `auto` enables VCG allocation"), but the VCG auction was
  retired (backlog 4218, `crates/roko-compose/src/strategy.rs:1945`'s comment) and `vcg_warmup_observations` is
  now explicitly marked deprecated/ignored on the `roko-core` config side (`crates/roko-core/src/config/schema.rs:240-241,3121`).
  docs/v2 is historical per Will, so this is recorded here rather than as its own item — fold it into whatever
  pass eventually touches `docs/v2/19-CONFIG.md`, or drop the section if `[prompt]`'s `vcg`-related fields are
  removed from the schema entirely.

Checked 2026-10-27: 2026-10-26 sweep: the matching file count dropped from the original 18 (2026-10-02, including RESEARCH-PROMPT files) to 9 non-prompt files today, but drift shows no commit touched either of this item's two named anchor files, so whatever shrank the list did so outside this item's own fix. Both of its cited examples (enrichment-pipeline.md, 05-vision-and-positioning.md) are still unfixed.

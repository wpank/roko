+++
id = "bug-fff436"
kind = "bug"
title = "docs/v3 and docs/v2 state removed code as current: Runner-v2 'retained as --engine legacy' (deleted 2026-09-06), '39 workspace members', roko-mcp-slack and roko-mcp-scripts in the crate tiers (deleted 2026-09-21), roko-eval 'Wired' (nothing depends on it)"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "4771bf30b"
source = "audit:tmp/refactor-2026-12-09/audit/repo.md#REPO-16"
discovered_from = "audit:refactor-2026-12-09 repo (REPO-16)"
anchors = ["docs/v3/35-ARCHITECTURE.md", "docs/v3/00-INDEX.md", "docs/v3/explorer/crate-map.md", "docs/v2/00-INDEX.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rnE 'retained as .--engine legacy|roko-mcp-(slack|scripts)|39 workspace members' docs/v3"

[[verify]]
command = "! grep -nE 'Runner-v2 (is )?retained as' docs/v2/*.md | grep -vE ':[|] [0-9.]+ [|] 2026-'"

[[verify]]
command = "! grep -nE 'roko-eval.*[|] *Wired *[|]' docs/v3/00-INDEX.md docs/v3/35-ARCHITECTURE.md"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:08:02Z"
commit = "4771bf30b"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
size = "S"
forced = false
evidence = "4771bf30b on work/refactor-contrib. docs/v3 (index, architecture, graph, execution, roadmap, tools, code intelligence, explorer crate map, the 3D crate graph's data, five depth pages) and the status banners of eight docs/v2 pages say Runner-v2 was deleted on 2026-09-06 (6b5da8616) and that --engine legacy and --engine runner-v2 exit with an error; the 39-member, LOC and test counts are dropped in favour of cargo metadata; roko-mcp-slack and roko-mcp-scripts are gone from the crate tiers (deleted in 244f564e1); roko-eval reads Unused. Dated version-history rows stay as written. The three verify commands pass; the Docs Lint steps pass locally (link checker, stale-phrase and executor.json greps, citation errata, docs_integrity unit tests 25 OK)."
+++

## Problem

`docs/v3` and `docs/v2` state removed code as current:

- Runner-v2 "is retained as `--engine legacy` for one deprecation cycle / release cycle"
  (`docs/v3/35-ARCHITECTURE.md`, `docs/v3/00-INDEX.md`, `docs/v3/39-ROADMAP.md`, `docs/v3/03-GRAPH.md`,
  `docs/v3/04-EXECUTION.md`, `docs/v3/explorer/crate-map.md`, five `docs/v3/depth/` pages, and the status banners
  of eight `docs/v2` pages). Runner-v2 was deleted on 2026-09-06 (`6b5da8616`); `--engine legacy` and
  `--engine runner-v2` still parse and exit with an error (`crates/roko-cli/src/commands/plan.rs`: the
  `PlanEngine` enum, and `cmd_plan`'s `PlanCmd::Run` arm).
- "39 workspace members (~1M LOC, 10,300+ tests)" (`docs/v3/00-INDEX.md` and five more pages): counts that
  rotted (`cargo metadata --no-deps` lists the members today).
- `roko-mcp-{github,stdio,slack,scripts}` in the crate tiers (`docs/v3/explorer/crate-map.md`); `roko-mcp-slack`
  and `roko-mcp-scripts` were deleted on 2026-09-21 (`244f564e1`), and the roadmap still schedules their removal.
- `roko-eval` listed as "Wired" (`docs/v3/00-INDEX.md`, `docs/v3/35-ARCHITECTURE.md`): no workspace crate depends
  on it.

## Why it matters

Goal `tooling`: the architecture page a newcomer opens first describes an engine that does not exist. Found by
the refactor round's repo audit (2026-12-09), REPO-16.

## Where

The pages above; the code facts in `crates/roko-cli/src/commands/plan.rs` and `Cargo.toml`.

## Current state

`docs/v3/03-GRAPH.md`'s header and `docs/v2/CLI-REFERENCE.md` already state the deletion correctly; the other
pages were written between 2026-09-05 and 2026-09-15. Dated version-history rows ("3.2 | 2026-09-05 | ... Runner-v2
retained as `--engine legacy`") are accurate history and stay.

## Plan

Rewrite each stale sentence to what is true now, with the commit that changed it; drop the counts.

## Done when

The `[[verify]]` commands pass.

## Notes

Docs only. Extending the docs-lint stale-phrase regex (REPO-16's last step) touches
`.github/workflows/docs-lint.yml`, which the CI worker of the same round may be changing; left for a follow-up.

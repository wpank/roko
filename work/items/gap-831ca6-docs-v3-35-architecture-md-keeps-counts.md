+++
id = "gap-831ca6"
kind = "gap"
title = "docs/v3/35-ARCHITECTURE.md keeps counts, Status columns and a Gateway tier: 36 workspace members, 85+ commands, 12 LLM providers, 9-layer, 19 gate types, Wired/Built/Partial, a docs/v2 CLI reference"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "refactor round 3 worker r3-docs-followups, closing gap-093a02, 2026-12-28"
discovered_from = "gap-093a02"
anchors = ["docs/v3/35-ARCHITECTURE.md:563", "docs/v3/35-ARCHITECTURE.md:580", "docs/v3/35-ARCHITECTURE.md:720", "docs/v3/35-ARCHITECTURE.md:776"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-093a02", "bug-6a1f05"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE '85\\+|9-layer|12 LLM provider|19 gate types|36 workspace members|Plugin & Gateway|\\| (Wired|Built|Partial|Disconnected|Tests only)( |$)|v2/CLI-REFERENCE' docs/v3/35-ARCHITECTURE.md"
+++

## Problem

docs/v3/35-ARCHITECTURE.md, the site's Architecture Guide (the nav's "Guide"), keeps counts and status claims
that nothing checks and that have gone stale:

- line 190: roko-cli's box says "85+ commands"; line 776 "The CLI provides 85+ subcommands", and line 778 links
  `../v2/CLI-REFERENCE.md` (docs/v2 is superseded; docs/v3's CLI page is 28-CLI.md), as does line 1040's table;
- lines 202-203, 438, 476, 494, 675-676, 1018: "12 LLM providers", "12 LLM provider backends", "9-layer";
- line 677: roko-gate holds "19 gate types in a 7-rung pipeline";
- lines 563 and 921: "The 36 workspace members" and "build all 36 workspace members";
- line 580: the crate map's Tier 7 box is "MCP, Plugin & Gateway" (roko-gateway was deleted in round 2), while
  §7's own heading for it is "Tier 7: MCP and Plugin";
- lines 720-743: Tiers 7 to 9 have a Status column (Wired, Wired (E32 8/8), Partial (Phase 2 stubs), Built,
  Disconnected, Tests only), and line 563 says "Status reflects verified runtime wiring": status claims of the
  kind CLAUDE.md keeps out of the docs.

## Why it matters

Goal tooling: the Architecture Guide is the site's front door, and explorer/index.md and explorer/crate-map.md
send readers to its §7 tiers (gap-093a02 cleaned those two pages).

## Where

`docs/v3/35-ARCHITECTURE.md`, §4 (system overview diagram), §6 (data flow), §7 (crate map and tables), §8 (entry
points), §10 and §12.

## Current state

gap-093a02 fixed the same claims on explorer/crate-map.md, which draws the same nine tiers with the same members:
counts dropped from its labels, Tier 7 renamed "MCP and Plugin", its summary table without a Status column. bug-6a1f05
renamed this page's `graph` node to `graph_e`, so the §7 diagram parses.

## Plan

1. Drop the counts, or say what is true without one (the crate READMEs and CLAUDE.md's Key crates table describe
   each crate; `python3 tools/http_route_inventory.py` counts routes; `roko --help` lists commands).
2. Rename Tier 7 in the §7 diagram as explorer/crate-map.md has it, and drop the Status columns and the sentence
   that introduces them.
3. Point the CLI references at `28-CLI.md`.
4. Re-read the rest of §7's tables against the crate READMEs while there (for example roko-runtime's "workflow
   contract types (preserved from retired WorkflowEngine)" and `PipelineStateV2`).

## Done when

The `[[verify]]` passes, `python3 tools/docs_integrity/check_markdown_links.py` and
`python3 tools/docs_integrity/check_mermaid.py` pass, and the page's tiers still match explorer/crate-map.md's.

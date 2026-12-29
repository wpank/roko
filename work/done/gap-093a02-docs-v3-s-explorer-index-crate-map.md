+++
id = "gap-093a02"
kind = "gap"
title = "docs/v3's explorer index, crate map and citation explorer keep stale counts and claims: LOC and test counts the explorer no longer shows, a Gateway tier, 85+ commands, 440+ references"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "143ebd250"
source = "refactor round 3 worker r3-docs-site, closing gap-6918e1, 2026-12-28"
discovered_from = "gap-6918e1"
anchors = ["docs/v3/explorer/index.md", "docs/v3/explorer/crate-map.md", "docs/v3/explorer/citations.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-6918e1", "gap-2bdfb0", "gap-b57fd6"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'LOC count|test count|39 workspace crates|Gateway' docs/v3/explorer/index.md && ! grep -qE '85\\+|14 routes|12 providers|9-layer|Gateway|\\| (Stable|Wired|Built|Mixed|Partial) \\|' docs/v3/explorer/crate-map.md && ! grep -qF '440+' docs/v3/explorer/citations.md"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T20:56:37Z"
commit = "143ebd250"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "143ebd250: explorer/index.md describes each tool as the site shows it (a node shows its name and dependency and dependent counts computed from crates.json, its panel the description, tier, layer, dependencies and dependents; crate_graph.py writes the data), drops the 39-crate count and the nine-tier colour table with its Gateway tier (the explorer draws crates.toml tiers with its own legend, the crate map the Architecture Guide numbered tiers), and lists the Citation Explorer, which the sidebar now lists too. explorer/crate-map.md labels carry no counts, Tier 7 is MCP and Plugin, and the Tier Summary uses the diagram tier names with no Status column. explorer/citations.md says the database holds a selection, counted by its stats bar, instead of 440+. Checked: the verify passes; check_markdown_links.py and check_mermaid.py pass; npm ci and npm run docs:build pass; headless Chromium shows the index with four tools, the sidebar with the Citation Explorer, the crate map with nine tiers, Tier 7: MCP and Plugin and none of the counts, and 120 citations on the citation page."
+++

## Problem

Three of the docs site's explorer pages say things the site or the code does not bear out:

- `docs/v3/explorer/index.md` says the Architecture Explorer's nodes show "a crate's LOC count, test count, and
  tier" (since gap-b57fd6 a node shows its tier and layer, and no count), that the crate map draws "all 39
  workspace crates plus 3 apps", and colours nine tiers, one of them "T7: MCP, Plugin, Gateway | Tool ecosystem,
  inference pipeline" (roko-gateway was deleted in round 2); the explorer draws crates.toml's seven tiers.
- `docs/v3/explorer/crate-map.md`'s node labels keep counts ("12 providers", "9-layer prompts", "85+ commands",
  "14 routes"), a "Tier 7: MCP, Plugin, Gateway" box, and a Tier Summary with "CLI (85+ cmds)" and a Status
  column (Stable, Wired, Built, Mixed, Partial), a status claim of the kind CLAUDE.md keeps out of the docs.
- `docs/v3/explorer/citations.md` says the docs draw on "440+ academic and industry references"; the citation
  database on the same page loads 120 (`docs/v3/citations.json`).

## Why it matters

Goal tooling: gap-6918e1 made explorer/architecture.md's diagram and tables come from the manifests; the pages
next to it still disagree with it and with the code.

## Where

The three pages. `tools/docs_integrity/crate_graph.py` writes architecture.md's section from
`docs/v3/.vitepress/data/crates.toml` and the manifests; crate-map.md is hand-drawn because it also draws the
chain workspace's members and the `tests` crate's dev-dependencies, which crates.json does not hold.

## Current state

crate-map.md's edges were redrawn from the manifests by gap-2bdfb0 and match crate_graph.py's reduced edges; only
its labels, tier names and summary table are stale.

## Plan

1. index.md: describe the explorer as it is (tier and layer, no counts), drop the crate count, and give the
   tiers the explorer uses or drop the colour table.
2. crate-map.md: drop the counts and the Status column; rename the Gateway tier. Optionally have crate_graph.py
   write its labels from crates.toml too.
3. citations.md: drop the count, or say what citations.json holds without a number.

## Done when

The `[[verify]]` passes: none of the claims above remain on the three pages.

## Notes

Found while closing gap-6918e1. Keep counts out of the prose (crates.toml's header gives the reason: nothing
checks them).

+++
id = "gap-6918e1"
kind = "gap"
title = "docs/v3/explorer/architecture.md's static Mermaid fallback draws crate edges the manifests do not have, and the page keeps stale counts"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-22
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "refactor round 3 worker r3-small, while fixing gap-b57fd6, 2026-12-22"
discovered_from = "gap-b57fd6"
anchors = ["docs/v3/explorer/architecture.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-b57fd6", "gap-2bdfb0"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'CORE --> (FS|STD)|GRAPH --> (AGENT|COMPOSE|GATE|CONDUCTOR)|AGENT --> LEARN|LEARN --> NEURO|NEURO --> DREAMS|LANG(RS|TS|GO) --> IDX|(SERVE|ACP) --> EXEC|EXEC --> RUNTIME' docs/v3/explorer/architecture.md && ! grep -qE '85\\+ commands|14 routes|19 gate types|9-layer|12 LLM provider' docs/v3/explorer/architecture.md"

[[verify]]
command = "grep -q '<!-- crate-graph: written by tools/docs_integrity/crate_graph.py' docs/v3/explorer/architecture.md && grep -qw 'test_the_page_section_draws_each_edge_no_longer_path_implies' tools/docs_integrity/test_crate_graph.py && python3 tools/docs_integrity/crate_graph.py --check && python3 -m unittest tools.docs_integrity.test_crate_graph"
+++

## Problem

`docs/v3/explorer/architecture.md` has a "Static Mermaid fallback" (a `::: details` block) for readers without
JavaScript. Of its 36 dependency edges, 15 are not in the manifests: `CORE --> FS`, `CORE --> STD`,
`GRAPH --> AGENT`, `GRAPH --> COMPOSE`, `GRAPH --> GATE`, `GRAPH --> CONDUCTOR`, `AGENT --> LEARN`,
`LEARN --> NEURO`, `NEURO --> DREAMS`, `LANGRS --> IDX`, `LANGTS --> IDX`, `LANGGO --> IDX`, `SERVE --> EXEC`,
`ACP --> EXEC` and `EXEC --> RUNTIME`. Several are reversed (roko-learn depends on roko-agent, roko-index on the
language providers, roko-fs and roko-std on roko-core); roko-graph depends only on roko-core. The diagram and the
page's "Component Quick Reference" tables also keep counts that go stale: "85+ commands", "14 routes",
"19 gate types", "9-layer prompt builder", "12 LLM providers".

gap-2bdfb0 redrew `explorer/crate-map.md` from the manifests but did not reach this page (its verify greps the
crate map's node ids, `lang_rs --> index`, not this page's `LANGRS --> IDX`).

## Why it matters

Goal tooling: the fallback sits right under the interactive drawing, which gap-b57fd6 now draws from the
manifests, so the two disagree on the same page.

## Where

`docs/v3/explorer/architecture.md`: the `mermaid` block under "Static Mermaid fallback" and the tier tables under
"Component Quick Reference". The facts: each member's `Cargo.toml`, or `docs/v3/.vitepress/data/crates.json`,
which `tools/docs_integrity/crate_graph.py` writes from them.

## Plan

Redraw the fallback's edges from the manifests as `explorer/crate-map.md` does (normal dependencies, transitively
reduced, an arrow from a crate to what it depends on), or replace the fallback with a link to the crate map. Drop
the counts from the diagram labels and the tables. A further step, if wanted: have `crate_graph.py` write the
fallback's edges too, so Docs Lint keeps them true.

## Done when

The `[[verify]]` passes: none of the 15 edges and none of the counts above remain on the page.

The second `[[verify]]` passes too: `crate_graph.py` writes the page's fallback, and its `--check` and tests
pass. The first one greps the old node ids (`CORE`, `GRAPH`), so it would pass on any diagram with new ids,
right or wrong.

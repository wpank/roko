+++
id = "gap-d9fc53"
kind = "gap"
title = "explorer/crate-map.md's and 35-ARCHITECTURE.md's dependency edges are drawn by hand and nothing checks them against the manifests: the Architecture Guide's arrows ran backwards until gap-831ca6"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "56239ea6d"
source = "refactor round 4 worker r4-docs, closing gap-831ca6, 2026-12-30"
discovered_from = "gap-831ca6"
anchors = ["docs/v3/explorer/crate-map.md", "docs/v3/35-ARCHITECTURE.md:183", "tools/docs_integrity/crate_graph.py::check"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-831ca6"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'test_hand_drawn_edges_match_the_manifests' tools/docs_integrity/test_crate_graph.py && python3 -m unittest tools.docs_integrity.test_crate_graph && python3 tools/docs_integrity/crate_graph.py --check"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T21:42:18Z"
commit = "56239ea6d"
forced = false
evidence = "Commit 56239ea6d: tools/docs_integrity/crate_graph.py check_drawn (run by --check and by writing) reads the Mermaid fence marked %% tools/docs_integrity/crate_graph.py --check checks these edges against the manifests in docs/v3/explorer/crate-map.md and docs/v3/35-ARCHITECTURE.md section 4, maps each node to the crate its label names, and compares the edges with _edges of the drawn crates from both workspaces manifests: it fails on an edge the manifests lack, an implied edge, a left-out normal dependency (or the integration tests dev-dependency), a wrong solid or dotted arrow, an unknown label or an unreadable line; optional edges are drawn where wanted. It flagged the crate map tests node, relabelled roko-tests; all other edges matched. test_hand_drawn_edges_match_the_manifests and test_a_hand_drawn_diagram_is_marked_and_read_whole pass (10 crate_graph tests); a scratch copy of the real manifests with roko-serve -> roko-gate dropped and roko-graph -> roko-agent added fails both pages. Docs Lint also watches tests/Cargo.toml. Verify passes here, fails on the parent."
+++

## Problem

Two docs diagrams draw crate dependency edges by hand, and nothing checks them against the manifests:
`docs/v3/explorer/crate-map.md` (every crate and app, "the manifests' normal dependencies ... an edge that a longer
path implies is left out", as its info box says) and `docs/v3/35-ARCHITECTURE.md` §4 (the system overview).
`tools/docs_integrity/crate_graph.py --check` checks only `crates.json` and explorer/architecture.md's generated
section. §4's arrows had drifted to the point of running backwards (roko-core pointing at roko-fs and roko-std,
roko-agent at roko-learn, roko-graph at the agent, gate and composer crates) until gap-831ca6 redrew them from
`crates.json` on 2026-12-30; a dependency change would make either diagram wrong again without a red check.

## Why it matters

Goal tooling: the crate map and the Architecture Guide are the site's pictures of how crates depend on each other.

## Where

- `docs/v3/explorer/crate-map.md`, the "Full Dependency Graph" fence: node ids (`core`, `graph_e`, ...) labelled
  with `<b>roko-...</b>`, and `-->` / `-.->` edges.
- `docs/v3/35-ARCHITECTURE.md` §4: node ids (`CORE`, `GRAPH`, ...) labelled `roko-...<br/>...`, and `-->` edges.
- `tools/docs_integrity/crate_graph.py`: `build` (the manifests' dependencies), `_edges` (the transitive reduction
  explorer/architecture.md's diagram uses).

## Current state

Both diagrams match the manifests as of 2026-12-30 (§4 restricted to the crates it draws, plus roko-cli's default
`acp` feature edge).

## Plan

1. In crate_graph.py, read the edges of those two fences: map each node id to its crate by its label, and compare
   them with `_edges` restricted to the drawn crates (an optional dependency's edge only where a fence draws one).
2. Fail `--check` on a missing or extra edge, naming the file and line; add the test the verify names.

## Done when

The `[[verify]]` passes, and a changed dependency fails `crate_graph.py --check` until the two diagrams follow it.

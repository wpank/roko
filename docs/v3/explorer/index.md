---
title: Interactive Explorer
description: Interactive visual tools for navigating the Roko architecture, data flows, crate dependencies and bibliography.
outline: [2, 3]
---

# Interactive Explorer

Visual tools for navigating the Roko system. Each page below provides a
different lens into the architecture -- start with whichever matches how you
think about the system.

The Architecture Explorer, the Data Flow Animator and the Citation Explorer are
Vue components that run in your browser. The Crate Map and the scenario
diagrams below the animator are Mermaid diagrams, and the Architecture
Explorer's page also draws its graph as one: GitHub's Markdown view renders
Mermaid but none of the site's components.

---

## Available Tools

### [Architecture Explorer](./architecture.md)

An interactive crate dependency graph with zoom, pan, hover-highlighting,
and click-to-inspect detail panels. Each node shows a crate's name and how many
crates it depends on and is used by; its detail panel adds the crate's
description, tier and layer, its dependencies and dependents, and a link to its
documentation chapter. `tools/docs_integrity/crate_graph.py` writes the
drawing's data from the crates' manifests, and Docs Lint checks it.

**Best for:** Understanding how the major pieces fit together, or quickly
navigating to a specific component's docs.

### [Data Flow Animator](./data-flow.md)

An interactive animated pipeline showing the signal flow (Query, Score, Route,
Compose, Act, Verify, Write, React) with play/pause/step controls and per-stage
descriptions. Below the pipeline, Mermaid diagrams walk through these
workflows:

| Scenario | What it shows |
|----------|--------------|
| Plan Execution | Prompt to plan, plan review, graph execution, gates, learning |
| Agent Dispatch | Model routing, prompt composition, affect modulation, tool loop |
| Gate Validation | The rung pipeline, adaptive thresholds, and what happens when a check fails |
| Knowledge Query | Retrieval, HDC similarity, tier progression, dream consolidation |
| Dream Consolidation | Episode batching, HDC clustering, distillation, playbook promotion |

**Best for:** Understanding how data moves through the system during
different operations.

### [Crate Map](./crate-map.md)

A Mermaid diagram of the workspace's crates and the chain workspace's members,
grouped into numbered tiers, with clickable links to the documentation
chapters. Its edges are the dependencies in the crates' `Cargo.toml` files, not
conceptual relationships.

**Best for:** Understanding compile-time dependencies, finding which crate
owns a particular capability, or planning where to add new functionality.

### [Citation Explorer](./citations.md)

A searchable bibliography of the references behind the v3 chapters: filter by
topic section, year, author or full text, see the chapters each entry informs,
and export a selection as BibTeX.

**Best for:** Finding the research behind a design decision.

---

## How to Read These Diagrams

**Tiers** group crates by purpose, from the most foundational to the most
user-facing. They are not the layers the Layer Check enforces: a crate's layer
is the one its manifest declares, and no crate may depend on a crate of a
higher layer.

- The Architecture Explorer draws the tiers of
  `docs/v3/.vitepress/data/crates.toml`, a row each, in the colours its legend
  shows. Its page lists each tier's crates with their layers
  ([Component Quick Reference](./architecture.md#component-quick-reference)).
- The Crate Map uses the numbered tiers of the
  [Architecture Guide](/35-ARCHITECTURE#7-crate-map), from the core kernel
  (Tier 1) to the apps and tests (Tier 9), a colour each.

---

## Related

- [Architecture Guide](/35-ARCHITECTURE) -- the narrative companion to these visual tools
- [Master Index](/00-INDEX) -- full specification index
- [Crate Map and Dependencies](/depth/00-architecture/crate-map-and-dependencies) -- depth file with textual dependency analysis

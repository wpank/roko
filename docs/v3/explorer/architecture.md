---
title: Architecture Explorer
description: Interactive layered diagram of all Roko components with clickable navigation to documentation chapters.
outline: [2, 3]
---

<script setup>
import ArchitectureExplorer from '../.vitepress/components/ArchitectureExplorer.vue'
</script>

# Architecture Explorer

An interactive view of the Roko system architecture: its crates, grouped by
tier, and the dependencies between them.

## Interactive Crate Graph

The interactive visualization below draws roko's crates, one row per tier. Each
edge is a dependency in a crate's `Cargo.toml`: it runs from the crate to the
crate it depends on, and a dashed edge is an optional dependency, behind a
feature. Click any node to see its details (its tier, the layer its manifest
declares, its dependencies and dependents, and a link to its docs page). Hover
over a node to highlight its direct dependencies and dependents. Use the
toolbar to zoom and pan. `tools/docs_integrity/crate_graph.py` writes the
drawing's data, and the diagram and tables below it, from the manifests, and
Docs Lint checks them.

<ClientOnly>
  <ArchitectureExplorer />
</ClientOnly>

::: tip Navigation
Click a component box to see its detail panel. Hover over any box to
highlight its dependency edges. Use the +/- buttons or mouse wheel to zoom,
and drag on empty space to pan.
:::

<!-- crate-graph: written by tools/docs_integrity/crate_graph.py from .vitepress/data/crates.toml and the workspace manifests -->

::: details Static Mermaid fallback (for viewers without the interactive drawing)

The graph the drawing above shows, as a Mermaid diagram: a box per tier, and an arrow from a crate to
each crate it depends on, dotted when the dependency is optional and labelled with the features that
turn it on. An arrow that a longer path of required dependencies implies is left out.

```mermaid
graph TB
    subgraph tier_primitives["Primitives"]
        direction LR
        roko_primitives["roko-primitives"]
    end
    subgraph tier_kernel["Kernel"]
        direction LR
        roko_core["roko-core"]
        roko_fs["roko-fs"]
        roko_std["roko-std"]
    end
    subgraph tier_engine["Engine"]
        direction LR
        roko_graph["roko-graph"]
        roko_gate["roko-gate"]
        roko_compose["roko-compose"]
        roko_plugin["roko-plugin"]
        roko_conductor["roko-conductor"]
        roko_runtime["roko-runtime"]
        roko_execution["roko-execution"]
    end
    subgraph tier_agent["Agent"]
        direction LR
        roko_agent["roko-agent"]
    end
    subgraph tier_cognitive["Cognitive"]
        direction LR
        roko_daimon["roko-daimon"]
        roko_learn["roko-learn"]
        roko_neuro["roko-neuro"]
        roko_dreams["roko-dreams"]
    end
    subgraph tier_surface["Surface"]
        direction LR
        roko_cli["roko-cli"]
        roko_serve["roko-serve"]
        roko_acp["roko-acp"]
        roko_agent_server["roko-agent-server"]
    end
    subgraph tier_infra["Infra"]
        direction LR
        roko_chain["roko-chain"]
        roko_index["roko-index"]
        roko_lang_rust["roko-lang-rust"]
        roko_lang_typescript["roko-lang-typescript"]
        roko_lang_go["roko-lang-go"]
        roko_mcp_code["roko-mcp-code"]
        roko_mcp_github["roko-mcp-github"]
        roko_mcp_stdio["roko-mcp-stdio"]
        agent_relay["agent-relay"]
    end

    roko_core --> roko_primitives
    roko_fs --> roko_core
    roko_std -.->|"chain"| roko_chain
    roko_std --> roko_fs
    roko_graph --> roko_core
    roko_gate --> roko_learn
    roko_compose --> roko_dreams
    roko_plugin --> roko_core
    roko_conductor --> roko_learn
    roko_runtime --> roko_core
    roko_execution --> roko_graph
    roko_agent --> roko_graph
    roko_agent --> roko_std
    roko_daimon --> roko_core
    roko_learn --> roko_agent
    roko_learn --> roko_daimon
    roko_neuro --> roko_learn
    roko_dreams --> roko_neuro
    roko_cli -.->|"acp"| roko_acp
    roko_cli -.->|"alloy-backend, chain"| roko_chain
    roko_cli --> roko_conductor
    roko_cli --> roko_execution
    roko_cli --> roko_index
    roko_cli --> roko_mcp_github
    roko_cli --> roko_serve
    roko_serve --> roko_agent_server
    roko_serve -.->|"alloy-backend, chain"| roko_chain
    roko_serve --> roko_compose
    roko_serve --> roko_gate
    roko_serve --> roko_mcp_stdio
    roko_serve --> roko_runtime
    roko_acp --> roko_compose
    roko_acp --> roko_gate
    roko_acp --> roko_runtime
    roko_agent_server --> agent_relay
    roko_agent_server -.->|"chain"| roko_chain
    roko_agent_server --> roko_neuro
    roko_chain --> roko_core
    roko_index --> roko_lang_go
    roko_index --> roko_lang_rust
    roko_index --> roko_lang_typescript
    roko_lang_rust --> roko_core
    roko_lang_typescript --> roko_core
    roko_lang_go --> roko_core
    roko_mcp_code --> roko_index
    roko_mcp_code --> roko_mcp_stdio
    roko_mcp_github --> roko_mcp_stdio
    agent_relay --> roko_plugin

    click roko_primitives "/01-SIGNAL"
    click roko_core "/01-SIGNAL"
    click roko_fs "/01-SIGNAL"
    click roko_std "/19-TOOLS-PLUGINS"
    click roko_graph "/03-GRAPH"
    click roko_gate "/07-GATES"
    click roko_compose "/06-COMPOSITION"
    click roko_plugin "/19-TOOLS-PLUGINS"
    click roko_conductor "/30-CONDUCTOR"
    click roko_runtime "/04-EXECUTION"
    click roko_execution "/04-EXECUTION"
    click roko_agent "/05-AGENT"
    click roko_daimon "/11-AFFECT"
    click roko_learn "/08-LEARNING"
    click roko_neuro "/09-MEMORY"
    click roko_dreams "/10-DREAMS"
    click roko_cli "/28-CLI"
    click roko_serve "/26-HTTP-API"
    click roko_acp "/27-ACP"
    click roko_agent_server "/depth/26-http/04-sidecar-api"
    click roko_chain "/23-PAYMENTS-ECONOMY"
    click roko_index "/34-CODE-INTELLIGENCE"
    click roko_lang_rust "/depth/34-code-intel/language-providers"
    click roko_lang_typescript "/depth/34-code-intel/language-providers"
    click roko_lang_go "/depth/34-code-intel/language-providers"
    click roko_mcp_code "/34-CODE-INTELLIGENCE"
    click roko_mcp_github "/depth/19-tools/mcp-github"
    click roko_mcp_stdio "/depth/19-tools/mcp-architecture"
    click agent_relay "/18-CONNECTIVITY"
```

:::

## Component Quick Reference

The tiers group crates by purpose, as the drawing does. They are not the layers the Layer Check
enforces: a crate's layer is the one its manifest declares (`[package.metadata.roko] layer`), and no
crate may depend on a crate of a higher layer.

### Primitives {#tier-primitives}

| Crate | Layer | What it is |
|-------|-------|------------|
| [roko-primitives](/01-SIGNAL) | 0 | Dependency-free compute primitives: hyperdimensional (HDC) vectors, the PAD affect vector and the inference tier type. |

### Kernel {#tier-kernel}

| Crate | Layer | What it is |
|-------|-------|------------|
| [roko-core](/01-SIGNAL) | 1 | The kernel: the Signal type, the kernel traits, the configuration schema and loader, and the types every roko crate shares. |
| [roko-fs](/01-SIGNAL) | 2 | The filesystem side of roko's state: the signal log behind the kernel Store, locked JSON and JSONL writes, per-run event indexes and disk housekeeping. |
| [roko-std](/19-TOOLS-PLUGINS) | 2 | The built-in agent tools, the path sandbox that guards them and the per-role tool profiles, plus in-memory and no-op kernel trait implementations. |

### Engine {#tier-engine}

| Crate | Layer | What it is |
|-------|-------|------------|
| [roko-graph](/03-GRAPH) | 2 | The Graph engine, roko's only plan executor: a DAG of Cells that pass Signals, with topology, cost state and checkpoints. |
| [roko-gate](/07-GATES) | 3 | Verification: the gates that check an attempt's work, the rung pipeline, the analysis of their failures and the deep audits. |
| [roko-compose](/06-COMPOSITION) | 2 | Prompt assembly: the role system prompt every agent runs with, and the composer that fits prompt sections to a token budget. |
| [roko-plugin](/19-TOOLS-PLUGINS) | 2 | Plugin manifests, the signed extension-package contract, and the event sources that turn cron ticks and file changes into signals. |
| [roko-conductor](/30-CONDUCTOR) | 3 | Watchers that scan a running attempt's signals for trouble, and the policy that decides whether to carry on, restart the attempt or fail the run. |
| [roko-runtime](/04-EXECUTION) | 1 | Async infrastructure: event buses, cancellation, process supervision, the dashboard state hub and runtime-event logs. |
| [roko-execution](/04-EXECUTION) | 3 | The workspace diagnostics behind roko doctor, and the authored-graph controller behind roko graph run. |

### Agent {#tier-agent}

| Crate | Layer | What it is |
|-------|-------|------------|
| [roko-agent](/05-AGENT) | 2 | The agents roko runs: provider adapters, the tool loop, the tool dispatcher and its safety layer, the MCP client and agent process supervision. |

### Cognitive {#tier-cognitive}

| Crate | Layer | What it is |
|-------|-------|------------|
| [roko-daimon](/11-AFFECT) | 2 | The affect engine: a pleasure, arousal and dominance state that task outcomes move and that can shift routing. |
| [roko-learn](/08-LEARNING) | 2 | Learning: episodes, pattern discovery, model routing, bandits, playbooks, prompt experiments and efficiency events. |
| [roko-neuro](/09-MEMORY) | 2 | The durable knowledge store: the lessons runs learn, and how they are admitted, ranked, promoted and retired. |
| [roko-dreams](/10-DREAMS) | 2 | Offline consolidation: a dream replays past episodes, distils them into knowledge and playbooks, and writes a report. |

### Surface {#tier-surface}

| Crate | Layer | What it is |
|-------|-------|------------|
| [roko-cli](/28-CLI) | 4 | The roko binary: runs prompts and plans, shows runs as they go, reports what roko has learned, and serves the HTTP control plane and portal. |
| [roko-serve](/26-HTTP-API) | 4 | The HTTP control plane: REST routes, SSE and WebSocket streams and webhook ingestion on one port (6677 by default). |
| [roko-acp](/27-ACP) | 4 | roko as a coding agent inside an editor: an Agent Client Protocol server, JSON-RPC 2.0 over stdio. |
| [roko-agent-server](/depth/26-http/04-sidecar-api) | 4 | The per-agent HTTP sidecar: one long-running agent's messaging, predictions, research and task queue behind REST and a WebSocket. |

### Infra {#tier-infra}

| Crate | Layer | What it is |
|-------|-------|------------|
| [roko-chain](/23-PAYMENTS-ECONOMY) | 2 | Chain client primitives and local registry, marketplace, arena and DeFi state machines. Parked: a default build leaves it out (decision 9201). |
| [roko-index](/34-CODE-INTELLIGENCE) | 2 | Code intelligence: parses source files into symbols, links them into a graph, ranks them with PageRank and fingerprints them for similarity search. |
| [roko-lang-rust](/depth/34-code-intel/language-providers) | 2 | The Rust LanguageProvider: imports and top-level symbols from Rust source text. |
| [roko-lang-typescript](/depth/34-code-intel/language-providers) | 2 | The TypeScript and JavaScript LanguageProvider: imports and top-level symbols from TS and JS source text. |
| [roko-lang-go](/depth/34-code-intel/language-providers) | 2 | The Go LanguageProvider: imports and top-level symbols from Go source text. |
| [roko-mcp-code](/34-CODE-INTELLIGENCE) | 2 | A stdio MCP server that answers code-intelligence queries (search, symbols, references, callers, assembled context) from a roko-index workspace index. |
| [roko-mcp-github](/depth/19-tools/mcp-github) | 2 | GitHub for roko: an MCP server that gives agents github.* tools, and the REST client roko-cli calls directly. |
| [roko-mcp-stdio](/depth/19-tools/mcp-architecture) | 2 | The JSON-RPC 2.0 framing roko's MCP servers share: one request or response per line on stdin and stdout. |
| [agent-relay](/18-CONNECTIVITY) | none | A standalone relay between agents: WebSocket presence, agent cards, message forwarding and topic pub/sub. |

<!-- /crate-graph -->

---

## Related

- [Architecture Guide](/35-ARCHITECTURE) -- narrative companion with worked examples
- [Crate Map](./crate-map.md) -- detailed dependency diagram of the workspace crates
- [Data Flow Animator](./data-flow.md) -- step-through animated workflows

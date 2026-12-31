# roko's documentation

This page lists roko's documents: what each one is for, how current it is, and which ones CI checks. When a
document and the code disagree, the code is right. Fix the document, or file a work item for it
(`python3 tools/work.py new`; see [`work/README.md`](../work/README.md)).

## Start here

| Document | What it is for |
|---|---|
| [`README.md`](../README.md) | What roko is, the quick start, and how to use it: plans, checks, providers, learning, deployment and configuration |
| [`CONTRIBUTING.md`](../CONTRIBUTING.md) | How to build, test and change roko: the checks, the repository layout, tracking work, commits, test rules, where to add things, external contracts and CI |
| [`docs/ARCHITECTURE.md`](ARCHITECTURE.md) | How a run works in the code, one step at a time, with the file each step lives in |
| [`docs/v3/`](v3/00-INDEX.md) | The canonical design documentation: one chapter per subsystem, each with a `depth/` folder (below) |
| [`CLAUDE.md`](../CLAUDE.md) | The component map (what each subsystem is and where it lives) and the working rules agents read first |
| [`work/README.md`](../work/README.md) | The work tracker: where open work lives, the item format, and how items close |
| [`examples/README.md`](../examples/README.md) | Sample provider configs (`roko-*.toml`), graph definitions (`graphs/`) and walkthroughs, with what each one shows and which tests read them |
| [`plans/demos/README.md`](../plans/demos/README.md) | The demo plans: what each one shows, what it cost, and how to run it from the terminal, Hermes or the portal |
| [`docker/README.md`](../docker/README.md) | The container images and the local compose stack |

**Crate READMEs.** Every workspace member has a README, listed under [Crate READMEs](#crate-readmes) below.

**Not kept up to date.** `CHANGELOG.md` has only an `[Unreleased]` section, last edited on 2026-08-17. The record
of what changed is `git log` and the closed items in `work/done/`.

## Crate READMEs

Each crate's README says what the crate is for and who depends on it, its main types and functions, the invariants
it keeps and the `.roko/` files it reads or writes, its cargo features (parked ones marked, decision 9201), how to
test it, and why it is shaped the way it is, with the work items, decisions and commits behind each reason. A crate
added to the workspace gets a README in the same six sections. When a README and the code disagree, the code is
right: fix the README in the same change.

The default workspace, roughly from the kernel up to the surfaces (`[package.metadata.roko] layer` in each
`Cargo.toml` is the authority, [CONTRIBUTING.md](../CONTRIBUTING.md#crate-layers) explains the layers):

| Crate | What it is |
|---|---|
| [`roko-primitives`](../crates/roko-primitives/README.md) | Dependency-free compute primitives: the HDC vector, the PAD affect vector, the inference tier type |
| [`roko-core`](../crates/roko-core/README.md) | The kernel: `Signal`, the kernel traits, the config schema and loader, the `.roko/` layout, child-process environments and shared types |
| [`roko-runtime`](../crates/roko-runtime/README.md) | Generic async infrastructure: event buses, cancellation, process supervision, the StateHub, runtime-event logs |
| [`roko-fs`](../crates/roko-fs/README.md) | The signal log behind the kernel `Store`, locked JSON and JSONL writes, per-run event indexes, audit and trace sinks |
| [`roko-graph`](../crates/roko-graph/README.md) | The Graph engine, roko's only plan executor: a DAG of Cells with retries, checkpoints and replay |
| [`roko-agent`](../crates/roko-agent/README.md) | Provider adapters, roko's own tool loop, the tool dispatcher and its safety layer, the MCP client, agent processes |
| [`roko-std`](../crates/roko-std/README.md) | The built-in agent tools, their path sandbox and the per-role tool profiles; in-memory and no-op kernel trait implementations |
| [`roko-compose`](../crates/roko-compose/README.md) | Prompt assembly: the role system prompt every agent runs with, and the token-budget composer |
| [`roko-learn`](../crates/roko-learn/README.md) | The learning stores and models: episodes, playbooks, the cascade router, telemetry, the self-model |
| [`roko-neuro`](../crates/roko-neuro/README.md) | The durable knowledge store: admission, ranking, tiers, guarded commits and retirement |
| [`roko-dreams`](../crates/roko-dreams/README.md) | Offline consolidation of past episodes into knowledge and playbooks, run only when asked |
| [`roko-daimon`](../crates/roko-daimon/README.md) | The affect engine, held and off by default |
| [`roko-plugin`](../crates/roko-plugin/README.md) | Plugin manifests, the signed extension-package contract, cron and file-watch event sources |
| [`roko-index`](../crates/roko-index/README.md) | Code intelligence: symbols, a symbol graph, PageRank and HDC fingerprints |
| [`roko-lang-rust`](../crates/roko-lang-rust/README.md), [`roko-lang-typescript`](../crates/roko-lang-typescript/README.md), [`roko-lang-go`](../crates/roko-lang-go/README.md) | The language providers roko-index parses with |
| [`roko-mcp-stdio`](../crates/roko-mcp-stdio/README.md) | The JSON-RPC framing roko's MCP servers share |
| [`roko-mcp-code`](../crates/roko-mcp-code/README.md) | The code-intelligence MCP server |
| [`roko-mcp-github`](../crates/roko-mcp-github/README.md) | The GitHub MCP server, and the GitHub client roko-cli calls |
| [`roko-chain`](../crates/roko-chain/README.md) | Chain client traits and local economy state machines; parked (`--features chain`) |
| [`roko-gate`](../crates/roko-gate/README.md) | Verification: the gates, failure analysis and the deep audits |
| [`roko-conductor`](../crates/roko-conductor/README.md) | Watchers that supervise a running attempt and decide whether to restart it or stop the run |
| [`roko-execution`](../crates/roko-execution/README.md) | Workspace diagnostics (`roko doctor`) and the authored-graph controller (`roko graph run`) |
| [`roko-cli`](../crates/roko-cli/README.md) | The `roko` binary: commands, plan runs on the Graph engine, dispatch, delivery, the TUI |
| [`roko-serve`](../crates/roko-serve/README.md) | The HTTP control plane: REST, SSE, WebSocket and the MCP endpoint |
| [`roko-acp`](../crates/roko-acp/README.md) | The Agent Client Protocol server for editors (`roko acp`) |
| [`roko-agent-server`](../crates/roko-agent-server/README.md) | The per-agent HTTP sidecar (`roko agent serve`) |
| [`agent-relay`](../apps/agent-relay/README.md) | A standalone relay between agents, with an optional signed extension registry |
| [`roko-layer-check`](../crates/roko-layer-check/README.md) | The crate-layer and anti-pattern checker CI's Layer Check job runs |
| [`roko-tests`](../tests/README.md) | Cross-crate integration tests, and smoke scripts for a built `roko` |
| [`speed-test`](../demo/speed-test/README.md) | A trivial crate a benchmark plan wrote |

The chain workspace (`chain/Cargo.toml`) holds the parked chain-only binaries, roko-demo, mirage-rs and
roko-chain-watcher: [`chain/README.md`](../chain/README.md) describes it and links
[mirage-rs](../apps/mirage-rs/README.md) and [roko-chain-watcher](../apps/roko-chain-watcher/README.md).

## The docs trees

`docs/v3` is the canonical docs tree: Will decided so on 2026-12-10. New design writing goes there, and a v3 page
that disagrees with the code is fixed there. The older trees are superseded: `docs/v2` stays in place with a banner
on every page, and `docs/v1` and `docs/v2-depth` moved to [`docs/archive/`](archive/README.md), which says what each
one was. The whitepaper is a dated publication.

| Tree | What it is | How current it is |
|---|---|---|
| [`v3/`](v3/00-INDEX.md) | The canonical tree, version 3.3 (2026-09-15): numbered chapters (`00-INDEX.md` lists them), a `depth/` folder per chapter, an `explorer/`, and a VitePress site | Canonical. `26-HTTP-API.md` (the HTTP API and the MCP tools), `28-CLI.md` and `depth/21-config/01-schema-sections.md` (the config sections and keys) are kept up to date with the code. Most other pages still describe the code as it was in September 2026: fix them here when you find one that is wrong. |
| [`v2/`](v2/00-INDEX.md) | The "unified specification", version 3.2 (2026-09-05): numbered documents (`00-INDEX.md` lists them) and guides (`ARCHITECTURE-GUIDE.md`, `INTEGRATION-GUIDE.md`, `API-REFERENCE.md`, `CLI-REFERENCE.md`, `GITHUB-INTEGRATION.md`, `ACP-INTEGRATION-GUIDE.md`) | Superseded and no longer maintained. Each page's banner names its `docs/v3` counterpart where there is one; `GITHUB-INTEGRATION.md`, `29-FAST-DEVELOPMENT.md` and `30-EVIDENCE-BUNDLES.md` are stubs that point at their `docs/v3` pages. Docs Lint still checks the tree's links and stale phrases. |
| [`archive/v2-depth/`](archive/v2-depth/INDEX.md) | The depth layer under v2: algorithms, research notes and implementation detail, plus the research prompts that produced them (`RESEARCH-PROMPT*.md`) | Archived on 2026-12-10, not maintained. Its index was last updated on 2026-08-13. |
| [`archive/v1/`](archive/v1/INDEX.md) | The original PRD set, generated in April 2026, in topic folders | Archived on 2026-12-10, not maintained; every page says so and points at `docs/v3`. The citation errata check still reads it. |
| [`whitepaper/`](whitepaper/README.md) | "Roko: A Cybernetic Harness for Multi-Agent Orchestration", a design paper: one file per section, with its frozen evidence (`evidence/`), figures, bibliography and review (`REVIEW.md`) | A dated publication, released as `whitepaper-v1` on 2026-10-20. It describes the design, not the code's current state. `build.sh` builds the PDF, and `python3 tools/paperlint.py --strict docs/whitepaper` checks its claims against the code. |

To build the v3 site locally (CI doesn't build it):

```bash
cd docs/v3
npm ci
npm run docs:dev     # a local server that reloads on change
npm run docs:build   # a static build in docs/v3/.vitepress/dist
```

The site's Markdown takes no raw HTML, so an angle bracket in prose (`Vec<Signal>`, `<dir>`) stays text. A page
mounts one of the site's Vue components (`docs/v3/.vitepress/components/`) with each tag on a line of its own, as
`explorer/architecture.md` does: `<ClientOnly>`, `<ArchitectureExplorer />`, `</ClientOnly>`, after a `<script setup>`
block that imports the component unless the theme registers it. An HTML comment on its own lines is let through and
not shown. `componentBlocks` in `docs/v3/.vitepress/config.ts` is that rule.

## What CI checks

The Docs Lint workflow (`.github/workflows/docs-lint.yml`) runs only when a change touches `README.md`,
`CLAUDE.md`, `CONTRIBUTING.md`, this page, `docs/ARCHITECTURE.md`, `docs/v2`, `docs/v3`, `docs/archive/v1`,
`docker/README.md`, a crate or workspace README, `examples/`, a workspace manifest (`Cargo.toml`,
`chain/Cargo.toml`), a crate or app manifest (`crates/*/Cargo.toml`, `apps/*/Cargo.toml`) or
`tools/docs_integrity/`. It runs these checks:

- **Local links and anchors** (`tools/docs_integrity/check_markdown_links.py`) in `README.md`, `CLAUDE.md`,
  `CONTRIBUTING.md`, this page, `docs/ARCHITECTURE.md`, `docker/README.md`, `docs/v2`, `docs/v3`, every crate and
  workspace README (`crates/*/README.md`, `apps/*/README.md`, `chain/README.md`, `tests/README.md`,
  `demo/speed-test/README.md`) and `examples/`. Give it paths to check other files. It doesn't check the archive:
  links that leave an archived tree were written for its old place.
- **Every workspace member has a README** (`tools/docs_integrity/check_member_readmes.py`): each member of the root
  `Cargo.toml` has one, the chain workspace has `chain/README.md` naming its members, and this page links each of
  them.
- **The docs site's crate data** (`tools/docs_integrity/crate_graph.py --check`): the crate drawing
  (`docs/v3/.vitepress/components/ArchitectureExplorer.vue`) reads
  `docs/v3/.vitepress/data/crates.json`, which the tool writes from each crate's `Cargo.toml` (its layer and
  its dependencies) and from `docs/v3/.vitepress/data/crates.toml` (each crate's tier, docs page and
  description, written by hand). From the same data it writes the part of `docs/v3/explorer/architecture.md`
  between the page's `crate-graph` markers: the graph as a static Mermaid diagram, and a table of the crates by
  tier. The check fails when the file or that part of the page is not what the tool would write now, when
  `crates.toml` leaves out a crate that declares a layer, or when it names a docs page that does not exist. It also
  reads the two dependency diagrams drawn by hand, in `docs/v3/explorer/crate-map.md` and
  `docs/v3/35-ARCHITECTURE.md` §4 (the Mermaid fence holding the line
  `%% tools/docs_integrity/crate_graph.py --check checks these edges against the manifests`), and fails on an edge
  the manifests don't have, an edge a longer path implies, or a dependency between two drawn crates that the
  diagram leaves out. After changing a crate's dependencies, run `python3 tools/docs_integrity/crate_graph.py`,
  commit `crates.json` and the page, and redraw the edges it names in those two diagrams.
- **Every Mermaid diagram parses** (`tools/docs_integrity/check_mermaid.py`): the site draws each `mermaid` code
  fence in the reader's browser, so a fence Mermaid can't parse shows as an empty box, and building the site doesn't
  notice. The check reads the Mermaid fences of the files the link check reads, and Mermaid itself parses each one:
  the version `docs/v3`'s lock file installs, through `tools/docs_integrity/mermaid_parse.mjs`. It names the file and
  line of each diagram that doesn't parse, and each line holding a `\n` that Mermaid prints as text: only a
  flowchart's or block diagram's plain label breaks there, so a state or sequence diagram breaks a label's line with
  `<br/>`. To run it locally, put Node 22 on `PATH` and run `npm ci` in `docs/v3` first; without them it exits 2.
- **A list of stale phrases**, written in the workflow file, searched for in the Markdown of the files the link
  check reads. A dated version-history row (`| 3.2 | 2026-09-05 | ... |`) may name something removed later;
  nothing else may.
- **Citation errata** (`tools/docs_integrity/check_citation_errata.py --prose`): whether `docs/v3` and
  `docs/archive/v1` describe the papers they cite the way the reviewed errata list
  (`tools/docs_integrity/citation_errata.json`) says.

The link check proves that a linked file exists, not that a README's prose is true. A README names source files and
types in code spans, which no check reads: when you rename or delete one, search the READMEs for it
(`rg -n '<name>' --glob '*README.md'`).

## Where new writing goes

| What you are explaining | Where it goes |
|---|---|
| What a module is for, its invariants, and why it is shaped the way it is | The module's doc comment (`//!`) |
| A crate's purpose, its main types and how to test it | The crate's README |
| How the parts of a run fit together | [`docs/ARCHITECTURE.md`](ARCHITECTURE.md) |
| How to build, test and contribute | [`CONTRIBUTING.md`](../CONTRIBUTING.md) |
| How to use roko | [`README.md`](../README.md), with longer walkthroughs in `examples/` |
| An HTTP route or an MCP tool | `docs/v3/26-HTTP-API.md` |
| A CLI command | `docs/v3/28-CLI.md` and CLAUDE.md's command tables |
| A config section or key | `docs/v3/depth/21-config/01-schema-sections.md` |
| The design of a subsystem | Its chapter in `docs/v3` (`00-INDEX.md` lists them) and the chapter's `depth/` folder |
| Open work, or the status of a feature | A work item in `work/items/` |

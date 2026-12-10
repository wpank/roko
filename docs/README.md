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
| [`examples/`](../examples/) | Sample provider configs (`roko-*.toml`), graph definitions (`graphs/`) and walkthroughs: [`plan-workflow`](../examples/plan-workflow/README.md), [`plan-execution`](../examples/plan-execution/README.md), [`adding-a-provider.md`](../examples/adding-a-provider.md), [`adding-a-custom-protocol.md`](../examples/adding-a-custom-protocol.md), [`adding-custom-tools.md`](../examples/adding-custom-tools.md) and [`http-monitoring`](../examples/http-monitoring/README.md) |
| [`plans/demos/README.md`](../plans/demos/README.md) | The demo plans: what each one shows, what it cost, and how to run it from the terminal, Hermes or the portal |
| [`docker/README.md`](../docker/README.md) | The container images and the local compose stack |

**Crate READMEs.** Some crates have a README of their own: `crates/<name>/README.md` or `apps/<name>/README.md`.
`ls crates/*/README.md apps/*/README.md` lists them. They were written at different times, and some are older
than the code they describe. `crates/roko-core/README.md`, for one, still names six traits the kernel no longer
has. When a README and the code disagree, trust the crate's module docs (`src/lib.rs`) and its tests.

**Not kept up to date.** `CHANGELOG.md` has only an `[Unreleased]` section, last edited on 2026-08-17. The record
of what changed is `git log` and the closed items in `work/done/`.

## The docs trees

`docs/v3` is the canonical docs tree: Will decided so on 2026-12-10. New design writing goes there, and a v3 page
that disagrees with the code is fixed there. The older trees are superseded: `docs/v2` stays in place with a banner
on every page, and `docs/v1` and `docs/v2-depth` moved to [`docs/archive/`](archive/README.md), which says what each
one was. The whitepaper is a dated publication.

| Tree | What it is | How current it is |
|---|---|---|
| [`v3/`](v3/00-INDEX.md) | The canonical tree, version 3.3 (2026-09-15): numbered chapters (`00-INDEX.md` lists them), a `depth/` folder per chapter, an `explorer/`, and a VitePress site | Canonical. `26-HTTP-API.md` (the HTTP API and the MCP tools), `28-CLI.md` and `depth/21-config/01-schema-sections.md` (the config sections and keys) are kept up to date with the code. Most other pages still describe the code as it was in September 2026: fix them here when you find one that is wrong. |
| [`v2/`](v2/00-INDEX.md) | The "unified specification", version 3.2 (2026-09-05): numbered documents (`00-INDEX.md` lists them) and guides (`ARCHITECTURE-GUIDE.md`, `INTEGRATION-GUIDE.md`, `API-REFERENCE.md`, `CLI-REFERENCE.md`, `GITHUB-INTEGRATION.md`, `ACP-INTEGRATION-GUIDE.md`) | Superseded and no longer maintained. Each page's banner names its `docs/v3` counterpart where there is one. Three guides have none yet, and README.md links them: `GITHUB-INTEGRATION.md`, `29-FAST-DEVELOPMENT.md` and `30-EVIDENCE-BUNDLES.md`. Until they move into `docs/v3` (gap-de6f67), keep those three accurate. Docs Lint still checks the tree's links and stale phrases. |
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

## What CI checks

The Docs Lint workflow (`.github/workflows/docs-lint.yml`) runs only when a change touches `README.md`,
`CLAUDE.md`, `CONTRIBUTING.md`, this page, `docs/ARCHITECTURE.md`, `docs/v2`, `docs/v3`, `docs/archive/v1`,
`docker/README.md` or `tools/docs_integrity/`. It runs three checks:

- **Local links and anchors** (`tools/docs_integrity/check_markdown_links.py`) in `README.md`, `CLAUDE.md`,
  `CONTRIBUTING.md`, this page, `docs/ARCHITECTURE.md`, `docker/README.md`, `docs/v2` and `docs/v3`. Give it
  paths to check other files. It doesn't check the archive: links that leave an archived tree were written for
  its old place.
- **A list of stale phrases**, written in the workflow file, searched for in the Markdown of the same files.
  A dated version-history row (`| 3.2 | 2026-09-05 | ... |`) may name something removed later; nothing else
  may.
- **Citation errata** (`tools/docs_integrity/check_citation_errata.py --prose`): whether `docs/v3` and
  `docs/archive/v1` describe the papers they cite the way the reviewed errata list
  (`tools/docs_integrity/citation_errata.json`) says.


The crate READMEs and `examples/` are outside that workflow. Check them yourself:
`python3 tools/docs_integrity/check_markdown_links.py examples crates/<name>/README.md`.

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

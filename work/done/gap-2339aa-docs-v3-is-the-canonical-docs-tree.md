+++
id = "gap-2339aa"
kind = "gap"
title = "docs/v3 is the canonical docs tree (Will, 2026-12-10), but docs/v1 and docs/v2-depth sit beside it unarchived, docs/v2 carries no superseded banner, and docs/README.md says the choice is still open"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["docs"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "df6df6a62"
source = "audit:tmp/refactor-2026-12-09/audit/repo.md#REPO-15"
discovered_from = "audit:refactor-2026-12-09 repo (REPO-15)"
anchors = ["docs/README.md", "docs/v2/00-INDEX.md", "tools/docs_integrity/check_citation_errata.py", "plans/demos/demo-multistage/tasks.toml"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-cd31fe", "bug-fff436", "gap-e8d97e"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -f docs/archive/README.md && test -d docs/archive/v1 && test -d docs/archive/v2-depth && test ! -e docs/v1 && test ! -e docs/v2-depth && ! grep -L '^> \\*\\*Superseded' docs/v2/*.md | grep -q . && grep -q '](docs/v3/' README.md && ! grep -q 'decided yet' docs/README.md && python3 tools/docs_integrity/check_citation_errata.py"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T19:43:34Z"
commit = "df6df6a62"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
size = "M"
forced = false
evidence = "bff7538ef (602 pure renames) moved docs/v1 to docs/archive/v1 and docs/v2-depth to docs/archive/v2-depth; df6df6a62 on work/refactor-docs added docs/archive/README.md (what each tree was, when superseded, not maintained), rewrote the 417 v1 page banners to point at docs/v3, put a superseded banner on all 38 docs/v2 pages, named docs/v3 canonical in docs/README.md, linked docs/v3 from README.md, and made the citation errata default, Docs Lint path filters, docs/v3 provenance lines, the demo-multistage plan, roko-chain's doc comment and bug-911361's verify follow the move. The verify passes; check_markdown_links.py, check_citation_errata.py --prose (905 files) and the 25 docs_integrity tests pass."
+++

## Problem

Will decided on 2026-12-10 that `docs/v3` is roko's canonical docs tree and that the older trees are archived. The
repository doesn't show it yet:

- `docs/v1` (417 files, the April 2026 PRD set) and `docs/v2-depth` (185 files, the depth layer under v2) sit beside
  `docs/v3` as if they were live. Every v1 page's banner calls `docs/v2` "the current reference"; most of
  v2-depth's relative links point at `../../unified/`, a path that no longer exists.
- `docs/v2` (38 files) has no banner: `docs/v2/00-INDEX.md` still reads "Version 3.2" with nothing saying a newer
  tree replaced it.
- `docs/README.md` says "Which tree is canonical hasn't been decided yet".
- `README.md` links `docs/v2` pages and the whitepaper, never `docs/v3`.

## Why it matters

A reader can't tell which description of roko is current, and the docs writers of the 2026-12-09 refactor round
need one tree to write into (goal `tooling`). Found by the round's repo audit, REPO-15.

## Where

- `docs/v1/`, `docs/v2-depth/`: the trees to archive.
- `docs/v2/*.md`: the pages that need a superseded banner.
- `docs/README.md` (the map of the docs) and `README.md` (its CLI-reference link and Contributing section).
- What names the moved paths: `tools/docs_integrity/check_citation_errata.py` (its default paths include `docs/v1`),
  `.github/workflows/docs-lint.yml` (`paths:` filters), `CONTRIBUTING.md` (the CI table), `docs/v3` (provenance
  lines and the tool table of `19-TOOLS-PLUGINS.md`), `plans/demos/demo-multistage/tasks.toml` (`read_files` and
  verify commands name `docs/v1/00-architecture/15-crate-map.md`), `crates/roko-chain/src/tools.rs` (a module doc
  comment), and the verify of the open item `bug-911361`.

## Current state

`docs/README.md` (written 2026-12-09, gap-cd31fe) maps the trees and leaves the choice to Will. Nothing has been
moved. bug-fff436 fixed the Runner-v2, member-count, MCP-crate and roko-eval claims in `docs/v3` and `docs/v2`.

## Plan

1. `git mv docs/v1 docs/archive/v1` and `git mv docs/v2-depth docs/archive/v2-depth`, as a commit of pure renames.
2. Add `docs/archive/README.md`: what each archived tree was, when it was superseded, that it isn't maintained and
   that relative links leaving it no longer resolve. Rewrite v1's per-page banner, which pointed at `../v2/` (a path
   the move breaks), to say the page is archived and point at `docs/v3`.
3. Put a one-line superseded banner on every `docs/v2` page, pointing at `docs/v3`, `docs/ARCHITECTURE.md` and
   `CONTRIBUTING.md`.
4. Make everything that names the moved paths follow them (list above). Close `gap-e8d97e` (v2-depth's PRD
   pipeline wording) as superseded: the archive is not maintained.
5. `docs/README.md` names `docs/v3` as canonical and says what is archived where; `README.md` links `docs/v3`.

## Done when

The `[[verify]]` passes: both trees live under `docs/archive/` with a README, no `docs/v2` page lacks the banner,
`README.md` links `docs/v3`, `docs/README.md` no longer says the choice is open, and the citation errata check still
passes on its default paths.

## Notes

Link checking of `docs/v3` and the stale-phrase lint are separate items (REPO-15 step 3, REPO-16). The whitepaper
stays where it is: it is a dated publication. CLAUDE.md is the lead's file; the pointer to the canonical tree it
needs is listed for the lead.

+++
id = "gap-81829b"
kind = "gap"
title = "The link checker and Docs Lint skip docs/v3, the canonical docs tree, which has 105 broken local links and anchors; CONTRIBUTING.md, docs/README.md and docs/ARCHITECTURE.md are unchecked too"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["tools/docs_integrity"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "899264759"
source = "audit:tmp/refactor-2026-12-09/audit/repo.md#REPO-15"
discovered_from = "audit:refactor-2026-12-09 repo (REPO-15 step 3)"
anchors = ["tools/docs_integrity/check_markdown_links.py::DEFAULT_INPUTS", ".github/workflows/docs-lint.yml", "docs/v3/08-LEARNING.md", "docs/v3/23-PAYMENTS-ECONOMY.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-2339aa"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q '\"docs/v3\"' tools/docs_integrity/check_markdown_links.py && grep -q '\"CONTRIBUTING.md\"' tools/docs_integrity/check_markdown_links.py && python3 tools/docs_integrity/check_markdown_links.py && python3 -m unittest tools.docs_integrity.test_check_markdown_links"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T19:51:01Z"
commit = "899264759"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
size = "M"
forced = false
evidence = "899264759 on work/refactor-docs: DEFAULT_INPUTS in check_markdown_links.py adds docs/v3, CONTRIBUTING.md, docs/README.md and docs/ARCHITECTURE.md (file limit 1024, node_modules skipped in directory scans), Docs Lint's path filter adds the three files, and a new test fails when a default input is missing from the filter (red first for the three files). The 105 broken docs/v3 links and anchors point at the pages that cover their topics or are dropped where none does; no page was renamed and all 483 VitePress sidebar entries still name files. check_markdown_links.py passes on its defaults; 27 docs_integrity tests pass."
+++

## Problem

`docs/v3`, the canonical docs tree since 2026-12-10, is never link-checked. The checker's default inputs are
`README.md`, `CLAUDE.md`, `docker/README.md` and `docs/v2` (`DEFAULT_INPUTS` in
`tools/docs_integrity/check_markdown_links.py`), and Docs Lint runs it with those defaults.
`python3 tools/docs_integrity/check_markdown_links.py docs/v3` reports 105 broken local links and anchors:

- `08-LEARNING.md` and `23-PAYMENTS-ECONOMY.md` link numbered depth pages (`depth/08-learning/01-episode-logger.md`,
  `depth/23-payments/03-pricing-tiers.md`, ...) that exist under other names or not at all;
- ten `depth/00-architecture/` pages name a parent `../../00-ARCHITECTURE.md`, three `depth/23-payments/` pages
  `../../23-PAYMENTS.md`, one coordination page `../../11-AUTONOMY.md`: none exists;
- `explorer/*.md` link VitePress routes (`./crate-map`) that are not files;
- anchors that don't exist: `28-CLI.md#deprecated-commands`, four `REFERENCES.md` table-of-contents entries, and
  three `27-ACP.md` links into `docs/v2/ACP-INTEGRATION-GUIDE.md`.

`CONTRIBUTING.md`, `docs/README.md` and `docs/ARCHITECTURE.md` are outside both the default inputs and Docs Lint's
path filter, so CONTRIBUTING.md tells contributors to check them by hand.

The checker's file limit (512) is below the corpus once `docs/v3` (486 Markdown files) joins it, and a local
`npm ci` in `docs/v3` would put `node_modules` READMEs into a directory scan.

## Why it matters

Goal `tooling`: the tree everyone is now told to read and write has dead links that nothing catches, so it keeps
growing more. Found by the 2026-12-09 repo audit, REPO-15 step 3.

## Where

- `tools/docs_integrity/check_markdown_links.py` (`DEFAULT_INPUTS`, `Limits`, `discover_files`) and its tests.
- `.github/workflows/docs-lint.yml` (`paths:`).
- The `docs/v3` pages above; `docs/v3/.vitepress/config.ts` lists the depth pages that exist (its sidebar).
- `docs/README.md` and `CONTRIBUTING.md`, which describe what Docs Lint checks.

## Current state

The other default inputs pass. The VitePress build sets `ignoreDeadLinks: true`, so the site build never failed on
these links.

## Plan

1. Add `docs/v3`, `CONTRIBUTING.md`, `docs/README.md` and `docs/ARCHITECTURE.md` to `DEFAULT_INPUTS` and to Docs
   Lint's `paths:`; raise the file limit; skip `node_modules` in directory scans; test that the workflow's path
   filter covers every default input.
2. Fix each broken link: point it at the page that exists (the sidebar names them), or unlink it where no page
   covers the topic. No new pages unless one is worth having.
3. Say in `docs/README.md` and `CONTRIBUTING.md` what the checker now covers.

## Done when

`python3 tools/docs_integrity/check_markdown_links.py` exits 0 on its default inputs, which include `docs/v3`;
the docs_integrity unit tests pass; every sidebar entry in `docs/v3/.vitepress/config.ts` still names a file.

## Notes

The stale-phrase step of Docs Lint is a separate item (REPO-16). `docs/v3/26-HTTP-API.md` is being edited by the
lab worker of the same round (it has no broken links).

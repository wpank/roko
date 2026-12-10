+++
id = "gap-de6f67"
kind = "gap"
title = "Three docs/v2 guides (GitHub integration, FAST development, evidence bundles) have no docs/v3 counterpart, so README.md still links the superseded tree"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "found during gap-2339aa (RE6, refactor round 2026-12-09)"
discovered_from = "gap-2339aa"
anchors = ["docs/v2/GITHUB-INTEGRATION.md", "docs/v2/29-FAST-DEVELOPMENT.md", "docs/v2/30-EVIDENCE-BUNDLES.md", "README.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-2339aa"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q '](docs/v2/' README.md && python3 tools/docs_integrity/check_markdown_links.py"
+++

## Problem

`docs/v2` is superseded by `docs/v3` (Will, 2026-12-10) and no longer maintained, but three of its guides have no
`docs/v3` counterpart and `README.md` still links them as the reference: `docs/v2/GITHUB-INTEGRATION.md` (the
GitHub integration guide), `docs/v2/29-FAST-DEVELOPMENT.md` (the FAST lane's contract and security boundaries)
and `docs/v2/30-EVIDENCE-BUNDLES.md` (run evidence bundles). Their banners say `docs/v3` has no page on the topic
yet, and `docs/README.md` asks contributors to keep the three accurate until they move, an exception to "v2 is not
maintained".

## Why it matters

Goal `tooling`: one canonical tree means one place to update; while these three live in `docs/v2`, a change to the
GitHub integration or the FAST lane has to update a superseded tree.

## Where

`README.md` (sections "GitHub workflow automation" and "Fast self-development lane"), `docs/v3/35-ARCHITECTURE.md`
("If you want to understand a specific subsystem"), `docs/README.md` (the v2 row), the three pages, and
`docs/v3/.vitepress/config.ts` if they join the site's sidebar.

## Current state

gap-2339aa archived v1 and v2-depth and put a superseded banner on every `docs/v2` page; these three got the variant
that says `docs/v3` has no page on their topic.

## Plan

Move each guide into `docs/v3` (as a chapter depth page, for example under `depth/31-self-hosting/` for FAST and
evidence bundles and `depth/19-tools/` or a new page for GitHub integration), fix their relative links, list them
in the sidebar, point README.md, `35-ARCHITECTURE.md` and `docs/README.md` at the new pages, and leave the `docs/v2`
pages as superseded stubs that link the new place.

## Done when

The `[[verify]]` passes: README.md links no `docs/v2` page. The link check and Docs Lint pass.

## Notes

Other workers update `29-FAST-DEVELOPMENT.md` with the FAST lane; move it when no FAST change is in flight.

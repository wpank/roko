+++
id = "gap-c1027d"
kind = "gap"
title = "A local docs-site build leaves docs/v3/.vitepress/dist/ (and dev's cache/) untracked but not ignored, so git status lists the build and an add -A would commit it"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "c66360c9f"
source = "refactor round 3 worker r3-docs-followups, building the docs site for bug-6a1f05, 2026-12-28"
discovered_from = "bug-6a1f05"
anchors = [".gitignore"]
links = { depends_on = [], blocks = [], related = ["bug-acba66"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "git check-ignore -q docs/v3/.vitepress/dist/index.html && git check-ignore -q docs/v3/.vitepress/cache/deps/_metadata.json"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T10:28:27Z"
commit = "c66360c9f"
forced = false
evidence = "c66360c9f: .gitignore ignores docs/v3/.vitepress/dist/ and docs/v3/.vitepress/cache/ (Will approved 2026-12-29); git check-ignore reports both paths as ignored"
+++

## Problem

Building the docs site the way docs/README.md says (`npm ci`, then `npm run docs:build` in `docs/v3`) writes
`docs/v3/.vitepress/dist/`, and `npm run docs:dev` writes `docs/v3/.vitepress/cache/`. `.gitignore` ignores
`node_modules/` but neither of these, so after a build `git status` lists `docs/v3/.vitepress/dist/` as untracked,
and a `git add -A` or `git add docs/` would commit the built site. Seen on 2026-12-28 in work/r3-docs-followups's
worktree: `git check-ignore -v docs/v3/.vitepress/dist` prints nothing.

## Why it matters

Goal tooling: Docs Lint now installs docs/v3's packages and more workers build the site to check it in a
browser (bug-acba66, bug-6a1f05); each build leaves several megabytes of output one careless add away from a
commit.

## Where

`.gitignore` (its `node_modules/` line is the docs site's only entry).

## Current state

Nothing tracked lives under either folder (`git ls-files docs/v3/.vitepress/dist docs/v3/.vitepress/cache` is
empty).

## Plan

Add `docs/v3/.vitepress/dist/` and `docs/v3/.vitepress/cache/` to `.gitignore`.

## Done when

The `[[verify]]` passes.

## Notes

Workers may not edit `.gitignore` (the refactor brief's rule, and the git-safety rule in Will's notes): this
needs Will, or a worker he asks.
